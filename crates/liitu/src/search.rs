//! Haku projektin tiedostojen sisällöstä (Ctrl+Shift+F).
//!
//! Git-repossa `git grep` (huomioi .gitignoren, nopea), muuten `rg` tai `grep -r`.
//! Haku on kirjaimellinen; pienillä kirjaimilla kirjoitettu haku ei välitä
//! kirjainkoosta ("smart case").

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const MAX_RESULTS: usize = 500;
const MAX_LINE_CHARS: usize = 240;

#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    /// Suhteellinen polku hakemistosta
    pub path: String,
    pub line: u32,
    /// Rivin teksti (lyhennetty)
    pub text: String,
}

fn smart_case(query: &str) -> bool {
    !query.chars().any(char::is_uppercase)
}

fn command_for(base: &Path, query: &str, list: bool) -> Command {
    let mut c = command_inner(base, query);
    if list {
        // -l: vain tiedostonimet (korvausta varten); toimii git grepille, rg:lle ja grepille
        let args: Vec<std::ffi::OsString> = c.get_args().map(|a| a.to_owned()).collect();
        let prog = c.get_program().to_owned();
        let dir = c.get_current_dir().map(Path::to_path_buf);
        let mut n = Command::new(prog);
        if let Some(d) = dir {
            n.current_dir(d);
        }
        let pos = args.iter().position(|a| a == "-e").unwrap_or(args.len());
        n.args(&args[..pos]).arg("-l").args(&args[pos..]);
        c = n;
    }
    c
}

fn command_inner(base: &Path, query: &str) -> Command {
    let icase = smart_case(query);
    if crate::git::repo_root_of_dir(base).is_some() {
        let mut c = Command::new("git");
        c.arg("-C").arg(base).args(["grep", "-n", "-I", "--no-color", "-F"]);
        // Alimoduulien sisältö mukaan (git ei salli --untracked samaan aikaan)
        let has_submodules = crate::git::repo_root_of_dir(base).is_some_and(|r| r.join(".gitmodules").exists());
        c.arg(if has_submodules { "--recurse-submodules" } else { "--untracked" });
        if icase {
            c.arg("-i");
        }
        c.arg("-e").arg(query).arg("--");
        return c;
    }
    if which("rg") {
        let mut c = Command::new("rg");
        c.current_dir(base).args(["-n", "--no-heading", "--color=never", "-F"]);
        if icase {
            c.arg("-i");
        }
        c.arg("-e").arg(query).arg(".");
        return c;
    }
    let mut c = Command::new("grep");
    c.current_dir(base).args(["-rnI", "-F", "--exclude-dir=.git", "--exclude-dir=target", "--exclude-dir=node_modules"]);
    if icase {
        c.arg("-i");
    }
    c.arg("-e").arg(query).arg(".");
    c
}

fn which(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
        .unwrap_or(false)
}

/// `polku:rivi:teksti` → Match
pub fn parse_line(l: &str) -> Option<Match> {
    let (path, rest) = l.split_once(':')?;
    let (num, text) = rest.split_once(':')?;
    let line = num.parse().ok()?;
    let path = path.strip_prefix("./").unwrap_or(path).to_string();
    let mut text = text.trim().to_string();
    if text.chars().count() > MAX_LINE_CHARS {
        text = text.chars().take(MAX_LINE_CHARS).collect::<String>() + "…";
    }
    Some(Match { path, line, text })
}

/// Ajaa haun ja palauttaa enintään MAX_RESULTS osumaa; `truncated` jos osumia oli enemmän.
pub fn search(base: &Path, query: &str) -> Result<(Vec<Match>, bool), String> {
    if query.is_empty() {
        return Ok((Vec::new(), false));
    }
    let mut child = command_for(base, query, false)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let out = child.stdout.take().ok_or(crate::tr!("ei tulostetta", "no output"))?;
    let mut results = Vec::new();
    let mut truncated = false;
    for l in BufReader::new(out).lines() {
        let Ok(l) = l else { break };
        if let Some(m) = parse_line(&l) {
            if results.len() >= MAX_RESULTS {
                truncated = true;
                break;
            }
            results.push(m);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok((results, truncated))
}

/// Kaikki tiedostot, joissa haku osuu (ei ylärajaa), täysinä polkuina.
pub fn files_matching(base: &Path, query: &str) -> Result<Vec<PathBuf>, String> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let out = command_for(base, query, true).stdin(Stdio::null()).stderr(Stdio::null()).output().map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| base.join(l.strip_prefix("./").unwrap_or(l)))
        .collect())
}

