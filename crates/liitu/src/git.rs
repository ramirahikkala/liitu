//! Git-tiedot editorille: rivien muutostila HEADiin verrattuna ja rivikohtainen
//! blame. Käyttää `git`-komentoa (ei libgit2:ta), ajetaan taustasäikeessä.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineStatus {
    #[default]
    Unchanged,
    Added,
    Modified,
    /// Rivejä poistettu tämän rivin yläpuolelta.
    DeletedAbove,
}

#[derive(Debug)]
pub struct Commit {
    pub hash: String,
    pub author: String,
    pub summary: String,
    pub time: i64,
}

/// Blame rivi kerrallaan (indeksi 0 = rivi 1). `None` = ei vielä commitoitu.
pub type Blame = Vec<Option<Arc<Commit>>>;

/// Repon juuri, jos tiedosto on git-repossa. Ei aja prosessia.
pub fn repo_root(path: &Path) -> Option<PathBuf> {
    path.ancestors().skip(1).find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// Repon juuri hakemistolle (hakemisto itse mukaan lukien).
pub fn repo_root_of_dir(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
    /// Alimoduulin commit eroaa siitä, mihin pääprojekti osoittaa
    Submodule,
}

impl FileStatus {
    pub fn letter(self) -> &'static str {
        match self {
            FileStatus::Modified => "M",
            FileStatus::Added => "A",
            FileStatus::Deleted => "D",
            FileStatus::Renamed => "R",
            FileStatus::Untracked => "U",
            FileStatus::Conflict => "!",
            FileStatus::Submodule => "S",
        }
    }
    pub fn css_class(self) -> &'static str {
        match self {
            FileStatus::Modified | FileStatus::Renamed | FileStatus::Submodule => "liitu-git-modified",
            FileStatus::Added | FileStatus::Untracked => "liitu-git-added",
            FileStatus::Deleted | FileStatus::Conflict => "liitu-git-deleted",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            FileStatus::Modified => crate::trs!("muutettu", "modified"),
            FileStatus::Added => crate::trs!("lisätty", "added"),
            FileStatus::Deleted => crate::trs!("poistettu", "deleted"),
            FileStatus::Renamed => crate::trs!("nimetty uudelleen", "renamed"),
            FileStatus::Untracked => crate::trs!("uusi, ei gitissä", "new, untracked"),
            FileStatus::Conflict => crate::trs!("konflikti", "conflict"),
            FileStatus::Submodule => crate::trs!("alimoduulissa uusia committeja", "submodule has new commits"),
        }
    }
}

/// Vertailukohta (haara, esim. "main"). None = HEAD eli commitoimattomat muutokset.
static BASE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn set_base(b: Option<String>) {
    *BASE.lock().unwrap_or_else(|e| e.into_inner()) = b.filter(|s| !s.is_empty());
}

pub fn base() -> Option<String> {
    BASE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Mihin repon tiedostoja verrataan: HEADin ja vertailuhaaran yhteinen esi-isä
/// (kuten PR:ssä), tai HEAD, jos haaraa ei ole asetettu tai sitä ei löydy tästä reposta.
fn compare_rev(root: &Path, base: Option<&str>) -> String {
    if let Some(b) = base {
        if !b.starts_with('-') {
            if let Ok(out) = git(root).args(["merge-base", "HEAD", b]).output() {
                let h = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if out.status.success() && !h.is_empty() {
                    return h;
                }
            }
        }
    }
    "HEAD".into()
}

/// Haarat vertailukohdan valintaan: paikalliset ja etähaarat.
pub fn branches(root: &Path) -> Vec<String> {
    let Ok(out) = git(root).args(["for-each-ref", "--format=%(refname:short)", "refs/heads", "refs/remotes"]).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.is_empty() && !l.ends_with("/HEAD") && *l != "origin")
        .map(String::from)
        .collect()
}

