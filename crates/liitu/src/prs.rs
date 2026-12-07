//! Avoimet pull requestit: GitHub (`gh`) ja Azure DevOps (`az repos`).
//!
//! Palvelu tunnistetaan remote-osoitteesta. Komentorivityökalut hoitavat
//! kirjautumisen; jos pääsy puuttuu, palautetaan selkeä ohje.

use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq)]
pub enum Provider {
    GitHub { owner: String, repo: String },
    AzureDevOps { org: String, project: String, repo: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub branch: String,
    pub url: String,
    pub draft: bool,
}

fn strip_git(s: &str) -> &str {
    let s = s.trim_end_matches('/');
    s.strip_suffix(".git").unwrap_or(s)
}

/// Tunnistaa palvelun remote-osoitteesta.
pub fn detect(url: &str) -> Option<Provider> {
    let url = url.trim();
    // GitHub: git@github.com:o/r.git, https://github.com/o/r(.git), ssh://git@github.com/o/r
    for prefix in ["git@github.com:", "https://github.com/", "http://github.com/", "ssh://git@github.com/"] {
        if let Some(rest) = url.strip_prefix(prefix) {
            let mut parts = strip_git(rest).splitn(2, '/');
            let (owner, repo) = (parts.next()?, parts.next()?);
            if owner.is_empty() || repo.is_empty() || repo.contains('/') {
                return None;
            }
            return Some(Provider::GitHub { owner: owner.into(), repo: repo.into() });
        }
    }
    // https://github.com-tyyppinen osoite käyttäjänimellä: https://user@github.com/o/r
    if let Some(i) = url.find("@github.com/") {
        if url.starts_with("https://") {
            return detect(&format!("https://github.com/{}", &url[i + "@github.com/".len()..]));
        }
    }
    // Azure DevOps SSH: git@ssh.dev.azure.com:v3/org/project/repo
    if let Some(rest) = url.strip_prefix("git@ssh.dev.azure.com:v3/") {
        let p: Vec<&str> = strip_git(rest).split('/').collect();
        if p.len() == 3 {
            return Some(Provider::AzureDevOps { org: p[0].into(), project: decode(p[1]), repo: decode(p[2]) });
        }
        return None;
    }
    // Azure DevOps HTTPS: https://[user@]dev.azure.com/org/project/_git/repo
    if let Some(i) = url.find("dev.azure.com/") {
        let p: Vec<&str> = strip_git(&url[i + "dev.azure.com/".len()..]).split('/').collect();
        if p.len() == 4 && p[2] == "_git" {
            return Some(Provider::AzureDevOps { org: p[0].into(), project: decode(p[1]), repo: decode(p[3]) });
        }
        return None;
    }
    // Vanha muoto: https://org.visualstudio.com/[DefaultCollection/]project/_git/repo
    if let Some(i) = url.find(".visualstudio.com/") {
        let host_start = url.find("://").map(|j| j + 3).unwrap_or(0);
        let host = &url[host_start..i];
        let org = host.rsplit('@').next()?;
        let mut p: Vec<&str> = strip_git(&url[i + ".visualstudio.com/".len()..]).split('/').collect();
        if p.first() == Some(&"DefaultCollection") {
            p.remove(0);
        }
        if p.len() == 3 && p[1] == "_git" {
            return Some(Provider::AzureDevOps { org: org.into(), project: decode(p[0]), repo: decode(p[2]) });
        }
    }
    None
}

/// %20 → välilyönti (ADO-projektien nimissä yleistä).
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Provider {
    pub fn name(&self) -> &'static str {
        match self {
            Provider::GitHub { .. } => "GitHub",
            Provider::AzureDevOps { .. } => "Azure DevOps",
        }
    }
}