/// Korvaa kaikki osumat tekstissä (kirjaimellinen, smart case kuten haussa).
pub fn replace_in_text(text: &str, query: &str, replacement: &str) -> (String, usize) {
    let ranges = if smart_case(query) {
        // highlight_ranges hoitaa kirjainkoon; tavupituuksien muuttuessa ei korvata (kuten korostus)
        highlight_ranges(text, query)
    } else {
        text.match_indices(query).map(|(i, m)| (i, i + m.len())).collect()
    };
    if ranges.is_empty() {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (s, e) in &ranges {
        out.push_str(&text[last..*s]);
        out.push_str(replacement);
        last = *e;
    }
    out.push_str(&text[last..]);
    (out, ranges.len())
}

/// Korvaa tiedostoissa; ohittaa `skip`-ehdon täyttävät (esim. tallentamattomat välilehdet).
/// Palauttaa (osumat, tiedostot, ohitetut).
pub fn replace_in_files(files: &[PathBuf], query: &str, replacement: &str, skip: &dyn Fn(&Path) -> bool) -> (usize, usize, Vec<PathBuf>) {
    let (mut hits, mut changed, mut skipped) = (0, 0, Vec::new());
    for f in files {
        if skip(f) {
            skipped.push(f.clone());
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        let (new, n) = replace_in_text(&text, query, replacement);
        if n > 0 && std::fs::write(f, new).is_ok() {
            hits += n;
            changed += 1;
        }
    }
    (hits, changed, skipped)
}

pub fn full_path(base: &Path, m: &Match) -> PathBuf {
    base.join(&m.path)
}

/// Osuman tavuindeksit rivillä (korostusta varten), smart case.
pub fn highlight_ranges(text: &str, query: &str) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let (hay, needle) = if smart_case(query) {
        (text.to_lowercase(), query.to_lowercase())
    } else {
        (text.to_string(), query.to_string())
    };
    // to_lowercase voi muuttaa tavupituuksia (harvinaista); silloin ei korosteta
    if hay.len() != text.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = hay[from..].find(&needle) {
        let s = from + i;
        out.push((s, s + needle.len()));
        from = s + needle.len().max(1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_grep_output() {
        assert_eq!(
            parse_line("./src/a.rs:12:    let x = 1; // a:b"),
            Some(Match { path: "src/a.rs".into(), line: 12, text: "let x = 1; // a:b".into() })
        );
        assert_eq!(parse_line("Binary file x matches"), None);
    }

    #[test]
    fn highlights_smart_case() {
        assert_eq!(highlight_ranges("Foo foo", "foo"), vec![(0, 3), (4, 7)]);
        assert_eq!(highlight_ranges("Foo foo", "Foo"), vec![(0, 3)]);
    }

    #[test]
    fn replaces_smart_case() {
        assert_eq!(replace_in_text("Foo foo bar", "foo", "x"), ("x x bar".into(), 2));
        assert_eq!(replace_in_text("Foo foo bar", "Foo", "x"), ("x foo bar".into(), 1));
        assert_eq!(replace_in_text("abc", "z", "x"), ("abc".into(), 0));
        assert_eq!(replace_in_text("ääkkönen ää", "ää", "aa"), ("aakkönen aa".into(), 2));
    }

    #[test]
    fn replaces_in_files() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("a.txt"), "vanha ja vanha\n").unwrap();
        std::fs::write(d.join("b.txt"), "vanha\n").unwrap();
        std::fs::write(d.join("c.txt"), "muuta\n").unwrap();
        let mut files = files_matching(d, "vanha").unwrap();
        files.sort();
        assert_eq!(files, vec![d.join("a.txt"), d.join("b.txt")]);
        let skip_b = |p: &Path| p.ends_with("b.txt");
        let (hits, changed, skipped) = replace_in_files(&files, "vanha", "uusi", &skip_b);
        assert_eq!((hits, changed, skipped.len()), (2, 1, 1));
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "uusi ja uusi\n");
        assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "vanha\n");
    }

    #[test]
    fn searches_real_repo() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("a.txt"), "eka\nNeula heinäsuovassa\n").unwrap();
        std::fs::write(d.join("b.txt"), "ei mitään\n").unwrap();
        let (r, t) = search(d, "neula").unwrap();
        assert!(!t);
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].path.as_str(), r[0].line), ("a.txt", 2));
        assert!(search(d, "Neula").unwrap().0.len() == 1);
        assert!(search(d, "NEULA").unwrap().0.is_empty());
    }
}