/// Muuttuneet tiedostot: commitoimattomat (HEADiin verrattuna) tai, jos vertailuhaara on
/// asetettu, kaikki muutokset haaran erkanemiskohdasta. Avaimet absoluuttisia.
pub fn status(root: &Path) -> Result<Vec<(PathBuf, FileStatus)>, String> {
    status_depth(root, 0, base().as_deref())
}

fn is_submodule(path: &Path) -> bool {
    path.is_dir() && path.join(".git").exists()
}

/// Alimoduulit avataan: niiden muutetut tiedostot omina riveinään, ja alimoduuli itse
/// vain, jos sen commit on vaihtunut (pelkkä commitoimaton sisältö ei tee omaa riviä).
fn status_depth(root: &Path, depth: usize, base: Option<&str>) -> Result<Vec<(PathBuf, FileStatus)>, String> {
    let mut result = Vec::new();
    for (path, st) in status_flat(root, base)? {
        if depth < 4 && st != FileStatus::Untracked && is_submodule(&path) {
            if let Ok(inner) = status_depth(&path, depth + 1, base) {
                result.extend(inner);
            }
            if submodule_commit_changed(root, &path) {
                result.push((path, FileStatus::Submodule));
            }
        } else {
            result.push((path, st));
        }
    }
    result.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(result)
}

fn submodule_commit_changed(root: &Path, sub: &Path) -> bool {
    let Some(rel) = rel(root, sub) else { return false };
    // --quiet: paluuarvo 1, jos eroa; dirty-sisältö ei lasketa
    git(root)
        .args(["diff", "--quiet", "--ignore-submodules=dirty", "HEAD", "--"])
        .arg(&rel)
        .status()
        .is_ok_and(|s| s.code() == Some(1))
}

fn status_flat(root: &Path, base: Option<&str>) -> Result<Vec<(PathBuf, FileStatus)>, String> {
    let out = git(root)
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(crate::tr!("git status epäonnistui", "git status failed"));
    }
    let porcelain = parse_status(root, &String::from_utf8_lossy(&out.stdout));
    let rev = compare_rev(root, base);
    if rev == "HEAD" {
        return Ok(porcelain);
    }
    // Vertailuhaara: työpuu vs. erkanemiskohta, lisäksi seuraamattomat ja konfliktit
    let out = git(root).args(["diff", "--name-status", "-z", "--no-renames", &rev, "--"]).output().map_err(|e| e.to_string())?;
    let mut result: Vec<(PathBuf, FileStatus)> = porcelain
        .into_iter()
        .filter(|(_, st)| matches!(st, FileStatus::Untracked | FileStatus::Conflict))
        .collect();
    let text = String::from_utf8_lossy(&out.stdout);
    let mut it = text.split('\0');
    while let (Some(code), Some(path)) = (it.next(), it.next()) {
        let st = match code.as_bytes().first() {
            Some(b'A') => FileStatus::Added,
            Some(b'D') => FileStatus::Deleted,
            Some(_) => FileStatus::Modified,
            None => continue,
        };
        let p = root.join(path);
        if !result.iter().any(|(q, _)| q == &p) {
            result.push((p, st));
        }
    }
    result.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(result)
}

pub fn parse_status(root: &Path, s: &str) -> Vec<(PathBuf, FileStatus)> {
    let mut result = Vec::new();
    let mut entries = s.split('\0');
    while let Some(e) = entries.next() {
        if e.len() < 4 {
            continue;
        }
        let (x, y) = (e.as_bytes()[0], e.as_bytes()[1]);
        let path = &e[3..];
        let st = match (x, y) {
            (b'?', b'?') => FileStatus::Untracked,
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => FileStatus::Conflict,
            (b'R', _) | (b'C', _) => {
                entries.next(); // alkuperäinen nimi
                FileStatus::Renamed
            }
            (b'D', _) | (_, b'D') => FileStatus::Deleted,
            (b'A', _) => FileStatus::Added,
            _ => FileStatus::Modified,
        };
        result.push((root.join(path), st));
    }
    result.sort_by(|a, b| a.0.cmp(&b.0));
    result
}

