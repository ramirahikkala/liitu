//! Sumea haku tiedostopoluille (Sublimen "Goto Anything" -tyyliin).
//!
//! Hakusanan merkkien pitää löytyä polusta samassa järjestyksessä. Pisteitä
//! saa osumista tiedostonimessä, sanojen alussa (`/`, `_`, `-`, `.`,
//! camelCase) ja peräkkäisistä osumista. Välilyönti erottaa hakusanat, jotka
//! kaikkien pitää osua.

/// Pisteet ja osuneiden merkkien tavuindeksit polussa (korostusta varten).
pub fn score(query: &str, path: &str) -> Option<(i32, Vec<usize>)> {
    let mut total = 0;
    let mut indices = Vec::new();
    let mut any = false;
    for token in query.split_whitespace() {
        any = true;
        let (s, idx) = score_token(token, path)?;
        total += s;
        indices.extend(idx);
    }
    if !any {
        return Some((0, Vec::new()));
    }
    indices.sort_unstable();
    indices.dedup();
    // Lyhyemmät polut hieman edelle
    total -= (path.len() / 8) as i32;
    Some((total, indices))
}

fn is_boundary(prev: Option<char>, c: char) -> bool {
    match prev {
        None => true,
        Some(p) => matches!(p, '/' | '_' | '-' | '.' | ' ') || (p.is_lowercase() && c.is_uppercase()),
    }
}

/// Greedy-osuma alkaen kohdasta `from`; palauttaa pisteet ja indeksit.
fn match_from(query: &[char], chars: &[(usize, char)], from: usize, name_start: usize) -> Option<(i32, Vec<usize>)> {
    let mut qi = 0;
    let mut score = 0;
    let mut idx = Vec::with_capacity(query.len());
    let mut last: Option<usize> = None;
    for (ci, &(byte, c)) in chars.iter().enumerate().skip(from) {
        if qi == query.len() {
            break;
        }
        if c.to_lowercase().eq(query[qi].to_lowercase()) {
            let prev = if ci == 0 { None } else { Some(chars[ci - 1].1) };
            score += 1;
            if is_boundary(prev, c) {
                score += 8;
            }
            if last == Some(ci.wrapping_sub(1)) {
                score += 6;
            } else if let Some(l) = last {
                score -= ((ci - l) as i32).min(10) / 2;
            }
            if byte >= name_start {
                score += 4;
            }
            if c == query[qi] && c.is_uppercase() {
                score += 1;
            }
            idx.push(byte);
            last = Some(ci);
            qi += 1;
        }
    }
    if qi < query.len() {
        return None;
    }
    // Osuma kattaa kokonaisen sanan ("tab" → "tab.rs" ennen "table.md")
    if let Some(l) = last {
        match chars.get(l + 1) {
            None => score += 10,
            Some(&(_, c)) if matches!(c, '.' | '/' | '_' | '-' | ' ') => score += 10,
            _ => {}
        }
    }
    Some((score, idx))
}

fn score_token(token: &str, path: &str) -> Option<(i32, Vec<usize>)> {
    let query: Vec<char> = token.chars().collect();
    let chars: Vec<(usize, char)> = path.char_indices().collect();
    let name_start = path.rfind('/').map(|i| i + 1).unwrap_or(0);
    let name_char_start = chars.iter().position(|&(b, _)| b >= name_start).unwrap_or(0);
    let first = query.first()?.to_lowercase().collect::<String>();

    let mut best: Option<(i32, Vec<usize>)> = None;
    // Kokeillaan alkuja ensimmäisen merkin jokaisesta esiintymästä (paras voittaa)
    for (ci, &(_, c)) in chars.iter().enumerate() {
        if c.to_lowercase().collect::<String>() != first {
            continue;
        }
        if let Some((mut s, idx)) = match_from(&query, &chars, ci, name_start) {
            // Koko hakusana tiedostonimessä: iso bonus
            if ci >= name_char_start {
                s += 20;
                if ci == name_char_start {
                    s += 10;
                }
            }
            if best.as_ref().is_none_or(|(b, _)| s > *b) {
                best = Some((s, idx));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank<'a>(q: &str, paths: &[&'a str]) -> Vec<&'a str> {
        let mut v: Vec<(i32, &str)> = paths.iter().filter_map(|p| score(q, p).map(|(s, _)| (s, *p))).collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        v.into_iter().map(|(_, p)| p).collect()
    }

    #[test]
    fn requires_subsequence() {
        assert!(score("tab", "src/ui/tab.rs").is_some());
        assert!(score("bat", "src/ui/tab.rs").is_none());
        assert!(score("", "x").is_some());
    }

    #[test]
    fn prefers_filename_matches() {
        let paths = ["crates/liitu/src/ui/tab.rs", "crates/liitu/src/ui/tree.rs", "docs/table.md", "target/debug/build"];
        assert_eq!(rank("tab", &paths)[0], "crates/liitu/src/ui/tab.rs");
        assert_eq!(rank("tree", &paths)[0], "crates/liitu/src/ui/tree.rs");
    }

    #[test]
    fn word_starts_and_multiple_tokens() {
        let paths = ["src/ui/gitview.rs", "src/git.rs", "src/ui/window.rs"];
        assert_eq!(rank("gv", &paths)[0], "src/ui/gitview.rs");
        assert_eq!(rank("ui win", &paths), vec!["src/ui/window.rs"]);
        assert_eq!(rank("git", &paths)[0], "src/git.rs");
    }

    #[test]
    fn returns_highlight_indices() {
        let (_, idx) = score("tab", "ui/tab.rs").unwrap();
        assert_eq!(idx, vec![3, 4, 5]);
    }
}