fn run(cmd: &str, args: &[&str], dir: &Path) -> Result<String, String> {
    let out = Command::new(cmd)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                match cmd {
                    "gh" => crate::tr!("gh-komentoa ei löydy – asenna GitHub CLI", "gh command not found – install GitHub CLI"),
                    _ => crate::tr!("az-komentoa ei löydy – asenna Azure CLI ja: az extension add --name azure-devops", "az command not found – install Azure CLI and: az extension add --name azure-devops"),
                }
            } else {
                format!("{cmd}: {e}")
            }
        })?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    Err(explain_error(cmd, &String::from_utf8_lossy(&out.stderr)))
}

/// Komentorivityökalun virhe → ymmärrettävä ohje.
pub fn explain_error(cmd: &str, stderr: &str) -> String {
    let s = stderr.to_lowercase();
    match cmd {
        "gh" if s.contains("gh auth login") || s.contains("not logged") || s.contains("authentication") => {
            crate::tr!("Ei kirjautunut: gh auth login", "Not logged in: gh auth login")
        }
        "gh" if s.contains("could not resolve") || s.contains("not found") => {
            crate::tr!("Repoa ei löydy tai ei pääsyä (tarkista gh auth status)", "Repository not found or no access (check gh auth status)")
        }
        "az" if s.contains("is misspelled or not recognized") || s.contains("extension") && s.contains("devops") => {
            crate::tr!("Asenna laajennus: az extension add --name azure-devops", "Install the extension: az extension add --name azure-devops")
        }
        "az" if s.contains("az login") || s.contains("az devops login") || s.contains("authenticat") || s.contains("401") => {
            crate::tr!("Ei kirjautunut: az login (tai az devops login PAT-tokenilla)", "Not logged in: az login (or az devops login with a PAT)")
        }
        "az" if s.contains("tf401019") || s.contains("does not exist") || s.contains("403") => {
            crate::tr!("Repoa ei löydy tai ei pääsyä", "Repository not found or no access")
        }
        _ => {
            let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or(crate::trs!("tuntematon virhe", "unknown error"));
            format!("{cmd}: {}", first.trim())
        }
    }
}

pub fn parse_gh(json: &str) -> Result<Vec<Pr>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("gh: {e}"))?;
    let list = v.as_array().ok_or(crate::tr!("gh: odottamaton vastaus", "gh: unexpected response"))?;
    Ok(list
        .iter()
        .map(|p| Pr {
            number: p["number"].as_u64().unwrap_or(0),
            title: p["title"].as_str().unwrap_or("").into(),
            author: p["author"]["login"].as_str().unwrap_or("").into(),
            branch: p["headRefName"].as_str().unwrap_or("").into(),
            url: p["url"].as_str().unwrap_or("").into(),
            draft: p["isDraft"].as_bool().unwrap_or(false),
        })
        .collect())
}

pub fn parse_ado(json: &str) -> Result<Vec<Pr>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("az: {e}"))?;
    let list = v.as_array().ok_or(crate::tr!("az: odottamaton vastaus", "az: unexpected response"))?;
    Ok(list
        .iter()
        .map(|p| {
            let id = p["pullRequestId"].as_u64().unwrap_or(0);
            let web = p["repository"]["webUrl"].as_str().unwrap_or("");
            Pr {
                number: id,
                title: p["title"].as_str().unwrap_or("").into(),
                author: p["createdBy"]["displayName"].as_str().unwrap_or("").into(),
                branch: p["sourceRefName"].as_str().unwrap_or("").trim_start_matches("refs/heads/").into(),
                url: if web.is_empty() { String::new() } else { format!("{web}/pullrequest/{id}") },
                draft: p["isDraft"].as_bool().unwrap_or(false),
            }
        })
        .collect())
}

