//! Every window speaks German on a German system and English on any other, unless Settings names a
//! language. The texts are in `src/lib/lang.ts`; the window's address says which language (`lang=de`,
//! app.rs). Errors, log lines and the command line are English here: the window looks a known
//! sentence up there (`core.` keys).

use std::sync::OnceLock;

use hbb_common::config::LocalConfig;

/// The person's own choice (per Windows or macOS user): `de`, `en` or not set (as the system).
const OPTION: &str = "tether-language";

pub fn german() -> bool {
    static SYSTEM: OnceLock<String> = OnceLock::new();
    // Also in release builds: the release check (e2e/release-check.mjs) runs the files that are
    // handed out, on a PC of any language.
    if let Ok(l) = std::env::var("TETHER_LANG") {
        return is_german(&l);
    }
    let own = choice();
    is_german(if own.is_empty() { SYSTEM.get_or_init(|| sys_locale::get_locale().unwrap_or_default()) } else { &own })
}

pub fn choice() -> String {
    LocalConfig::get_option(OPTION)
}

pub fn choose(language: &str) -> Result<(), String> {
    if !["", "de", "en"].contains(&language) {
        return Err("unsupported language".to_owned());
    }
    LocalConfig::set_option(OPTION.to_owned(), language.to_owned());
    Ok(())
}

/// `de`, `de-AT`, `de_CH.UTF-8`, but not `den` or `en-DE`.
fn is_german(locale: &str) -> bool {
    locale.split(['-', '_', '.']).next().is_some_and(|l| l.eq_ignore_ascii_case("de"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn german_only_on_a_german_system() {
        assert!(["de", "de-DE", "DE-at", "de_CH.UTF-8"].into_iter().all(is_german));
        assert!(["", "en-US", "en-DE", "fr-FR", "den-CA", "nl"].into_iter().all(|l| !is_german(l)));
        assert!(choose("fr").is_err());
    }

    fn sources(dir: &Path, out: &mut String) {
        for e in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
            if e.is_dir() {
                // The core's own translations have the sentences too, also those no code sends any more.
                if !e.ends_with("rustdesk/src/lang") {
                    sources(&e, out);
                }
            } else if e.extension().is_some_and(|x| x == "rs") && !e.ends_with("lang.rs") {
                out.push_str(&String::from_utf8_lossy(&std::fs::read(&e).unwrap()));
            }
        }
    }

    /// The window translates a sentence of this app or the core only when it is word for word the
    /// one in its table: a sentence changed here but not there would be shown in English.
    #[test]
    fn every_translated_sentence_is_one_the_sources_have() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut rs = String::new();
        for d in ["src", "../../../vendor/rustdesk/src", "../../../vendor/rustdesk/libs", "../../../crates"] {
            sources(&root.join(d), &mut rs);
        }
        let table = include_str!("../../src/lib/lang.ts");
        let core: Vec<&str> = table.lines().filter(|l| l.trim_start().starts_with("\"core.")).map(|l| l.split_once("{ en: \"").unwrap().1.split_once("\", de: ").unwrap().0).collect();
        assert!(core.len() > 80, "{}", core.len());
        let missing: Vec<&str> = core
            .into_iter()
            .filter(|en| {
                // The count is filled in there (`{mins} minute{}`).
                let en = en.strip_suffix("1 minute.").unwrap_or(en);
                !en.split(['{', '}']).step_by(2).filter(|part| part.len() > 9 || !en.contains('{')).all(|part| rs.contains(part))
            })
            .collect();
        assert!(missing.is_empty(), "{missing:#?}");
    }
}
