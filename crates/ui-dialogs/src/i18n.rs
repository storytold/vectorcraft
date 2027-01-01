//! The interface language, as the dialogs of this crate read it. `vectorcraft-ui-egui` holds the catalogs and
//! [`install`]s them; the text stays English until then.

use std::borrow::Cow;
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

    /// [`Catalog::message`] in the current language, remembering the last answer.
    fn msg(&self, s: &str) -> String;

    /// What a dialog shows in the current language for `why`, the English reason of a refusal.
    fn reason(&self, why: &str) -> String;

    /// A message with the count `n`: `one` and `other` are the English forms, with `{n}` where the count goes.
    fn trn(&self, lang: Lang, n: u64, one: &str, other: &str) -> String;

    /// The name of effect `id` in `lang`, `None` for an id that names no effect.
    fn effect_name(&self, lang: Lang, id: &str) -> Option<String>;

    /// A built-in name that may end in a number ("Warm Gray 3") in `lang`; any other name comes back as it is.
    fn numbered_label<'a>(&self, lang: Lang, s: &'a str) -> Cow<'a, str>;

    /// Runs `f` with `lang` as the current language on this thread.
    fn in_language(&self, lang: Lang, f: &mut dyn FnMut());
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
    tr(current(), s)
}

/// Translate an English UI string into `lang`.
pub(crate) fn tr(lang: Lang, s: &str) -> &str {
    CATALOG.get().map_or(s, |c| c.tr(lang, s))
}

/// Like [`tr`], for an English string that needs a disambiguating `context`.
pub(crate) fn tr_ctx<'a>(lang: Lang, context: &str, s: &'a str) -> &'a str {
    CATALOG.get().map_or(s, |c| c.tr_ctx(lang, context, s))
}

/// A status or error message of the app in `lang`.
pub(crate) fn message(lang: Lang, s: &str) -> String {
    CATALOG.get().map_or_else(|| s.to_owned(), |c| c.message(lang, s))
}

/// [`message`] in the current language, remembering the last answer.
pub(crate) fn msg(s: &str) -> String {
    CATALOG.get().map_or_else(|| s.to_owned(), |c| c.msg(s))
}

/// What a dialog shows in the current language for `why`, the English reason of a refusal: the translation of a text of
/// the interface, else of a message.
pub(crate) fn reason(why: &str) -> String {
    CATALOG.get().map_or_else(|| why.to_owned(), |c| c.reason(why))
}

/// A message with the count `n` in the current language: `one` and `other` are the English forms, with `{n}` where the count
/// goes.
pub(crate) fn tn(n: u64, one: &str, other: &str) -> String {
    CATALOG.get().map_or_else(|| fmt(if n == 1 { one } else { other }, &[("n", &n.to_string())]), |c| c.trn(c.current(), n, one, other))
}

/// The name of effect `id` in `lang`, as the Effect menu shows it without its ellipsis. `None` for an id that names no effect.
pub(crate) fn effect_name(lang: Lang, id: &str) -> Option<String> {
    CATALOG.get().and_then(|c| c.effect_name(lang, id))
}

/// An entry of a list that mixes interface labels with names: a built-in entry in `lang`, a name exactly as it is.
pub(crate) fn label_or_name(lang: Lang, s: &str, built_in: bool) -> &str {
    if built_in { tr(lang, s) } else { s }
}

/// A built-in name that may end in a number ("Warm Gray 3") in `lang`; any other name comes back as it is.
pub(crate) fn numbered_label(lang: Lang, s: &str) -> Cow<'_, str> {
    CATALOG.get().map_or(Cow::Borrowed(s), |c| c.numbered_label(lang, s))
}

/// Runs `f` with `lang` as the current language on this thread, for text whose code translates into the current language, such
/// as the rows of a dialog.
pub(crate) fn in_language<T>(lang: Lang, mut f: impl FnMut() -> T) -> T {
    let mut answer = None;
    if let Some(catalog) = CATALOG.get() {
        catalog.in_language(lang, &mut || answer = Some(f()));
    }
    answer.unwrap_or_else(f)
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
