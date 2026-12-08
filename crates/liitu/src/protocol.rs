//! Socket-protokolla: yksi JSON-olio per rivi kumpaankin suuntaan.
//!
//! Sama protokolla palvelee paikallista `liitu`-komentoa, konteista tulevia
//! pyyntöjä ja `liitu mcp` -siltaa. Pidetään tarkoituksella pienenä ja tiukkana:
//! tuntemattomat kentät hylätään ja arvot validoidaan ennen käsittelyä.

use serde::{Deserialize, Serialize};

/// Yhden pyyntörivin maksimipituus tavuina.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub const MAX_LINE: u64 = 64 * 1024;
const MAX_PATH: usize = 4096;
const MAX_NOTE: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// Avaa tiedosto tai kansio. Rivit ovat 1-pohjaisia; `end_line` valitsee alueen.
    Open {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_line: Option<u32>,
    },
    /// Avaa tiedosto (tarvittaessa) ja korosta rivit start_line..=end_line.
    Highlight {
        path: String,
        start_line: u32,
        end_line: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Poista korostukset yhdestä tiedostosta tai kaikista.
    ClearHighlights {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// Avoimet tiedostot, aktiivinen tiedosto, kursori ja valinta.
    GetState {},
    /// Onko tiedosto jo auki tässä editorissa? Kontin asiakas kysyy tätä
    /// hostilta ennen kuin se päättää, kumpaan editoriin pyyntö menee.
    IsOpen { path: String },
    /// Uusi tyhjä ikkuna.
    NewWindow {},
    Ping {},
}

impl Request {
    pub fn validate(&self) -> Result<(), String> {
        fn path_ok(p: &str) -> Result<(), String> {
            if p.is_empty() || p.len() > MAX_PATH || p.contains('\0') {
                return Err("virheellinen polku".into());
            }
            Ok(())
        }
        match self {
            Request::Open { path, line, end_line } => {
                path_ok(path)?;
                if *line == Some(0) || *end_line == Some(0) {
                    return Err(crate::tr!("rivinumerot alkavat ykkösestä", "line numbers start at 1"));
                }
                if let (Some(l), Some(e)) = (line, end_line) {
                    if e < l {
                        return Err("end_line < line".into());
                    }
                }
                if end_line.is_some() && line.is_none() {
                    return Err(crate::tr!("end_line vaatii myös line-kentän", "end_line also requires line"));
                }
                Ok(())
            }
            Request::Highlight { path, start_line, end_line, note } => {
                path_ok(path)?;
                if *start_line == 0 || end_line < start_line {
                    return Err("virheellinen rivialue".into());
                }
                if note.as_ref().is_some_and(|n| n.len() > MAX_NOTE) {
                    return Err(crate::tr!("liian pitkä huomautus", "note too long"));
                }
                Ok(())
            }
            Request::ClearHighlights { path: Some(p) } => path_ok(p),
            Request::IsOpen { path } => path_ok(path),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Response {
    pub fn ok(result: serde_json::Value) -> Self {
        Response { ok: true, result: Some(result), error: None }
    }
    pub fn err(msg: impl Into<String>) -> Self {
        Response { ok: false, result: None, error: Some(msg.into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_fields_and_commands() {
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"ping","x":1}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"exec","path":"/bin/sh"}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"open","path":"/a","exec":1}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"get_state"}"#).is_ok());
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"is_open","path":"/a"}"#).is_ok());
    }

    #[test]
    fn validates_ranges() {
        let r: Request =
            serde_json::from_str(r#"{"cmd":"highlight","path":"/a","start_line":5,"end_line":2}"#)
                .unwrap();
        assert!(r.validate().is_err());
        let r: Request = serde_json::from_str(r#"{"cmd":"open","path":"/a","line":0}"#).unwrap();
        assert!(r.validate().is_err());
        let r: Request = serde_json::from_str(r#"{"cmd":"open","path":"/a","line":3}"#).unwrap();
        assert!(r.validate().is_ok());
    }
}
