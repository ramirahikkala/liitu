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

fn command_for(base: &Path, query: &str) -> Command {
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
    let mut child = command_for(base, query)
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