/// Unified diff HEADiin verrattuna. Uudelle (seuraamattomalle) tiedostolle koko sisältö lisäyksenä.
pub fn diff_text(root: &Path, path: &Path) -> Result<String, String> {
    let rel = rel(root, path).ok_or(crate::tr!("ei repon sisällä", "not inside the repository"))?;
    let rev = compare_rev(root, base().as_deref());
    let out = git(root)
        .args(["diff", "--no-color", "--no-ext-diff", "--submodule=log", &rev, "--"])
        .arg(&rel)
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !text.is_empty() {
        return Ok(text);
    }
    // Seuraamaton tai repo ilman committeja
    let out = git(root)
        .args(["diff", "--no-color", "--no-ext-diff", "--no-index", "--", "/dev/null"])
        .arg(&rel)
        .output()
        .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Yksi commit historiaa varten.
#[derive(Debug, Clone, PartialEq)]
pub struct LogCommit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time: i64,
    pub summary: String,
    /// Haarat ja tagit, esim. ["HEAD -> main", "origin/main", "tag: v1"]
    pub refs: Vec<String>,
}

/// Viimeisimmät `limit` committia kaikista haaroista topologisessa järjestyksessä.
pub fn log(root: &Path, limit: usize) -> Result<Vec<LogCommit>, String> {
    let out = git(root)
        .args(["log", "--topo-order", "--branches", "--remotes", "--tags", "HEAD"])
        .arg(format!("-n{limit}"))
        .arg("--format=%H%x1f%P%x1f%an%x1f%at%x1f%s%x1f%D%x1e")
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(crate::tr!("git log epäonnistui (ei committeja?)", "git log failed (no commits?)"));
    }
    Ok(parse_log(&String::from_utf8_lossy(&out.stdout)))
}

pub fn parse_log(s: &str) -> Vec<LogCommit> {
    s.split('\x1e')
        .filter_map(|rec| {
            let f: Vec<&str> = rec.trim_start_matches('\n').split('\x1f').collect();
            if f.len() < 6 || f[0].len() < 7 {
                return None;
            }
            Some(LogCommit {
                hash: f[0].to_string(),
                parents: f[1].split_whitespace().map(String::from).collect(),
                author: f[2].to_string(),
                time: f[3].parse().unwrap_or(0),
                summary: f[4].to_string(),
                refs: f[5].split(", ").filter(|r| !r.is_empty()).map(String::from).collect(),
            })
        })
        .collect()
}

