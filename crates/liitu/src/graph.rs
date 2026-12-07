//! Commit-graafin kaistat (lanes) historianäkymää varten.
//!
//! Jokainen rivi on yksi commit. Kaista on pystysuora viiva, joka "odottaa"
//! tiettyä committia. Rivin yläpuoliskossa viivat tulevat edellisestä rivistä
//! (lapsista) tähän committiin tai jatkuvat ohi; alapuoliskossa viivat lähtevät
//! commitista sen vanhempiin tai jatkuvat ohi.

use crate::git::LogCommit;

#[derive(Debug, Clone, PartialEq)]
pub struct GraphRow {
    /// Commitin kaista (pallon paikka)
    pub node: usize,
    /// Yläpuolisko: (kaista rivin yläreunassa, kaista keskellä)
    pub top: Vec<(usize, usize)>,
    /// Alapuolisko: (kaista keskellä, kaista rivin alareunassa)
    pub bottom: Vec<(usize, usize)>,
    pub merge: bool,
}

/// Laskee rivit ja graafin leveyden kaistoina.
pub fn layout(commits: &[LogCommit]) -> (Vec<GraphRow>, usize) {
    let mut lanes: Vec<Option<&str>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    let mut width = 1;

    fn free_slot(lanes: &mut Vec<Option<&str>>) -> usize {
        match lanes.iter().position(Option::is_none) {
            Some(i) => i,
            None => {
                lanes.push(None);
                lanes.len() - 1
            }
        }
    }

    for c in commits {
        let hash = c.hash.as_str();
        let incoming = lanes.iter().position(|l| *l == Some(hash));
        let node = match incoming {
            Some(i) => i,
            None => free_slot(&mut lanes),
        };

        // Yläpuolisko: kaikki tähän committiin päättyvät kaistat kohti palloa, muut suoraan
        let mut top = Vec::new();
        for (i, l) in lanes.iter().enumerate() {
            match l {
                Some(h) if *h == hash => top.push((i, node)),
                Some(_) => top.push((i, i)),
                None => {}
            }
        }
        for l in lanes.iter_mut() {
            if *l == Some(hash) {
                *l = None;
            }
        }
        let passing: Vec<usize> = lanes.iter().enumerate().filter(|(_, l)| l.is_some()).map(|(i, _)| i).collect();

        // Alapuolisko: vanhemmat (ensimmäinen jatkaa samaa kaistaa, jos mahdollista)
        let mut bottom: Vec<(usize, usize)> = passing.iter().map(|&i| (i, i)).collect();
        for (k, p) in c.parents.iter().enumerate() {
            let p = p.as_str();
            if let Some(j) = lanes.iter().position(|l| *l == Some(p)) {
                if k == 0 && j > node && lanes[node].is_none() {
                    // Ensimmäinen vanhempi jatkaa tämän commitin kaistalla; sivukaista kääntyy tänne
                    lanes[node] = Some(p);
                    lanes[j] = None;
                    if let Some(e) = bottom.iter_mut().find(|e| **e == (j, j)) {
                        e.1 = node;
                    }
                    bottom.push((node, node));
                } else {
                    bottom.push((node, j)); // liittyy olemassa olevaan kaistaan
                }
                continue;
            }
            let j = if k == 0 && lanes[node].is_none() { node } else { free_slot(&mut lanes) };
            lanes[j] = Some(p);
            bottom.push((node, j));
        }
        while lanes.last() == Some(&None) {
            lanes.pop();
        }
        width = width.max(lanes.len()).max(node + 1);
        rows.push(GraphRow { node, top, bottom, merge: c.parents.len() > 1 });
    }
    (rows, width)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(hash: &str, parents: &[&str]) -> LogCommit {
        LogCommit {
            hash: hash.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: String::new(),
            time: 0,
            summary: String::new(),
            refs: Vec::new(),
        }
    }

    #[test]
    fn linear_history_is_one_lane() {
        let (rows, width) = layout(&[c("c", &["b"]), c("b", &["a"]), c("a", &[])]);
        assert_eq!(width, 1);
        assert!(rows.iter().all(|r| r.node == 0));
        assert_eq!(rows[1].top, vec![(0, 0)]);
        assert!(rows[2].bottom.is_empty());
    }

    #[test]
    fn merge_branches_and_joins() {
        // M = yhdistää A:n ja B:n, molemmat haarautuvat C:stä
        let commits = [c("m", &["a", "b"]), c("b", &["c"]), c("a", &["c"]), c("c", &[])];
        let (rows, width) = layout(&commits);
        assert_eq!(width, 2);
        assert!(rows[0].merge);
        assert_eq!(rows[0].bottom, vec![(0, 0), (0, 1)]);
        assert_eq!(rows[1].node, 1); // b omalla kaistallaan
        assert_eq!(rows[2].node, 0); // a pääkaistalla
        // a jatkaa pääkaistalla kohti c:tä, b:n kaista kääntyy siihen
        assert!(rows[2].bottom.contains(&(1, 0)) && rows[2].bottom.contains(&(0, 0)));
        assert_eq!(rows[3].node, 0);
        assert_eq!(rows[3].top, vec![(0, 0)]);
    }

    #[test]
    fn separate_branch_tips_get_own_lanes() {
        let commits = [c("x", &["base"]), c("y", &["base"]), c("base", &[])];
        let (rows, width) = layout(&commits);
        assert_eq!(width, 2);
        assert_eq!((rows[0].node, rows[1].node), (0, 1));
        assert!(rows[1].bottom.contains(&(1, 0))); // y yhtyy base-kaistaan
        assert_eq!(rows[2].top, vec![(0, 0)]);
    }
}
