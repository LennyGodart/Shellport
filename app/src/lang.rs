//! The interface language, in the shape older code calls it. The texts and
//! the language logic live in `crate::i18n` (`de.tsv` holds the German).

/// The languages to choose from: (code, name as shown).
pub const LANGUAGES: &[(&str, &str)] = &[("system", "System"), ("en", "English"), ("de", "Deutsch")];

/// Sets the language ("system", "en" or "de").
pub fn set(code: &str) {
    crate::i18n::set(crate::i18n::resolve(code));
}

/// The text in the chosen language (a text without translation stays English).
pub fn tr(s: &str) -> &str {
    crate::i18n::tr_dyn(s)
}