/// Commitin tiedot ja muutokset näytettäväksi.
pub fn show_commit(root: &Path, hash: &str) -> Result<String, String> {
    if !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(crate::tr!("virheellinen commit", "invalid commit"));
    }
    let out = git(root)
        .args(["show", "--no-color", "--no-ext-diff", "--format=fuller", "--stat", "--patch", hash])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(crate::tr!("git show epäonnistui", "git show failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `origin`-remoten osoite (tai ensimmäinen remote).
pub fn remote_url(root: &Path) -> Option<String> {
    let out = git(root).args(["remote", "get-url", "origin"]).output().ok()?;
    if out.status.success() {
        return Some(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    let out = git(root).arg("remote").output().ok()?;
    let first = String::from_utf8_lossy(&out.stdout).lines().next()?.to_string();
    let out = git(root).args(["remote", "get-url", &first]).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

/// Yksi muutoslohko: nykyiset rivit `new_start..new_start+new_len` (0-pohjainen) korvasivat
/// HEADin rivit `old`. `new_len == 0`: pelkkä poisto kohdasta `new_start`.
/// `old` sisältää rivinvaihdot, jotta lohkon voi palauttaa tarkasti.
#[derive(Debug, Clone, PartialEq)]
pub struct Hunk {
    pub new_start: usize,
    pub new_len: usize,
    pub old: Vec<String>,
}

impl Hunk {
    /// Rivi, jolla lohkon merkki näkyy (poistolle seuraava rivi, tiedoston lopussa viimeinen).
    pub fn anchor(&self, line_count: usize) -> usize {
        self.new_start.min(line_count.saturating_sub(1))
    }

    pub fn contains(&self, line: usize, line_count: usize) -> bool {
        if self.new_len == 0 {
            line == self.anchor(line_count)
        } else {
            line >= self.new_start && line < self.new_start + self.new_len
        }
    }

    pub fn old_text(&self) -> String {
        self.old.concat()
    }
}

/// Nykyinen haara `.git/HEAD`-tiedostosta (tukee myös worktree-`.git`-tiedostoa).
pub fn branch(root: &Path) -> Option<String> {
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_file() {
        let s = std::fs::read_to_string(&dot_git).ok()?;
        let p = PathBuf::from(s.strip_prefix("gitdir:")?.trim());
        if p.is_absolute() { p } else { root.join(p) }
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    match head.trim().strip_prefix("ref: refs/heads/") {
        Some(b) => Some(b.to_string()),
        None => Some(head.trim().chars().take(8).collect()),
    }
}

fn rel(root: &Path, path: &Path) -> Option<String> {
    Some(path.strip_prefix(root).ok()?.to_string_lossy().into_owned())
}

fn git(root: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(root).env("GIT_OPTIONAL_LOCKS", "0").stdin(Stdio::null()).stderr(Stdio::null());
    c
}

/// Tiedoston sisältö HEADissa. `Ok(None)` = tiedosto ei ole HEADissa (uusi).
pub fn head_content(root: &Path, path: &Path) -> Result<Option<String>, String> {
    base_content(root, path, base().as_deref())
}

/// Tiedoston sisältö vertailukohdassa (HEAD tai vertailuhaaran erkanemiskohta).
fn base_content(root: &Path, path: &Path, base: Option<&str>) -> Result<Option<String>, String> {
    let rel = rel(root, path).ok_or(crate::tr!("ei repon sisällä", "not inside the repository"))?;
    let rev = compare_rev(root, base);
    let out = git(root).arg("show").arg(format!("{rev}:./{rel}")).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned()))
    } else {
        // Ei HEADia (tyhjä repo) tai tiedosto ei ole commitoitu
        Ok(None)
    }
}

/// `git blame` puskurin nykyiselle sisällölle (`--contents -`).
pub fn blame(root: &Path, path: &Path, contents: &str) -> Result<Blame, String> {
    let rel = rel(root, path).ok_or(crate::tr!("ei repon sisällä", "not inside the repository"))?;
    let mut child = git(root)
        .args(["blame", "--porcelain", "--contents", "-", "--"])
        .arg(&rel)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    let data = contents.to_owned();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(data.as_bytes());
    });
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    if !out.status.success() {
        return Err(crate::tr!("git blame epäonnistui (tiedosto ei ole repossa?)", "git blame failed (file not in repository?)"));
    }
    Ok(parse_porcelain(&String::from_utf8_lossy(&out.stdout)))
}

pub fn parse_porcelain(s: &str) -> Blame {
    let mut commits: HashMap<String, (String, String, i64)> = HashMap::new();
    let mut shared: HashMap<String, Arc<Commit>> = HashMap::new();
    let mut result: Vec<(usize, String)> = Vec::new();
    let mut lines = s.lines();
    while let Some(header) = lines.next() {
        let mut parts = header.split(' ');
        let (Some(sha), Some(_orig), Some(final_line)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if sha.len() < 40 {
            continue;
        }
        let Ok(final_line) = final_line.parse::<usize>() else { continue };
        let entry = commits.entry(sha.to_string()).or_default();
        for l in lines.by_ref() {
            if l.starts_with('\t') {
                break;
            }
            if let Some(v) = l.strip_prefix("author ") {
                entry.0 = v.to_string();
            } else if let Some(v) = l.strip_prefix("summary ") {
                entry.1 = v.to_string();
            } else if let Some(v) = l.strip_prefix("author-time ") {
                entry.2 = v.parse().unwrap_or(0);
            }
        }
        result.push((final_line, sha.to_string()));
    }
    let max = result.iter().map(|(l, _)| *l).max().unwrap_or(0);
    let mut blame: Blame = vec![None; max];
    for (line, sha) in result {
        if sha.bytes().all(|b| b == b'0') || line == 0 {
            continue;
        }
        let c = shared
            .entry(sha.clone())
            .or_insert_with(|| {
                let (author, summary, time) = commits.get(&sha).cloned().unwrap_or_default();
                Arc::new(Commit { hash: sha.clone(), author, summary, time })
            })
            .clone();
        blame[line - 1] = Some(c);
    }
    blame
}

/// Rivikohtainen tila (indeksi 0 = rivi 1) ja muutoslohkot. `head = None`: koko tiedosto on uusi.
pub fn line_status(head: Option<&str>, current: &str) -> (Vec<LineStatus>, Vec<Hunk>) {
    let n = current.split('\n').count();
    let Some(head) = head else {
        let hunks = vec![Hunk { new_start: 0, new_len: current.lines().count(), old: Vec::new() }];
        return (vec![LineStatus::Added; n], hunks);
    };
    let mut status = vec![LineStatus::Unchanged; n];
    let mut hunks = Vec::new();
    let diff = similar::TextDiff::configure()
        .timeout(Duration::from_millis(100))
        .diff_lines(head, current);
    let old_lines: Vec<&str> = head.split_inclusive('\n').collect();
    for op in diff.ops() {
        let new = op.new_range();
        let old = op.old_range();
        match op.tag() {
            similar::DiffTag::Equal => continue,
            similar::DiffTag::Insert => status[new.clone()].fill(LineStatus::Added),
            similar::DiffTag::Replace => status[new.clone()].fill(LineStatus::Modified),
            similar::DiffTag::Delete => {
                let i = new.start.min(n - 1);
                if status[i] == LineStatus::Unchanged {
                    status[i] = LineStatus::DeletedAbove;
                }
            }
        }
        let old_text = old_lines.get(old.clone()).unwrap_or(&[]).iter().map(|l| l.to_string()).collect();
        hunks.push(Hunk { new_start: new.start, new_len: new.len(), old: old_text });
    }
    (status, hunks)
}

/// "3 pv sitten" jne.
pub fn relative_time(t: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(t);
    let d = (now - t).max(0);
    match d {
        0..60 => crate::tr!("juuri nyt", "just now"),
        60..3600 => crate::tr!("{} min sitten", "{} min ago", d / 60),
        3600..86400 => crate::tr!("{} t sitten", "{} h ago", d / 3600),
        86400..2_592_000 => crate::tr!("{} pv sitten", "{} days ago", d / 86400),
        2_592_000..31_536_000 => crate::tr!("{} kk sitten", "{} months ago", d / 2_592_000),
        _ => crate::tr!("{} v sitten", "{} years ago", d / 31_536_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_for_edits() {
        let head = "a\nb\nc\nd\n";
        let cur = "a\nB\nc\nnew\nd\n";
        let (s, hunks) = line_status(Some(head), cur);
        assert_eq!(hunks[0].old, vec!["b\n".to_string()]);
        assert_eq!(s[0], LineStatus::Unchanged);
        assert_eq!(s[1], LineStatus::Modified);
        assert_eq!(s[3], LineStatus::Added);
        let (s, hunks) = line_status(Some(head), "a\nd\n");
        assert_eq!(s[1], LineStatus::DeletedAbove);
        assert_eq!(hunks[0].old, vec!["b\n".to_string(), "c\n".to_string()]);
        assert_eq!((hunks[0].new_start, hunks[0].new_len), (1, 0));
        assert!(hunks[0].contains(1, 3));
        assert!(line_status(None, "x\ny").0.iter().all(|s| *s == LineStatus::Added));
    }

    /// Lohkojen palautus käänteisessä järjestyksessä tuottaa HEAD-version takaisin.
    #[test]
    fn reverting_all_hunks_restores_head() {
        let cases = [
            ("a\nb\nc\n", "a\nX\nc\nY\n"),
            ("a\nb\nc\n", "c\n"),
            ("a\nb", "a\nb\nc"),
            ("a\nb\n", "a\n"),
            ("", "uusi\n"),
        ];
        for (head, cur) in cases {
            let (_, hunks) = line_status(Some(head), cur);
            let mut lines: Vec<String> = cur.split_inclusive('\n').map(String::from).collect();
            for h in hunks.iter().rev() {
                lines.splice(h.new_start..h.new_start + h.new_len, h.old.iter().cloned());
            }
            assert_eq!(lines.concat(), head, "head={head:?} cur={cur:?}");
        }
    }

    #[test]
    fn compares_with_branch() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let run = |args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C").arg(d)
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"])
                .args(args)
                .stdout(Stdio::null())
                .status()
                .unwrap()
                .success();
            assert!(ok, "{args:?}");
        };
        run(&["init", "-q"]);
        std::fs::write(d.join("a.txt"), "a\n").unwrap();
        std::fs::write(d.join("b.txt"), "b\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-qm", "alku"]);
        run(&["checkout", "-qb", "feature"]);
        std::fs::write(d.join("b.txt"), "b muutettu haarassa\n").unwrap();
        std::fs::write(d.join("uusi.txt"), "uusi\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-qm", "haara"]);
        std::fs::write(d.join("a.txt"), "a commitoimaton\n").unwrap();
        // HEADiin verrattuna vain commitoimaton a.txt
        let head = status_depth(d, 0, None).unwrap();
        assert_eq!(head, vec![(d.join("a.txt"), FileStatus::Modified)]);
        // main-haaraan verrattuna myös haaran commitit
        let vs_main = status_depth(d, 0, Some("main")).unwrap();
        assert_eq!(
            vs_main,
            vec![
                (d.join("a.txt"), FileStatus::Modified),
                (d.join("b.txt"), FileStatus::Modified),
                (d.join("uusi.txt"), FileStatus::Added),
            ]
        );
        assert_eq!(base_content(d, &d.join("b.txt"), Some("main")).unwrap().as_deref(), Some("b\n"));
        assert_eq!(base_content(d, &d.join("b.txt"), None).unwrap().as_deref(), Some("b muutettu haarassa\n"));
        assert_eq!(base_content(d, &d.join("uusi.txt"), Some("main")).unwrap(), None);
        // Tuntematon haara → HEAD
        assert_eq!(status_depth(d, 0, Some("eiole")).unwrap(), head);
        assert!(branches(d).contains(&"main".to_string()));
    }

    #[test]
    fn expands_submodules() {
        let d = tempfile::tempdir().unwrap();
        let sh = |dir: &Path, args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "protocol.file.allow=always", "-c", "init.defaultBranch=main"])
                .args(args)
                .output()
                .unwrap();
            assert!(ok.status.success(), "{args:?}: {}", String::from_utf8_lossy(&ok.stderr));
        };
        let lib = d.path().join("lib");
        let app = d.path().join("app");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&app).unwrap();
        sh(&lib, &["init", "-q"]);
        std::fs::write(lib.join("a.txt"), "1\n").unwrap();
        sh(&lib, &["add", "."]);
        sh(&lib, &["commit", "-qm", "lib"]);
        sh(&app, &["init", "-q"]);
        sh(&app, &["submodule", "add", "-q", lib.to_str().unwrap(), "sub"]);
        sh(&app, &["commit", "-qm", "app"]);
        let sub = app.join("sub");

        // Vain commitoimaton sisältö: tiedosto näkyy, alimoduulirivi ei
        std::fs::write(sub.join("a.txt"), "2\n").unwrap();
        let s = status(&app).unwrap();
        assert_eq!(s, vec![(sub.join("a.txt"), FileStatus::Modified)]);

        // Uusi commit alimoduulissa: S-rivi, diff näyttää commitin otsikon
        sh(&sub, &["commit", "-qam", "Uusi ominaisuus"]);
        let s = status(&app).unwrap();
        assert_eq!(s, vec![(sub.clone(), FileStatus::Submodule)]);
        assert!(diff_text(&app, &sub).unwrap().contains("Uusi ominaisuus"));
        assert_eq!(repo_root(&sub.join("a.txt")), Some(sub.clone()));
    }

    #[test]
    fn parses_log_records() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let s = format!("{a}\x1f{b}\x1fRami\x1f1700000000\x1fEka\x1fHEAD -> main, origin/main\x1e\n{b}\x1f\x1fAino\x1f1600000000\x1fJuuri\x1f\x1e\n");
        let l = parse_log(&s);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].parents, vec![b.clone()]);
        assert_eq!(l[0].refs, vec!["HEAD -> main", "origin/main"]);
        assert!(l[1].parents.is_empty() && l[1].refs.is_empty());
    }

    #[test]
    fn parses_porcelain() {
        let sha = "1".repeat(40);
        let zero = "0".repeat(40);
        let out = format!(
            "{sha} 1 1 2\nauthor Rami\nauthor-time 1700000000\nsummary Eka commit\nfilename a\n\tline1\n\
             {sha} 2 2\n\tline2\n\
             {zero} 3 3 1\nauthor Not Committed Yet\nsummary Version of a from -\nfilename a\n\tline3\n"
        );
        let b = parse_porcelain(&out);
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].as_ref().unwrap().summary, "Eka commit");
        assert!(Arc::ptr_eq(b[0].as_ref().unwrap(), b[1].as_ref().unwrap()));
        assert!(b[2].is_none());
    }

    #[test]
    fn blame_and_head_in_real_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let run = |args: &[&str]| {
            assert!(Command::new("git").arg("-C").arg(&root).args(args).output().unwrap().status.success());
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("f.txt"), "yksi\nkaksi\n").unwrap();
        run(&["add", "."]);
        run(&["-c", "user.name=Testi", "-c", "user.email=t@e", "commit", "-qm", "Alku"]);
        let f = root.join("f.txt");
        assert_eq!(repo_root(&f).as_deref(), Some(root.as_path()));
        assert_eq!(branch(&root).as_deref(), Some("main"));
        assert_eq!(head_content(&root, &f).unwrap().as_deref(), Some("yksi\nkaksi\n"));
        std::fs::write(root.join("uusi.txt"), "x\n").unwrap();
        std::fs::write(&f, "yksi\nmuutettu\n").unwrap();
        let st = status(&root).unwrap();
        assert_eq!(st, vec![(f.clone(), FileStatus::Modified), (root.join("uusi.txt"), FileStatus::Untracked)]);
        assert!(diff_text(&root, &f).unwrap().contains("-kaksi\n+muutettu"));
        assert!(diff_text(&root, &root.join("uusi.txt")).unwrap().contains("+x"));
        assert_eq!(repo_root_of_dir(&root).as_deref(), Some(root.as_path()));
        let b = blame(&root, &f, "yksi\nUUSI\nkaksi\n").unwrap();
        assert_eq!(b[0].as_ref().unwrap().author, "Testi");
        assert!(b[1].is_none());
        assert_eq!(b[2].as_ref().unwrap().summary, "Alku");
    }
}
