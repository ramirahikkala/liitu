//! Käyttöliittymän kieli: suomi tai englanti.
//!
//! Tekstit kirjoitetaan suoraan käyttökohtaan molemmilla kielillä:
//! `tr!("Tallennettu {}", "Saved {}", nimi)`. Kieli valitaan kerran
//! käynnistyksessä: `LIITU_LANG`, asetustiedoston `language`, järjestelmän `LANG`.

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lang {
    Fi,
    En,
}

impl Lang {
    pub fn parse(s: &str) -> Option<Lang> {
        let s = s.trim().to_lowercase();
        if s.starts_with("fi") || s == "suomi" || s == "finnish" {
            Some(Lang::Fi)
        } else if s.starts_with("en") || s == "english" || s == "englanti" {
            Some(Lang::En)
        } else {
            None
        }
    }
}

/// Järjestelmän kieli (LC_ALL > LC_MESSAGES > LANG); oletus englanti.
pub fn system_lang() -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var) {
            if !v.is_empty() && v != "C" && v != "POSIX" && !v.starts_with("C.") {
                return Lang::parse(&v).unwrap_or(Lang::En);
            }
        }
    }
    Lang::En
}

/// Asettaa kielen: ympäristömuuttuja voittaa asetuksen, asetus järjestelmän kielen.
pub fn init(configured: Option<&str>) {
    let lang = std::env::var("LIITU_LANG")
        .ok()
        .and_then(|v| Lang::parse(&v))
        .or_else(|| configured.and_then(Lang::parse))
        .unwrap_or_else(system_lang);
    set(lang);
}

pub fn set(lang: Lang) {
    ENGLISH.store(lang == Lang::En, Ordering::Relaxed);
}

pub fn is_en() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// `tr!("suomeksi {}", "in English {}", arg)` → String nykyisellä kielellä.
#[macro_export]
macro_rules! tr {
    ($fi:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::is_en() { format!($en $(, $arg)*) } else { format!($fi $(, $arg)*) }
    };
}

/// `trs!("suomeksi", "in English")` → &'static str (ei muotoiluargumentteja).
#[macro_export]
macro_rules! trs {
    ($fi:literal, $en:literal $(,)?) => {
        if $crate::i18n::is_en() { $en } else { $fi }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_language_names() {
        assert_eq!(Lang::parse("fi_FI.UTF-8"), Some(Lang::Fi));
        assert_eq!(Lang::parse("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(Lang::parse("Suomi"), Some(Lang::Fi));
        assert_eq!(Lang::parse("de_DE"), None);
    }
}
