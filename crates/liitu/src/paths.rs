//! Polkujen ratkaisu ja rajatarkistus.
//!
//! Pyynnön lähde (`Origin`) päätellään siitä, mihin sockettiin yhteys tuli –
//! ei koskaan siitä, mitä asiakas itse väittää.
//!
//! Kontista tulevalle polulle järjestys on:
//!   1. leksikaalinen normalisointi (`.` ja `..` pois)
//!   2. muunnos kontin polusta hostin polkuun bind-mountin perusteella
//!   3. realpath hostilla (symlinkit auki)
//!   4. tarkistus, että tulos on edelleen jonkin saman kontin mountin sisällä
//!
//! Näin kontin `/workspace/x -> /etc` -symlinkki ei pääse läpi.

use std::io;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Mount {
    /// Polku kontin sisällä, esim. `/workspace`.
    pub container: PathBuf,
    /// Sama hakemisto hostilla, kanonisoituna käynnistyksessä.
    pub host: PathBuf,
}

#[derive(Debug, Clone)]
pub enum Origin {
    /// Hostin oma käyttäjä (paikallinen socket 0700-hakemistossa).
    Local,
    /// Kontti, joka on liitetty omaan socket-hakemistoonsa.
    Remote { mounts: Vec<Mount> },
}

/// Poistaa `.`- ja `..`-osat ilman tiedostojärjestelmää. Vaatii absoluuttisen polun.
pub fn normalize_lexical(p: &Path) -> Option<PathBuf> {
    if !p.is_absolute() {
        return None;
    }
    let mut out = PathBuf::from("/");
    for c in p.components() {
        match c {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
            Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// realpath, joka sallii vielä olemattoman tiedoston (uusi tiedosto), kunhan
/// sen hakemisto on olemassa. Roikkuva symlinkki hylätään: muuten tallennus
/// kirjoittaisi symlinkin kohteeseen, jota ei ole tarkistettu.
pub fn canonicalize_lenient(p: &Path) -> io::Result<PathBuf> {
    match p.canonicalize() {
        Ok(c) => Ok(c),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if p.symlink_metadata().is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    crate::tr!("roikkuva symlinkki", "dangling symlink"),
                ));
            }
            let parent = p.parent().ok_or(e)?;
            let name = p.file_name().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, crate::tr!("polulla ei ole nimeä", "path has no name"))
            })?;
            Ok(parent.canonicalize()?.join(name))
        }
        Err(e) => Err(e),
    }
}

impl Origin {
    /// Muuttaa pyynnön polun hostin kanoniseksi poluksi tai palauttaa virheen.
    pub fn resolve(&self, requested: &str) -> Result<PathBuf, String> {
        let norm = normalize_lexical(Path::new(requested))
            .ok_or_else(|| crate::tr!("polun pitää olla absoluuttinen: {requested}", "path must be absolute: {requested}"))?;
        match self {
            Origin::Local => canonicalize_lenient(&norm).map_err(|e| format!("{requested}: {e}")),
            Origin::Remote { mounts } => {
                let mount = mounts
                    .iter()
                    .filter(|m| norm.starts_with(&m.container))
                    .max_by_key(|m| m.container.components().count())
                    .ok_or_else(|| crate::tr!("{requested}: ei jaetun hakemiston sisällä", "{requested}: not inside a shared directory"))?;
                let rest = norm.strip_prefix(&mount.container).expect("starts_with tarkistettu");
                let mapped = mount.host.join(rest);
                let real =
                    canonicalize_lenient(&mapped).map_err(|e| format!("{requested}: {e}"))?;
                if self.allows(&real) {
                    Ok(real)
                } else {
                    Err(crate::tr!("{requested}: osoittaa jaetun hakemiston ulkopuolelle", "{requested}: points outside the shared directory"))
                }
            }
        }
    }

    /// Kontti saa hostin editorissa vain koskea jo avoimiin tiedostoihin:
    /// ei uusia tiedostoja, välilehtiä eikä ikkunoita.
    pub fn is_remote(&self) -> bool {
        matches!(self, Origin::Remote { .. })
    }

