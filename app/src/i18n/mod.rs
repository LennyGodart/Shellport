//! The window's language: English, or German. The text in the code is the
//! English one; `tr` looks up its German version in `de.tsv` (one line per
//! text: English, a tab, German; `\n` for a line break). A text with no line
//! there stays English. `trf!` does the same for a text with `{name}`
//! places filled in.
//!
//! The language follows the system unless one is chosen in the settings.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    De,
}

#[cfg(not(test))]
static LANG: AtomicU8 = AtomicU8::new(0);

// tests run side by side: the language is each test's own
#[cfg(test)]
thread_local! {
    static LANG: AtomicU8 = const { AtomicU8::new(0) };
}

#[cfg(not(test))]
fn with_lang<R>(f: impl FnOnce(&AtomicU8) -> R) -> R {
    f(&LANG)
}

#[cfg(test)]
fn with_lang<R>(f: impl FnOnce(&AtomicU8) -> R) -> R {
    LANG.with(|l| f(l))
}

pub fn set(lang: Lang) {
    with_lang(|l| l.store(lang as u8, Ordering::Relaxed));
}

pub fn current() -> Lang {
    if with_lang(|l| l.load(Ordering::Relaxed)) == Lang::De as u8 {
        Lang::De
    } else {
        Lang::En
    }
}

/// The language a setting stands for: "en", "de", or "system" (anything
/// else) for the system's own.
pub fn resolve(setting: &str) -> Lang {
    match setting {
        "en" => Lang::En,
        "de" => Lang::De,
        _ => system(),
    }
}

/// German when the system speaks German (Windows' display language, or
/// LANG / LC_ALL elsewhere), else English.
pub fn system() -> Lang {
    from_locale(&sys_locale::get_locale().unwrap_or_default())
}

fn from_locale(locale: &str) -> Lang {
    if locale.to_ascii_lowercase().starts_with("de") {
        Lang::De
    } else {
        Lang::En
    }
}

/// Rust's escapes in a table line: `\n`, `\t`, `\"`, `\\`.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn parse(table: &'static str) -> HashMap<&'static str, &'static str> {
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    table
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t'))
        .map(|(en, de)| (leak(unescape(en)), leak(unescape(de))))
        .collect()
}

fn german() -> &'static HashMap<&'static str, &'static str> {
    static DE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    DE.get_or_init(|| parse(include_str!("de.tsv")))
}

/// The text in the window's language.
pub fn tr(en: &'static str) -> &'static str {
    match current() {
        Lang::En => en,
        Lang::De => german().get(en).copied().unwrap_or(en),
    }
}

/// `tr` for a text that is not a literal (a name chosen at run time); a text
/// with no German line stays as it is.
pub fn tr_dyn(en: &str) -> &str {
    match current() {
        Lang::En => en,
        Lang::De => german().get(en).copied().unwrap_or(en),
    }
}

/// `tr` for a text with `{name}` places: `trf!("Delete {what}?", what = x)`.
#[macro_export]
macro_rules! trf {
    ($s:literal $(, $k:ident = $v:expr)* $(,)?) => {{
        #[allow(unused_mut)]
        let mut out = $crate::i18n::tr($s).to_string();
        $( out = out.replace(concat!("{", stringify!($k), "}"), &format!("{}", $v)); )*
        out
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages() {
        assert_eq!(from_locale("de-DE"), Lang::De);
        assert_eq!(from_locale("de_AT.UTF-8"), Lang::De);
        assert_eq!(from_locale("en-US"), Lang::En);
        assert_eq!(from_locale(""), Lang::En);
        assert_eq!(resolve("en"), Lang::En);
        assert_eq!(resolve("de"), Lang::De);
        assert_eq!(unescape(r#"a\nb \"c\" d\\e"#), "a\nb \"c\" d\\e");
    }

    /// Every text the code asks for has its German line, and every German
    /// line keeps the `{places}` of its English text.
    #[test]
    fn every_text_is_translated() {
        let table = german();
        let mut missing = Vec::new();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![src];
        let call = regex::Regex::new(r#"(?:\btr\(|trf!\()"((?:[^"\\]|\\.)*)""#).unwrap();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("i18n/mod.rs") {
                    // a checkout may have CRLF line ends; the compiler reads
                    // a line break inside a text as LF either way
                    let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
                    for c in call.captures_iter(&text) {
                        let en = unescape(&c[1]);
                        if !table.contains_key(en.as_str()) {
                            missing.push(format!("{}: {en}", path.display()));
                        }
                    }
                }
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "{} texts without German:\n{}", missing.len(), missing.join("\n"));
        let place = regex::Regex::new(r"\{[a-z_0-9]+\}").unwrap();
        for (en, de) in table {
            let mut a: Vec<&str> = place.find_iter(en).map(|m| m.as_str()).collect();
            let mut b: Vec<&str> = place.find_iter(de).map(|m| m.as_str()).collect();
            a.sort();
            b.sort();
            assert_eq!(a, b, "places differ: {en} / {de}");
        }
    }

    #[test]
    fn german_when_chosen() {
        set(Lang::De);
        assert_eq!(tr("Settings"), "Einstellungen");
        assert_eq!(crate::trf!("Delete {what}?", what = "web-1"), "web-1 löschen?");
        set(Lang::En);
        assert_eq!(tr("Settings"), "Settings");
    }
}
