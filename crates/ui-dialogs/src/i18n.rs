//! The interface language, as the dialogs of this crate read it. `vectorcraft-ui-egui` holds the catalogs and
//! [`install`]s them; the text stays English until then.

use std::sync::OnceLock;

pub use craft::i18n::Lang;
/// Fills the `{name}` places of a template that is already in the interface language.
pub use craft::i18n::fmt_plain as fmt;

/// The interface's language catalogs.
pub trait Catalog: Sync {
    /// The language the UI is drawn in.
    fn current(&self) -> Lang;

    /// The code of `lang`, lowercase BCP 47.
    fn code(&self, lang: Lang) -> &'static str;

    /// An English UI string in `lang`; unknown strings come back unchanged.
    fn tr<'a>(&self, lang: Lang, s: &'a str) -> &'a str;

    /// Like [`Catalog::tr`], for an English string that needs a disambiguating `context`.
    fn tr_ctx<'a>(&self, lang: Lang, context: &str, s: &'a str) -> &'a str;

    /// A status or error message of the app in `lang`.
    fn message(&self, lang: Lang, s: &str) -> String;
}

static CATALOG: OnceLock<&'static dyn Catalog> = OnceLock::new();

/// Gives the dialogs their catalogs. A call after the first is ignored.
pub fn install(catalog: &'static dyn Catalog) {
    let _ = CATALOG.set(catalog);
}

/// The language the UI is drawn in.
pub fn current() -> Lang {
    CATALOG.get().map_or(Lang::EN, |c| c.current())
}

/// Translate an English UI string into the current language.
pub fn t(s: &str) -> &str {
    CATALOG.get().map_or(s, |c| c.tr(c.current(), s))
}

/// Like [`t`] in `lang`, for an English string that needs a disambiguating `context`.
pub(crate) fn tr_ctx<'a>(lang: Lang, context: &str, s: &'a str) -> &'a str {
    CATALOG.get().map_or(s, |c| c.tr_ctx(lang, context, s))
}

/// A status or error message of the app in `lang`.
pub(crate) fn message(lang: Lang, s: &str) -> String {
    CATALOG.get().map_or_else(|| s.to_owned(), |c| c.message(lang, s))
}

/// `label`, already in the current language, followed by a field label's colon as the current
/// language writes it.
pub(crate) fn colon(label: &str) -> String {
    format!("{label}{}", t(":"))
}

/// What the dialogs ask of a [`Lang`] besides what `craft-i18n` gives it.
pub(crate) trait LangExt {
    /// The language's code, lowercase BCP 47.
    fn code(self) -> &'static str;
}

impl LangExt for Lang {
    fn code(self) -> &'static str {
        CATALOG.get().map_or("en", |c| c.code(self))
    }
}
