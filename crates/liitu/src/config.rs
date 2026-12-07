//! `~/.config/liitu/config.toml`
//!
//! ```toml
//! theme = "dark"        # "dark" (Liitutaulu) | "light" (Paperi) | "auto"
//! font_size = 11
//! font_family = "JetBrains Mono"
//! blame = "line"        # "line" | "all" | "off"
//! minimap = true
//!
//! [[remote]]
//! name = "devenv"
//! # oletus: ~/.local/state/liitu/remote/<name>
//! # socket_dir = "~/.local/state/liitu/remote/devenv"
//! mounts = [{ container = "/workspace", host = "~/devenv/workspace" }]
//! ```

use serde::Deserialize;
use std::path::{Path, PathBuf};

use crate::paths::{Mount, Origin};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub font_size: Option<f64>,
    #[serde(default)]
    pub font_family: Option<String>,
    /// "line" | "all" | "off"
    #[serde(default)]
    pub blame: Option<String>,
    #[serde(default)]
    pub minimap: Option<bool>,
    /// "fi" | "en"; oletus järjestelmän kieli
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub remote: Vec<RemoteConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteConfig {
    pub name: String,
    #[serde(default)]
    pub socket_dir: Option<String>,
    pub mounts: Vec<MountConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MountConfig {
    pub container: String,
    pub host: String,
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

pub fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None if p == "~" => home(),
        None => PathBuf::from(p),
    }
}

fn xdg(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(default))
}

pub fn config_path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("liitu/config.toml")
}

impl Config {
    pub fn load() -> Result<Config, String> {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
}

impl RemoteConfig {
    pub fn socket_dir(&self) -> PathBuf {
        match &self.socket_dir {
            Some(d) => expand(d),
            None => xdg("XDG_STATE_HOME", ".local/state").join("liitu/remote").join(&self.name),
        }
    }

    /// Rakentaa Originin. Mountit, joiden host-hakemistoa ei ole, ohitetaan varoituksella.
    pub fn origin(&self) -> Result<Origin, String> {
        let valid_name = !self.name.is_empty()
            && self.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !valid_name {
            return Err(crate::tr!("remote-nimi saa sisältää vain a-z, 0-9, - ja _: {:?}", "remote name may only contain a-z, 0-9, - and _: {:?}", self.name));
        }
        let mut mounts = Vec::new();
        for m in &self.mounts {
            let container = crate::paths::normalize_lexical(Path::new(&m.container))
                .ok_or_else(|| crate::tr!("{}: container-polun pitää olla absoluuttinen", "{}: container path must be absolute", self.name))?;
            match expand(&m.host).canonicalize() {
                Ok(host) => mounts.push(Mount { container, host }),
                Err(e) => eprintln!("liitu: remote {}: ohitetaan {}: {e}", self.name, m.host),
            }
        }
        if mounts.is_empty() {
            return Err(crate::tr!("remote {}: ei yhtään käytettävää mountia", "remote {}: no usable mounts", self.name));
        }
        Ok(Origin::Remote { mounts })
    }
}