    /// Onko kanoninen host-polku tämän lähteen sallimalla alueella?
    pub fn allows(&self, real: &Path) -> bool {
        match self {
            Origin::Local => true,
            Origin::Remote { mounts } => mounts.iter().any(|m| real.starts_with(&m.host)),
        }
    }

    /// Sallitut juuret (tallennuksen uudelleentarkistusta varten), `None` = ei rajoitusta.
    pub fn guard(&self) -> Option<Vec<PathBuf>> {
        match self {
            Origin::Local => None,
            Origin::Remote { mounts } => Some(mounts.iter().map(|m| m.host.clone()).collect()),
        }
    }

    /// Host-polku takaisin lähteen näkemäksi poluksi. `None`, jos lähde ei saa nähdä sitä.
    pub fn to_origin(&self, host_path: &Path) -> Option<String> {
        match self {
            Origin::Local => Some(host_path.display().to_string()),
            Origin::Remote { mounts } => mounts
                .iter()
                .filter(|m| host_path.starts_with(&m.host))
                .max_by_key(|m| m.host.components().count())
                .map(|m| {
                    let rest = host_path.strip_prefix(&m.host).expect("starts_with tarkistettu");
                    m.container.join(rest).display().to_string()
                }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    struct Env {
        _tmp: tempfile::TempDir,
        host_ws: PathBuf,
        outside: PathBuf,
        origin: Origin,
    }

    fn env() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let host_ws = root.join("ws");
        let outside = root.join("outside");
        fs::create_dir_all(host_ws.join("src")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(host_ws.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(outside.join("secret"), "x").unwrap();
        // ws2 alkaa samalla merkkijonolla kuin ws, mutta on eri hakemisto
        fs::create_dir_all(root.join("ws2")).unwrap();
        fs::write(root.join("ws2/file"), "x").unwrap();
        let origin = Origin::Remote {
            mounts: vec![Mount { container: "/workspace".into(), host: host_ws.clone() }],
        };
        Env { _tmp: tmp, host_ws, outside, origin }
    }

    #[test]
    fn maps_container_path_to_host() {
        let e = env();
        let p = e.origin.resolve("/workspace/src/main.rs").unwrap();
        assert_eq!(p, e.host_ws.join("src/main.rs"));
        assert_eq!(e.origin.to_origin(&p).unwrap(), "/workspace/src/main.rs");
    }

    #[test]
    fn rejects_paths_outside_mounts() {
        let e = env();
        assert!(e.origin.resolve("/etc/passwd").is_err());
        assert!(e.origin.resolve("/workspace/../etc/passwd").is_err());
        assert!(e.origin.resolve("/workspace2/file").is_err());
        assert!(e.origin.resolve("relative/path").is_err());
    }

    #[test]
    fn rejects_symlink_escaping_mount() {
        let e = env();
        symlink(&e.outside, e.host_ws.join("link-dir")).unwrap();
        symlink(e.outside.join("secret"), e.host_ws.join("link-file")).unwrap();
        assert!(e.origin.resolve("/workspace/link-dir/secret").is_err());
        assert!(e.origin.resolve("/workspace/link-file").is_err());
        assert!(e.origin.resolve("/workspace/link-dir").is_err());
    }

    #[test]
    fn rejects_dangling_symlink() {
        let e = env();
        symlink(e.outside.join("not-yet"), e.host_ws.join("dangling")).unwrap();
        assert!(e.origin.resolve("/workspace/dangling").is_err());
    }

    #[test]
    fn allows_symlink_inside_mount_and_new_files() {
        let e = env();
        symlink(e.host_ws.join("src"), e.host_ws.join("alias")).unwrap();
        let p = e.origin.resolve("/workspace/alias/main.rs").unwrap();
        assert_eq!(p, e.host_ws.join("src/main.rs"));
        let n = e.origin.resolve("/workspace/src/new.rs").unwrap();
        assert_eq!(n, e.host_ws.join("src/new.rs"));
        assert!(e.origin.resolve("/workspace/nope/new.rs").is_err());
    }

    #[test]
    fn hides_host_paths_from_remote() {
        let e = env();
        assert!(e.origin.to_origin(&e.outside.join("secret")).is_none());
    }
}
