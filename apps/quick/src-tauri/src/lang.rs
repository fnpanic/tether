//! TetherQS speaks German on a German system and English on any other. The window's own texts are in
//! `src/lang.ts`; a text made here carries both languages ([`Both`]): the log and the command line
//! get the English one, the window and dialogs the system's.

use std::{fmt, sync::OnceLock};

/// Build one with [`both!`]. A bare detail (`String`, e.g. of the system) is the same in both.
#[derive(Clone, Debug, PartialEq)]
pub struct Both {
    pub en: String,
    pub de: String,
}

/// English and German text with the same named arguments: `format!` refuses one that a language
/// leaves out.
macro_rules! both {
    ($en:literal, $de:literal $(, $n:ident = $v:expr)* $(,)?) => {
        $crate::lang::Both { en: format!($en $(, $n = $v)*), de: format!($de $(, $n = $v)*) }
    };
}
pub(crate) use both;

impl Both {
    pub fn shown(&self) -> &str {
        if german() { &self.de } else { &self.en }
    }
}

impl From<String> for Both {
    fn from(s: String) -> Self {
        Self { de: s.clone(), en: s }
    }
}

/// For the log: always English.
impl fmt::Display for Both {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.en)
    }
}

/// For the window.
impl serde::Serialize for Both {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.shown())
    }
}

pub fn german() -> bool {
    static GERMAN: OnceLock<bool> = OnceLock::new();
    *GERMAN.get_or_init(|| {
        // Debug builds: the language for tests, as TETHER_PROFILE in main.rs.
        #[cfg(debug_assertions)]
        if let Ok(l) = std::env::var("TETHER_LANG") {
            return is_german(&l);
        }
        is_german(&sys_locale::get_locale().unwrap_or_default())
    })
}

/// `de`, `de-AT`, `de_CH.UTF-8`, but not `den` or `en-DE`.
fn is_german(locale: &str) -> bool {
    locale.split(['-', '_', '.']).next().is_some_and(|l| l.eq_ignore_ascii_case("de"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn german_only_on_a_german_system() {
        assert!(["de", "de-DE", "DE-at", "de_CH.UTF-8"].into_iter().all(is_german));
        assert!(["", "en-US", "en-DE", "fr-FR", "den-CA", "nl"].into_iter().all(|l| !is_german(l)));
    }

    #[test]
    fn a_detail_is_kept_in_both_and_the_log_is_english() {
        let b = both!("could not restart: {e}", "Neustart nicht möglich: {e}", e = "os error 5");
        assert_eq!((b.to_string().as_str(), b.de.as_str()), ("could not restart: os error 5", "Neustart nicht möglich: os error 5"));
        assert_eq!(Both::from("os error 5".to_owned()), both!("os error 5", "os error 5"));
    }

    /// The window has a label for every permission the backend names.
    #[test]
    fn every_permission_has_a_label() {
        let texts = include_str!("../../src/lang.ts");
        for (name, _) in crate::commands::PERMS {
            assert!(texts.contains(&format!("\"perm.{name}\": ")), "{name}");
        }
    }
}
