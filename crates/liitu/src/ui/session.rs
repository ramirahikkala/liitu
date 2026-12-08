//! Istunto ja varmuuskopiot.
//!
//! - `~/.local/state/liitu/sessions.json`: kansioittain avoimet välilehdet ja kursorit.
//!   Kun kansio avataan uudelleen, välilehdet palautetaan.
//! - `~/.local/state/liitu/backup/<id>.txt`: tallentamattomien välilehtien sisältö,
//!   kirjoitetaan pari sekuntia muokkauksen jälkeen. Kaatumisen jälkeen ne palautetaan
//!   istunnon mukana (välilehti näkyy muokattuna). Tallennus tai hylkäys poistaa kopion.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Kopioidaan vain kohtuullisen kokoiset tiedostot.
pub const MAX_BACKUP_BYTES: usize = 8 * 1024 * 1024;
/// Muistetaan enintään näin monta kansiota (vanhimmat pois).
const MAX_SESSIONS: usize = 50;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TabSession {
    /// None = nimetön välilehti (sisältö vain varmuuskopiossa)
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Kursorin rivi (1-pohjainen)
    #[serde(default)]
    pub line: u32,
    /// Varmuuskopion tunniste, jos välilehdellä oli tallentamattomia muutoksia
    #[serde(default)]
    pub backup: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct WinSession {
    pub tabs: Vec<TabSession>,
    #[serde(default)]
    pub active: usize,
    /// Tallennushetki (sekunteja epochista): vanhimmat karsitaan
    #[serde(default)]
    pub saved: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    windows: BTreeMap<String, WinSession>,
}

/// Demoissa ja testeissä istuntoa ei lueta eikä kirjoiteta.
pub fn enabled() -> bool {
    (std::env::var_os("LIITU_DEMO").is_none() || std::env::var_os("LIITU_DEMO_SESSION").is_some())
        && std::env::var_os("LIITU_NO_SESSION").is_none()
}

fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into()).join(".local/state"));
    base.join("liitu")
}

fn store_path(dir: &Path) -> PathBuf {
    dir.join("sessions.json")
}

pub fn backup_dir(dir: &Path) -> PathBuf {
    dir.join("backup")
}

fn load_store(dir: &Path) -> Store {
    std::fs::read_to_string(store_path(dir)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Kirjoitus väliaikaistiedoston kautta, jottei kaatuminen jätä puolikasta tiedostoa.
fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

pub fn load(root: &Path) -> Option<WinSession> {
    load_in(&state_dir(), root)
}

pub fn save(root: &Path, s: &WinSession) {
    save_in(&state_dir(), root, s);
}

fn load_in(dir: &Path, root: &Path) -> Option<WinSession> {
    load_store(dir).windows.get(&root.to_string_lossy().into_owned()).cloned()
}

fn save_in(dir: &Path, root: &Path, s: &WinSession) {
    let mut store = load_store(dir);
    let key = root.to_string_lossy().into_owned();
    if store.windows.get(&key).is_some_and(|old| old.tabs == s.tabs && old.active == s.active) {
        return; // ei muutosta: ei turhia kirjoituksia
    }
    let mut s = s.clone();
    s.saved = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    store.windows.insert(key, s);
    while store.windows.len() > MAX_SESSIONS {
        let oldest = store.windows.iter().min_by_key(|(_, w)| w.saved).map(|(k, _)| k.clone());
        match oldest {
            Some(k) => store.windows.remove(&k),
            None => break,
        };
    }
    if let Ok(json) = serde_json::to_vec_pretty(&store) {
        let _ = write_atomic(&store_path(dir), &json);
    }
}

/// FNV-1a: vakaa tunniste polusta (std:n hasher voi vaihtua Rust-versioiden välillä).
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Tiedoston varmuuskopion tunniste.
pub fn backup_id_for_path(path: &Path) -> String {
    format!("{:016x}", fnv(&path.to_string_lossy()))
}

/// Nimettömän välilehden tunniste (uniikki prosessin ja ajan perusteella).
pub fn backup_id_untitled(n: u32) -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("untitled-{:x}-{}-{n}", t, std::process::id())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn write_backup(id: &str, text: &str) {
    write_backup_in(&state_dir(), id, text);
}

pub fn read_backup(id: &str) -> Option<String> {
    read_backup_in(&state_dir(), id)
}

pub fn remove_backup(id: &str) {
    remove_backup_in(&state_dir(), id);
}

fn write_backup_in(dir: &Path, id: &str, text: &str) {
    if valid_id(id) && text.len() <= MAX_BACKUP_BYTES {
        let _ = write_atomic(&backup_dir(dir).join(format!("{id}.txt")), text.as_bytes());
    }
}

fn read_backup_in(dir: &Path, id: &str) -> Option<String> {
    valid_id(id).then(|| std::fs::read_to_string(backup_dir(dir).join(format!("{id}.txt"))).ok()).flatten()
}

fn remove_backup_in(dir: &Path, id: &str) {
    if valid_id(id) {
        let _ = std::fs::remove_file(backup_dir(dir).join(format!("{id}.txt")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_roundtrip_and_skip_unchanged() {
        let d = tempfile::tempdir().unwrap();
        let s = WinSession {
            tabs: vec![
                TabSession { path: Some("/p/a.rs".into()), line: 12, backup: None },
                TabSession { path: None, line: 1, backup: Some("untitled-1".into()) },
            ],
            active: 1,
            saved: 0,
        };
        save_in(d.path(), Path::new("/p"), &s);
        let back = load_in(d.path(), Path::new("/p")).unwrap();
        assert_eq!((back.tabs.clone(), back.active), (s.tabs.clone(), 1));
        assert!(load_in(d.path(), Path::new("/q")).is_none());
        // Sama sisältö: tiedostoa ei kirjoiteta uudelleen (saved-aika säilyy)
        let before = std::fs::metadata(store_path(d.path())).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        save_in(d.path(), Path::new("/p"), &s);
        assert_eq!(std::fs::metadata(store_path(d.path())).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn backups() {
        let d = tempfile::tempdir().unwrap();
        let id = backup_id_for_path(Path::new("/p/a.rs"));
        assert_eq!(id, backup_id_for_path(Path::new("/p/a.rs")));
        assert_ne!(id, backup_id_for_path(Path::new("/p/b.rs")));
        write_backup_in(d.path(), &id, "tallentamaton");
        assert_eq!(read_backup_in(d.path(), &id).as_deref(), Some("tallentamaton"));
        remove_backup_in(d.path(), &id);
        assert!(read_backup_in(d.path(), &id).is_none());
        // Polkuja ei hyväksytä tunnisteiksi
        write_backup_in(d.path(), "../x", "pahaa");
        assert!(!d.path().join("x.txt").exists());
    }
}