/// Hakee avoimet PR:t. Ajetaan taustasäikeessä (verkkokutsu).
pub fn fetch(root: &Path) -> Result<(Provider, Vec<Pr>), String> {
    let url = crate::git::remote_url(root).ok_or(crate::tr!("Repolla ei ole remotea", "The repository has no remote"))?;
    let provider = detect(&url).ok_or_else(|| crate::tr!("Tuntematon palvelu: {url}", "Unknown service: {url}"))?;
    let prs = match &provider {
        Provider::GitHub { owner, repo } => {
            let r = format!("{owner}/{repo}");
            let json = run(
                "gh",
                &["pr", "list", "-R", &r, "--state", "open", "--limit", "50", "--json",
                  "number,title,author,headRefName,url,isDraft"],
                root,
            )?;
            parse_gh(&json)?
        }
        Provider::AzureDevOps { org, project, repo } => {
            let org_url = format!("https://dev.azure.com/{org}");
            let json = run(
                "az",
                &["repos", "pr", "list", "--organization", &org_url, "--project", project,
                  "--repository", repo, "--status", "active", "--top", "50", "--output", "json"],
                root,
            )?;
            parse_ado(&json)?
        }
    };
    Ok((provider, prs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gh(o: &str, r: &str) -> Option<Provider> {
        Some(Provider::GitHub { owner: o.into(), repo: r.into() })
    }
    fn ado(o: &str, p: &str, r: &str) -> Option<Provider> {
        Some(Provider::AzureDevOps { org: o.into(), project: p.into(), repo: r.into() })
    }

    #[test]
    fn detects_github() {
        assert_eq!(detect("git@github.com:ramirahikkala/liitu.git"), gh("ramirahikkala", "liitu"));
        assert_eq!(detect("https://github.com/o/r"), gh("o", "r"));
        assert_eq!(detect("https://github.com/o/r.git/"), gh("o", "r"));
        assert_eq!(detect("https://user@github.com/o/r.git"), gh("o", "r"));
        assert_eq!(detect("ssh://git@github.com/o/r.git"), gh("o", "r"));
        assert_eq!(detect("https://gitlab.com/o/r"), None);
    }

    #[test]
    fn detects_azure_devops() {
        assert_eq!(detect("https://dev.azure.com/org/Proj/_git/repo"), ado("org", "Proj", "repo"));
        assert_eq!(detect("https://org@dev.azure.com/org/My%20Proj/_git/repo"), ado("org", "My Proj", "repo"));
        assert_eq!(detect("git@ssh.dev.azure.com:v3/org/Proj/repo"), ado("org", "Proj", "repo"));
        assert_eq!(detect("https://org.visualstudio.com/Proj/_git/repo"), ado("org", "Proj", "repo"));
        assert_eq!(
            detect("https://org.visualstudio.com/DefaultCollection/Proj/_git/repo"),
            ado("org", "Proj", "repo")
        );
    }

    #[test]
    fn parses_cli_output() {
        let g = r#"[{"number":7,"title":"Lisää haku","author":{"login":"rami"},"headRefName":"haku","url":"https://github.com/o/r/pull/7","isDraft":true}]"#;
        let p = parse_gh(g).unwrap();
        assert_eq!(p[0].number, 7);
        assert_eq!(p[0].author, "rami");
        assert!(p[0].draft);
        let a = r#"[{"pullRequestId":42,"title":"Korjaus","createdBy":{"displayName":"Aino V"},"sourceRefName":"refs/heads/fix/x","isDraft":false,"repository":{"webUrl":"https://dev.azure.com/org/Proj/_git/repo"}}]"#;
        let p = parse_ado(a).unwrap();
        assert_eq!(p[0].branch, "fix/x");
        assert_eq!(p[0].url, "https://dev.azure.com/org/Proj/_git/repo/pullrequest/42");
    }

    #[test]
    fn explains_access_problems() {
        assert!(explain_error("gh", "To get started with GitHub CLI, please run:  gh auth login").contains("gh auth login"));
        assert!(explain_error("az", "ERROR: 'repos' is misspelled or not recognized by the system.").contains("azure-devops"));
        assert!(explain_error("az", "Please run 'az login' to setup account.").contains("az login"));
    }
}
