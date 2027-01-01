//! UI localisation. Strings in code stay English and are the default lookup keys; a per-language
//! catalog (`*.tsv`, see `zh-hant.tsv` for the format) maps them to display text at render time.
//! Command ids, menu paths used for logic, the control channel, the CLI and MCP never see
//! translated text, so agents and scripts are unaffected. A string without a translation is shown
//! in English. The catalogs are read by `craft-i18n`; this module is the app's face on it.
//!
//! # Adding a language
//! 1. Add `xx.tsv` next to `zh-hant.tsv` (copy its header; translate from the *meaning* of the
//!    English text, clean-room, see `zh-hant.tsv`), with an `@id` row `language.name` holding the
//!    language's name in itself.
//!
//! That is all: `build.rs` embeds every `*.tsv` in that folder, Brotli-compressed, and the
//! Preferences dropdown, the system-locale match, the catalog tests (parse, placeholders, plural
//! forms) and the untranslated report pick it up from the embedded list.
//!
//! # Looking strings up
//! - [`t`] / the `tl!` macro: a plain string in the language the UI is drawn in. [`tr`] takes the
//!   language explicitly; [`tr_ctx`] when one English word needs different translations.
//! - [`tr_id`]: a command-id keyed string with the English label as fallback (menu items), so a
//!   translation survives rewording of the English text and can differ per command.
//! - [`trn`]: plural-aware (`{n}` is filled in). [`fmt`]: fill `{name}` placeholders after [`tr`];
//!   translators may reorder placeholders freely.
//! - [`message`] / [`msg`]: a status or error message, translated only where it is shown. The
//!   message itself stays English (the control channel, MCP and tests read it); `@msg` catalog
//!   rows hold whole messages or templates such as `Couldn't open {name}: {e}`, and the values in
//!   the placeholders are translated in turn (the reason after `: {e}` is often a message too).
//!   A `@msgplural` row is a template with a count: its source holds the English `one|other`
//!   forms, its translation the language's plural forms, and the `{n}` value picks the form;
//!   [`msg_n`] writes such a message in English. How rows match a message is `craft-i18n`'s.

// PLAN: crates/ui-egui/Cargo.toml needs `craft-i18n = { workspace = true }`; the manifest is not in
// this set's Files table.
use std::borrow::Cow;
use std::cell::Cell;
use std::io::Read as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use craft::i18n::{CatalogSource, Han, I18n, fmt_plain};
use vectorcraft_engine::cmd::library::TEXT_ITEM_LOSSES;
use vectorcraft_engine::{CHANGED_ON_DISK, READ_ONLY_LOCATION};
use vectorcraft_eps::{UNKNOWN_OPERATORS, UNKNOWN_PART, UNREAD_KINDS};

pub use craft::i18n::Lang;

// The catalogs of every language but English (the source language), by code: `CATALOGS`, each
// `(code, Brotli-compressed text, text length in bytes, the language's name in itself or "")`,
// which `build.rs` writes from `i18n/*.tsv`.
// English is reserved by `craft-i18n` and has no catalog.
include!(concat!(env!("OUT_DIR"), "/i18n_catalogs.rs"));

/// One entry of [`CATALOGS`].
type CatalogEntry = (&'static str, &'static [u8], usize, &'static str);

/// The largest catalog [`unpack`] returns, in bytes (`build.rs` embeds none larger).
const MAX_CATALOG_BYTES: usize = 8 << 20;

/// A catalog's text from its compressed bytes, which must unpack to exactly `len` bytes of UTF-8.
fn unpack(packed: &[u8], len: usize) -> Result<String, String> {
    if len > MAX_CATALOG_BYTES {
        return Err(format!("{len} bytes is over the {MAX_CATALOG_BYTES}-byte limit"));
    }
    let mut text = Vec::new();
    text.try_reserve_exact(len).map_err(|e| e.to_string())?;
    brotli_decompressor::Decompressor::new(packed, 4096).take(len as u64 + 1).read_to_end(&mut text).map_err(|e| e.to_string())?;
    if text.len() != len {
        return Err(format!("unpacked {} bytes instead of {len}", text.len()));
    }
    String::from_utf8(text).map_err(|e| e.to_string())
}

/// The embedded catalogs as `I18n::from_sources` takes them: (code, the language's name in itself,
/// a source that unpacks the catalog). Each catalog is unpacked when its language is first looked
/// up in, so an interface shown in English unpacks none. A catalog that can't be unpacked leaves its
/// language in English, and `I18n::check_all` reports it. The text has the message rows of
/// [`STATUS_ROWS`] ([`with_status_rows`]).
/// `unpack` is [`unpack`] outside tests.
fn sources(
    list: &'static [CatalogEntry],
    unpack: fn(&[u8], usize) -> Result<String, String>,
) -> impl Iterator<Item = (String, Option<String>, CatalogSource)> {
    list.iter().map(move |&(code, packed, len, name)| {
        let source: CatalogSource = Box::new(move || unpack(packed, len).map(with_status_rows));
        (code.to_string(), Some(name.to_string()), source)
    })
}

/// Status messages that catalogs have as a plain row. [`msg`] finds the plain row of a message without values, but a
/// template with `{name}` placeholders, and a message inside another one, need a `@msg` row, so
/// [`with_status_rows`] adds one with the plain row's translation. A text can leave this list when
/// each catalog with its plain row also has its `@msg` row.
const STATUS_ROWS: &[&str] = &[
    "A file dialog is open: choose there first",
    "A linked color swatch can only be applied in its own document.",
    "An artboard selected when the dialog opened was removed.",
    "Asset exports would write the same file: {path}. Rename an asset or use subfolders.",
    "Characters added: {count}",
    "Characters added: {count}. Check their outlines before you export: {characters}",
    "Characters added: {count}. They could not be checked: {reason}",
    "Choose the command again after Undo, Redo or a canceled edit.",
    "Closing Cut asked the send to stop when {sent} of {total} bytes had been confirmed.",
    "Copied finding",
    "Couldn't get the list of Language packs: {error}",
    "Couldn't install the {language} Language pack: {error}",
    "Couldn't remove the {language} Language pack: {error}",
    "Define Grid can only change the document where it was opened.",
    "Document Setup can only change the document where it was opened.",
    "Export outputs would write the same file: {path}. Choose a different destination.",
    "Finish the active edit before confirming.",
    "Finish the active edit first.",
    "Inserted {base} (U+{code}) instead of a presentation form: the font joins it to its neighbors by position.",
    "Invalid panel layout; restored the default dock",
    "Making the Concept to Vector styles",
    "Material added to the drawing and User Library.",
    "Material added to the drawing. Use Add to Library to keep it for other drawings.",
    "No unused symbols",
    "No window to show the dialog in.",
    "Open Export As from the drawing you want to export",
    "Open a document before drawing a shape",
    "Open a drawing to convert its images",
    "Package can only save and collect the document where it was opened.",
    "Plug-ins loaded on retry: {loaded} of {count}",
    "Rearrange Artboards can only change the document where it was opened.",
    "Recolored without linking to swatches that are gone: {names}",
    "Relink can only change links in the document where it was opened.",
    "Reopen Apply SVG Filter after reverting the drawing",
    "Reopen Document Setup after reverting the drawing.",
    "Reopen Rearrange Artboards after reverting the drawing",
    "Return to the original drawing to apply the effect",
    "Return to the original drawing to continue",
    "Return to the original drawing to edit its SVG filters",
    "Return to the original drawing to edit its brush",
    "Return to the original drawing to export it",
    "Saved names can only be edited in the document this dialog was opened for.",
    "Sending stopped with {sent} of {total} bytes confirmed.",
    "Sent {bytes} bytes.",
    "Some affected artwork could not be selected. Unlock it or its artboard, or leave isolation mode, then try again.",
    "The 3D effect changed while the Color Picker was open. Open it again to continue.",
    "The Recolor Artwork rows changed while the Color Picker was open",
    "The active document changed while the screen color sampler was open",
    "The document was closed while its file dialog was open",
    "The document was reverted. Reopen the dialog to edit saved names.",
    "The document was reverted. Reopen this dialog to continue.",
    "The drawing changed while downloading the material. Please add it again to the current drawing.",
    "The drawing dragged from was reverted.",
    "The drawing was closed while its export options were open",
    "The drawing was reverted while its export options were open",
    "The drawing was reverted while its file dialog was open",
    "The effect layer changed while the Color Picker was open",
    "The effects of the artwork changed while this dialog was open. Reopen this dialog to continue.",
    "The gradient changed while the Color Picker was open. Reopen this dialog to continue.",
    "The lights changed while the Color Picker was open. Open it again to continue.",
    "The material changed while the Color Picker was open. Open it again to continue.",
    "The selection changed. Run Export Selection again.",
    "The swatch could not be kept because another swatch has its name and color.",
    "The {language} Language pack is installed.",
    "The {language} Language pack is removed.",
    "There is no Language pack for {language} yet.",
    "There is no window to show New Document in.",
    "There is no window to show Proof Setup in.",
    "There is no window to show the dialog in",
    "This artboard was removed.",
    "This dialog was opened in a different document.",
    "This light can't take a color.",
    "Updating the centerline preview…",
    "no data set to edit",
    "no data set to rename",
    "no such asset {id}",
    "no variable to rename",
    "{glyph} is a glyph of {font}, not of the font the selected text is set in ({text_font}).",
    "{key} is already assigned to action {name}",
    "{key} is already assigned to {name}",
    "“{name}” is already in use. Choose another name or change the save options.",
    "“{name}” is too long. Choose another name or change the save options.",
];

/// `text`, a catalog, with a `@msg` row for each text of [`STATUS_ROWS`] that has only a plain row.
fn with_status_rows(mut text: String) -> String {
    let (mut plain, mut own) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let mut columns = line.split('\t');
        let (Some(context @ ("" | "@msg")), Some(source)) = (columns.next(), columns.next()) else { continue };
        if !STATUS_ROWS.contains(&source) {
            continue;
        }
        if context.is_empty() {
            plain.push((source, line));
        } else {
            own.push(source);
        }
    }
    let mut added = String::new();
    for (_, line) in plain.into_iter().filter(|(source, _)| !own.contains(source)) {
        added.push_str("\n@msg");
        added.push_str(line);
    }
    text.push_str(&added);
    text
}

/// The codes of [`CATALOGS`] the interface offers. Browsers cannot use the native installed-font
/// fallback, so on the web a language is offered only when every script its text is written in
/// has a face ([`has_face_for`], with `faces` the script tags of each interface face), including
/// when restoring a preference. Otherwise its text would be missing-glyph boxes.
fn offered_codes(web: bool, faces: &[&[&str]]) -> Vec<&'static str> {
    CATALOGS.iter().map(|(code, ..)| *code).filter(|code| !web || has_face_for(code, faces)).collect()
}

/// Scripts the interface's own faces draw in every build: Latin, Cyrillic and Greek (the craft
/// font stack's default app scripts).
const APP_SCRIPTS: &[&str] = &["Latn", "Cyrl", "Grek"];

/// Whether the interface can draw every script craft-i18n lists for language `code`: each is one
/// of [`APP_SCRIPTS`] or a script that one of `faces` (each face's script tags) draws for it
/// ([`face_draws`]).
fn has_face_for(code: &str, faces: &[&[&str]]) -> bool {
    craft::i18n::scripts(code)
        .iter()
        .map(|s| s.code())
        .all(|script| APP_SCRIPTS.contains(&script) || faces.iter().any(|tags| face_draws(code, tags, script)))
}

/// Whether a face tagged `tags` draws the `script` of language `code` ([`tags_cover`]). The Han
/// characters of Chinese need a Chinese face ([`chinese_tags`]): a Japanese or Korean face lacks
/// many of them.
fn face_draws(code: &str, tags: &[&str], script: &str) -> bool {
    match chinese_tags(code) {
        Some(wanted) if script == "Hani" => tags.iter().any(|tag| wanted.contains(&base_tag(tag))),
        _ => tags_cover(tags, script),
    }
}

/// The script tags of the faces that draw the Chinese of language `code`, `None` for any other
/// language. A `Hans` face counts for Traditional Chinese too: Noto Sans CJK SC, the one the web
/// serves, has the Traditional characters, in their mainland forms.
fn chinese_tags(code: &str) -> Option<&'static [&'static str]> {
    match craft::i18n::han(code)? {
        Han::Simplified => Some(&["Hans"]),
        Han::Traditional | Han::HongKong => Some(&["Hant", "Hans"]),
        _ => None,
    }
}

/// A script tag without its `-` subtag (`Hant-HK` → `Hant`).
fn base_tag(tag: &str) -> &str {
    tag.split('-').next().unwrap_or(tag)
}

/// Whether a face tagged `tags` draws `script`. A tag matches its script, with or without a `-`
/// subtag (`Hant-HK`), and the CJK union tags also cover their parts (`Jpan`: Han and kana;
/// `Kore`: Hangul and Han; `Hans` and `Hant`: Han).
fn tags_cover(tags: &[&str], script: &str) -> bool {
    tags.iter().any(|tag| {
        let base = base_tag(tag);
        base == script
            || match base {
                "Jpan" => matches!(script, "Hani" | "Hira" | "Kana"),
                "Kore" => matches!(script, "Hang" | "Hani"),
                "Hans" | "Hant" => script == "Hani",
                _ => false,
            }
    })
}

/// The script tags of the interface's faces: the embedded craft-fonts faces, and on the web the
/// faces the interface font stack serves (`SERVED_FONTS`; the `startup`, `demand`, and
/// `background+interface` lines of `crates/text/web-fonts.txt`) when its text needs their scripts,
/// except those whose file failed to load ([`note_served_face`]).
fn interface_face_scripts() -> Vec<&'static [&'static str]> {
    configured_face_scripts(true, &vectorcraft_text::CRAFT_FONTS, served_faces())
}

/// Catalog membership uses the declared faces, so a failure before the first lookup cannot
/// permanently remove a language from the catalog. Availability is checked separately each frame.
fn configured_face_scripts(
    filter_failed: bool,
    embedded: &[craft::ui::fonts::EmbeddedFace],
    served: &[craft::ui::fonts::ServedFace],
) -> Vec<&'static [&'static str]> {
    let served = served.iter().map(|f| (f.url, f.scripts));
    let served = if filter_failed { loaded_served(served) } else { served.map(|(_, scripts)| scripts).collect() };
    embedded.iter().map(|f| f.scripts).chain(served).collect()
}

pub(crate) fn served_faces() -> &'static [craft::ui::fonts::ServedFace] {
    #[cfg(target_arch = "wasm32")]
    {
        vectorcraft_text::SERVED_FONTS
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        &[]
    }
}

/// The URLs of the served interface faces whose file was fetched in this page, each with whether
/// its last fetch loaded it.
static FETCHED_FACES: Mutex<Vec<(&'static str, bool)>> = Mutex::new(Vec::new());

/// Counts the interface contexts that fetch served faces: a graphics restart starts another.
static FACE_CONTEXT: AtomicUsize = AtomicUsize::new(0);

/// The interface context that fetches served faces now. A fetch that ends in a later one must not
/// be recorded with [`note_served_face`]: its file went to the old context.
pub fn face_context() -> usize {
    FACE_CONTEXT.load(Ordering::Relaxed)
}

/// Record whether the file of the served interface face at `url` loaded. The web shell's font
/// fetcher calls it for every fetch that ends in the [`face_context`] it began in. While a face's
/// file has failed, its scripts do not count toward the languages offered
/// ([`LangExt::for_picker`], [`LangExt::from_pref`]); a later fetch that loads counts them again.
pub fn note_served_face(url: &'static str, loaded: bool) {
    let mut fetched = FETCHED_FACES.lock().unwrap_or_else(PoisonError::into_inner);
    match fetched.iter_mut().find(|(known, _)| *known == url) {
        Some((_, last)) => *last = loaded,
        None => fetched.push((url, loaded)),
    }
}

/// Start another [`face_context`] and forget which faces have loaded, as it begins without their
/// files. The failed ones stay known.
pub(crate) fn new_face_context() {
    FACE_CONTEXT.fetch_add(1, Ordering::Relaxed);
    FETCHED_FACES.lock().unwrap_or_else(PoisonError::into_inner).retain(|(_, loaded)| !loaded);
}

/// The URLs of the served faces whose last fetch loaded them (`loaded`), or failed.
fn fetched_faces(loaded: bool) -> Vec<&'static str> {
    let fetched = FETCHED_FACES.lock().unwrap_or_else(PoisonError::into_inner);
    fetched.iter().filter(|(_, last)| *last == loaded).map(|(url, _)| *url).collect()
}

/// The script tags of the `served` faces (each its URL and script tags) whose file has not failed
/// to load ([`note_served_face`]).
fn loaded_served<'a>(served: impl IntoIterator<Item = (&'a str, &'a [&'a str])>) -> Vec<&'a [&'a str]> {
    let failed = fetched_faces(false);
    served.into_iter().filter(|(url, _)| !failed.contains(url)).map(|(_, scripts)| scripts).collect()
}

/// Whether one of the `served` faces that have loaded maps the name of `lang`, whatever its script
/// tags. The Chinese face also has Hangul: once it is in the interface fonts, it draws Korean while
/// the Korean face fails to load, and the font stack no longer asks for that face.
fn loaded_face_draws(lang: Lang, served: &[craft::ui::fonts::ServedFace]) -> bool {
    let loaded = fetched_faces(true);
    served.iter().any(|face| loaded.contains(&face.url) && lang.name().chars().all(|c| face.covers(c)))
}

/// Text of `lang` that only a face for its script draws: its name, or for Korean and Chinese a
/// character outside their names, which the web draws without those faces
/// ([`vectorcraft_text::LANGUAGE_NAME_FACES`]).
pub(crate) fn retry_text(lang: Lang) -> &'static str {
    match lang.code() {
        "ko" => "가",
        code if chinese_tags(code).is_some() => "们",
        _ => lang.name(),
    }
}

/// Text whose glyphs to request without painting, keeping the loader active even when
/// English is displayed and Preferences is closed: the [`retry_text`] of the languages that a
/// failed face draws and no other `served` face does. The loader still owns retry timing and
/// deduplication.
pub(crate) fn retry_language_texts(served: &[craft::ui::fonts::ServedFace]) -> Vec<&'static str> {
    let failed = fetched_faces(false);
    if failed.is_empty() {
        return Vec::new();
    }
    let rest = loaded_served(served.iter().map(|f| (f.url, f.scripts)));
    Lang::all()
        .filter(|lang| {
            let code = lang.code();
            let failed_face_draws = |script: &str| served.iter().any(|face| failed.contains(&face.url) && face_draws(code, face.scripts, script));
            craft::i18n::scripts(code).iter().any(|script| failed_face_draws(script.code())) && !has_face_for(code, &rest)
        })
        .map(retry_text)
        .collect()
}

/// Whether the interface can draw `lang` now: always on the desktop; on the web, when its faces
/// (`faces`, as [`interface_face_scripts`] gives them) draw every script of the language.
fn drawable(lang: Lang, web: bool, faces: &[&[&str]]) -> bool {
    !web || has_face_for(lang.code(), faces)
}

/// [`LangExt::for_picker`] with the languages `drawable` accepts. English is always listed.
fn picker_languages(drawable: impl Fn(Lang) -> bool) -> Vec<Lang> {
    let mut rest: Vec<Lang> = offered().iter().copied().filter(|l| *l != Lang::EN && drawable(*l)).collect();
    rest.sort_by_cached_key(|l| name_sort_key(l.name()));
    std::iter::once(Lang::EN).chain(rest).collect()
}

/// [`LangExt::from_pref`] with the languages `drawable` accepts: a language it rejects, the system
/// language included, resolves to English.
fn pref_language(pref: &str, drawable: impl Fn(Lang) -> bool) -> Lang {
    let lang = <Lang as LangExt>::from_code(pref).unwrap_or_else(system_lang);
    if drawable(lang) { lang } else { Lang::EN }
}

/// [`drawable`] for this build, with the interface's faces as they are now.
fn drawable_now() -> impl Fn(Lang) -> bool {
    let web = cfg!(target_arch = "wasm32");
    let faces = if web { interface_face_scripts() } else { Vec::new() };
    move |lang| drawable(lang, web, &faces) || loaded_face_draws(lang, served_faces())
}

/// The one catalog set of the process, built on first use. A catalog is unpacked on the first
/// lookup in its language.
fn shared_cell() -> &'static Arc<I18n> {
    static SHARED: OnceLock<Arc<I18n>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(build_catalogs(cfg!(target_arch = "wasm32"), &vectorcraft_text::CRAFT_FONTS, served_faces())))
}

fn build_catalogs(web: bool, embedded: &[craft::ui::fonts::EmbeddedFace], served: &[craft::ui::fonts::ServedFace]) -> I18n {
    let offered = offered_codes(web, &configured_face_scripts(false, embedded, served));
    let (i18n, problems) = I18n::from_sources(sources(CATALOGS, unpack), &offered);
    for problem in problems {
        log::warn!("vectorcraft: interface language catalog: {problem}");
    }
    i18n
}

/// The app's catalogs, the same for the whole process.
pub fn shared() -> Arc<I18n> {
    Arc::clone(shared_cell())
}

/// [`shared`] without the clone, for the lookups that hand out text borrowed from it.
fn i18n() -> &'static I18n {
    shared_cell()
}

/// The languages offered, English first, then by code.
fn offered() -> &'static [Lang] {
    static OFFERED: OnceLock<Vec<Lang>> = OnceLock::new();
    OFFERED.get_or_init(|| i18n().languages())
}

/// What the app asks of a [`Lang`] besides what `craft-i18n` gives it.
pub trait LangExt: Sized {
    /// The language's code, lowercase BCP 47 (`ja`, `zh-hant`, `pt-br`). Also the
    /// `interfaceLanguage` value.
    fn code(self) -> &'static str;
    /// The language's name in itself, shown in the Preferences dropdown.
    fn name(self) -> &'static str;
    /// Does this language's catalog claim to cover every menu string and `tl!` literal? Every
    /// catalog but English does.
    fn complete_menus(self) -> bool;
    /// A language by its exact code, if this build offers it.
    fn from_code(code: &str) -> Option<Lang>;
    /// Resolve the `interfaceLanguage` preference: a language code, or `auto` (and anything
    /// unknown, e.g. a code from a newer version) to follow the system locale. On the web, a
    /// language whose served face failed to load resolves to English.
    fn from_pref(pref: &str) -> Lang;
    /// Every language available in this build.
    fn all() -> impl Iterator<Item = Lang>;
    /// Every available language in the order a picker lists them: English first (the source
    /// language and the fallback), then the rest by their own name with accents folded, so
    /// Čeština sits under C rather than after Z. Names in other scripts follow the Latin ones in
    /// code point order: Greek, Cyrillic, Arabic, then the CJK languages. On the web, a language
    /// whose served face failed to load is left out.
    fn for_picker() -> Vec<Lang>;
}

impl LangExt for Lang {
    fn code(self) -> &'static str {
        i18n().code(self)
    }

    fn name(self) -> &'static str {
        i18n().name(self)
    }

    fn complete_menus(self) -> bool {
        self != Lang::EN
    }

    fn from_code(code: &str) -> Option<Lang> {
        // The pseudo locale is a framework debugging aid; a saved `pseudo` must not select it.
        i18n().from_code(code).filter(|l| *l != Lang::PSEUDO)
    }

    fn from_pref(pref: &str) -> Lang {
        pref_language(pref, drawable_now())
    }

    fn all() -> impl Iterator<Item = Lang> {
        offered().iter().copied()
    }

    fn for_picker() -> Vec<Lang> {
        picker_languages(drawable_now())
    }
}

/// True when `tag` names the generic `C` / `POSIX` locale (or a variant like `C.UTF-8`), which
/// means "no particular language" rather than English: the system language list decides.
fn is_c_locale(tag: &str) -> bool {
    let base = tag.split(['.', '@']).next().unwrap_or("").to_ascii_lowercase();
    matches!(base.as_str(), "c" | "posix")
}

/// Work out the system language on a background thread, so the first frame doesn't wait for the
/// locale probe (which runs `reg.exe` on Windows and `defaults` on macOS). Call it at startup; a
/// frame that needs the language before the probe finishes waits for it. A no-op on wasm.
pub fn detect_system_lang_in_background() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // A failed spawn leaves the probe to the first frame that needs it.
        let _ = std::thread::Builder::new().name("locale-probe".into()).spawn(|| {
            system_lang();
        });
    }
}

/// The system language, worked out once.
static SYSTEM: OnceLock<Lang> = OnceLock::new();

/// The system language (cached). English when it can't be determined.
pub fn system_lang() -> Lang {
    // Tests drive the UI by its English labels whatever the developer's locale is.
    if crate::under_test() {
        return Lang::EN;
    }
    *SYSTEM.get_or_init(|| {
        // `VECTORCRAFT_LOCALE` (a `:` list) overrides everything, also handy for screenshots.
        let forced = std::env::var("VECTORCRAFT_LOCALE")
            .ok()
            .and_then(|list| list.split(':').filter(|tag| !is_c_locale(tag)).find_map(|tag| i18n().match_tag(tag)));
        forced.unwrap_or_else(|| i18n().system_lang())
    })
}

/// Tell the UI the system's preferred languages, most preferred first, where it can't find them
/// itself: the web shell passes the browser's (`navigator.languages`). The first supported one is
/// the system language (English if none is); call it before the first frame. Has no effect once
/// the system language is known.
pub fn set_system_locales<S: AsRef<str>>(tags: &[S]) {
    let lang = i18n().match_tags(tags.iter().map(AsRef::as_ref));
    // Already set means already detected (or reported): the first answer stands.
    let _ = SYSTEM.set(lang);
}

/// Position in [`offered`] of the language the UI is drawn in this frame. The app keeps one
/// index for the whole process. Tests keep one per thread, so a language one test sets does not
/// change the language of the tests running beside it on other threads.
fn current_index() -> &'static AtomicUsize {
    #[cfg(any(test, feature = "testing"))]
    if crate::under_test() {
        thread_local!(static OF_THREAD: &'static AtomicUsize = Box::leak(Box::default()));
        return OF_THREAD.with(|c| *c);
    }
    static CURRENT: AtomicUsize = AtomicUsize::new(0);
    &CURRENT
}

/// Set the UI language for drawing (the shell calls this once per frame from the preference), so
/// widgets can translate without every call site carrying a language around.
pub fn set_current(lang: Lang) {
    crate::dialogs::install_catalogs();
    let i = offered().iter().position(|l| *l == lang).unwrap_or(0);
    current_index().store(i, Ordering::Relaxed);
}

/// The language the UI is drawn in, or [`in_language`]'s inside it.
pub fn current() -> Lang {
    IN_LANGUAGE.get().unwrap_or_else(|| offered().get(current_index().load(Ordering::Relaxed)).copied().unwrap_or(Lang::EN))
}

thread_local! {
    /// The language of the [`in_language`] call running on this thread.
    static IN_LANGUAGE: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// Runs `f` with `lang` as the current language on this thread, for text whose code translates into the current
/// language, such as the rows of a dialog. Other threads keep the UI's language.
pub(crate) fn in_language<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    /// Puts the outer language back when `f` ends, by a panic too.
    struct Restore(Option<Lang>);
    impl Drop for Restore {
        fn drop(&mut self) {
            IN_LANGUAGE.set(self.0);
        }
    }
    let _restore = Restore(IN_LANGUAGE.replace(Some(lang)));
    f()
}

/// Does `lang` have a catalog entry for this plain string? (English never does: it is the source.)
pub fn has(lang: Lang, s: &str) -> bool {
    i18n().get(lang, "", s).is_some()
}

/// Translate an English UI string into the current language ([`tr`] with [`current`]).
pub fn t(s: &str) -> &str {
    tr(current(), s)
}

/// The name of a tool in the UI. A plug-in's name is verbatim, with a localized marker when
/// its catalog label has one or when it matches a localized built-in label.
pub fn tool_name(lang: Lang, t: &vectorcraft_tools::ToolInfo) -> Cow<'static, str> {
    tool_name_in(i18n(), lang, t)
}

fn tool_name_in<'a>(catalog: &'a I18n, lang: Lang, t: &vectorcraft_tools::ToolInfo) -> Cow<'a, str> {
    use vectorcraft_tools::plugin_tool::{SUFFIX, plugin_id};
    if plugin_id(t.id).is_none() {
        return Cow::Borrowed(catalog.t(lang, t.label));
    }
    if t.label == t.id {
        return Cow::Borrowed(t.id);
    }
    let marked = |name| Cow::Owned(fmt(catalog.t(lang, tl_later!("{name} (Plug-in)")), &[("name", name)]));
    if let Some(name) = t.label.strip_suffix(SUFFIX) {
        return marked(name);
    }
    let name = t.label.to_lowercase();
    let taken = vectorcraft_tools::catalog::all_tools().any(|b| catalog.t(lang, b.label).to_lowercase() == name);
    if taken { marked(t.label) } else { Cow::Borrowed(t.label) }
}

/// The status bar shortens English built-in tool names.
pub(crate) fn status_tool_name(lang: Lang, t: &vectorcraft_tools::ToolInfo) -> Cow<'static, str> {
    if lang == Lang::EN && vectorcraft_tools::plugin_tool::plugin_id(t.id).is_none() {
        return Cow::Borrowed(t.label.trim_end_matches(" Tool"));
    }
    tool_name(lang, t)
}

/// The words of the native Replace question that a Save panel asks over an existing file, in the
/// current language.
#[cfg(not(target_arch = "wasm32"))]
pub fn replace_words() -> craft::dialogs::service::ReplaceWords {
    craft::dialogs::service::ReplaceWords {
        title: t("Replace").to_string(),
        question: t("“{name}” already exists. Replace it?").to_string(),
        replace: t("Replace").to_string(),
        cancel: t("Cancel").to_string(),
    }
}

/// `label`, already in the current language, followed by a field label's colon as the current
/// language writes it (its catalog row for ":"): French puts a no-break space before the colon, and
/// Chinese and Japanese write a full-width colon.
pub fn colon(label: &str) -> String {
    format!("{label}{}", t(":"))
}

/// Translate an English UI string; unknown strings come back unchanged.
pub fn tr(lang: Lang, s: &str) -> &str {
    i18n().t(lang, s)
}

/// Like [`tr`], for an English string that needs a disambiguating `context`.
pub fn tr_ctx<'a>(lang: Lang, context: &str, s: &'a str) -> &'a str {
    i18n().tc(lang, context, s)
}

/// The translation of `s` in `lang`'s `context` rows alone, or `None` when it has no such row.
pub fn tr_ctx_row<'a>(lang: Lang, context: &str, s: &'a str) -> Option<&'a str> {
    i18n().get(lang, context, s)
}

/// A name the app gives something (a default swatch's), translated where the current language has
/// a `context` row for it; any other name (one the user gave) comes back as it is.
pub fn t_name<'a>(context: &str, name: &'a str) -> &'a str {
    i18n().get(current(), context, name).unwrap_or(name)
}

/// A string keyed by its command id, falling back to the translation of the English `label`.
pub fn tr_id<'a>(lang: Lang, id: &str, label: &'a str) -> &'a str {
    i18n().tid(lang, id, label)
}

/// [`tr_id`] in the current language.
pub fn t_id<'a>(id: &str, label: &'a str) -> &'a str {
    tr_id(current(), id, label)
}

/// The Effect menu's label of effect `id` in `lang`: an `@id` row for the effect's id, else the
/// row of its English menu label. A plug-in effect's label is the plug-in's own text. `None` for
/// an id that names no effect. The Effect menu, History, Edit › Undo and Redo, the Appearance
/// panel and the effect dialogs all name an effect through this lookup.
pub fn effect_menu_label(lang: Lang, id: &str) -> Option<String> {
    match built_in_effect_label(id) {
        Some(label) => Some(tr_id(lang, id, label).to_string()),
        None => vectorcraft_plugins::effect::plugin_id(id).and_then(|_| vectorcraft_effects::effect_info(id)).map(|info| info.label.to_string()),
    }
}

/// [`effect_menu_label`] without its trailing ellipsis: an effect's name in `lang`.
pub fn effect_name(lang: Lang, id: &str) -> Option<String> {
    effect_menu_label(lang, id).map(|s| s.trim_end_matches('…').to_string())
}

/// Does `lang`'s catalog name built-in effect `id`: an `@id` row for the id, or a row for its
/// English menu label?
pub fn has_effect_name(lang: Lang, id: &str) -> bool {
    built_in_effect_label(id).is_some_and(|label| i18n().get(lang, "@id", id).is_some() || has(lang, label))
}

/// The English Effect menu label of built-in effect `id`.
fn built_in_effect_label(id: &str) -> Option<&'static str> {
    vectorcraft_effects::built_in_effect(id).map(|(_, label)| label)
}

/// Fill `{name}` placeholders in one pass: a value that holds `{name}` text stays as it is.
/// Unknown placeholders are left as written.
pub fn fmt(template: &str, args: &[(&str, &str)]) -> String {
    fmt_plain(template, args)
}

/// A plural-aware message: `one`/`other` are the English forms (with `{n}` where the count goes).
/// The count is written in plain digits.
pub fn trn(lang: Lang, n: u64, one: &str, other: &str) -> String {
    i18n().trn_plain(lang, n, one, other)
}

/// An entry of a list that mixes interface labels with names (user, file or system data) as
/// shown: a built-in entry in `lang`, a name exactly as it is (a library the user calls "Layers"
/// stays "Layers"). Show the result with the non-translating widgets (`dropdown_names`,
/// `menu_item_name`, `dim_name`).
pub fn label_or_name(lang: Lang, s: &str, built_in: bool) -> &str {
    if built_in { tr(lang, s) } else { s }
}

/// A built-in name that may end in a number ("Warm Gray 3") in `lang`: its own row, or the row of
/// the name before the number followed by the number as it is. Any other name, a color value
/// such as `K=35` among them, comes back as it is.
pub fn numbered_label(lang: Lang, s: &str) -> Cow<'_, str> {
    let catalog = i18n();
    if let Some(shown) = catalog.get(lang, "", s) {
        return Cow::Borrowed(shown);
    }
    if let Some((head, n)) = s.rsplit_once(' ')
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
        && let Some(shown) = catalog.get(lang, "", head)
    {
        return Cow::Owned(format!("{shown} {n}"));
    }
    Cow::Borrowed(s)
}

/// Translate a status or error message for display (see the module docs). Unknown messages, and
/// parts of them (file names, numbers, a reason with no entry, a JSON object or array such as
/// `{"objects": [...]}`, a value the message quotes in `"…"`, `“…”`, `'…'` or backticks, such as a
/// symbol's or a script property's name, and an `{ident}` placeholder's value, a script identifier),
/// stay as they are. A `{to}` placeholder's value that is not quoted, a printer's name such as
/// `Office Laser (Floor 2)`, is translated only when it has an exact entry, such as
/// `the default printer`. A part that starts with `{` is translated only when it is a whole message
/// with an exact entry. A part that starts with `[` is translated when it has an exact entry, such as
/// `[x, y] (two numbers)`, or when it fits a template that starts with `[` and an index of digits,
/// such as an effect's refusal ``[0] `id`: {why}``. The caption of a dialog's field at the start of a message, such as
/// `Size must be a number`, shows by its plain row ([`field_caption`]). The code that starts an error for a client that reads
/// it ([`READ_ONLY_LOCATION`], [`CHANGED_ON_DISK`]) is left out.
pub fn message(lang: Lang, s: &str) -> String {
    message_in(i18n(), lang, s)
}

fn message_in(catalog: &I18n, lang: Lang, s: &str) -> String {
    job_failure(catalog, lang, s).unwrap_or_else(|| message_whole(catalog, lang, s))
}

/// [`message_in`] without the look for a job's failure ([`job_failure`]).
fn message_whole(catalog: &I18n, lang: Lang, s: &str) -> String {
    let s = [READ_ONLY_LOCATION, CHANGED_ON_DISK].into_iter().find_map(|code| s.strip_prefix(code)?.strip_prefix(": ")).unwrap_or(s);
    if let Some(shown) = script_file_message(lang, s) {
        return shown;
    }
    // This is also a UI label. Look it up for display without making the label a nested message template.
    if s == "No document" {
        return i18n().message_exact(lang, s).unwrap_or_else(|| tr(lang, s).to_string());
    }
    // The hook sees only values that are not between quotes; a quoted value stays as written.
    catalog.message_with(lang, s, &|m, key, value| match key {
        key if key != "n" && lists_unread_kinds(m.english) => unread_kinds(catalog, lang, value, m.captures.iter().any(|(name, _)| *name == "n")),
        key if names_field(m.english, key, value) => Some(field_caption(catalog, lang, value)),
        "kinds" => left_out_kinds(lang, s, m.captures),
        "lost" if TEXT_ITEM_LOSS_WARNINGS.contains(&m.english) => text_item_losses(catalog, lang, value),
        "first" if crate::sysclip::PASTED_WITH_LOSSES.contains(&m.english) => Some(note_in(catalog, lang, value)),
        "_1" if matches!(
            m.english,
            "Saved to User Defined: {_1}"
                | "{_1}: not saved, so not closed"
                | "the preset {_1} is not a grid of that type"
                | "Imported {what}: {_1}"
                | "Saving {_1}"
                | "Saving recovery data for {_1}"
                | "Exporting {_1}"
                | "Placing {_1}"
                | "Packaging {_1}"
                | "Installed plug-in {_1}"
                | "the font {_1} is not available"
                | "The printer {_1} is no longer installed: the script's print jobs were not sent"
                | "the dialog has no control named {_1}"
                | "the palette has no control named {_1}"
        ) =>
        {
            Some(value.to_string())
        }
        "_1" | "_2" => liquify_skip_values(lang, s, m.captures).map(|(tool, kinds)| if key == "_1" { tool } else { kinds }),
        "path" | "what"
            if m.english.starts_with("Exported {path}") || m.english.starts_with("Exported {what}") || m.english == "Downloaded {what}" =>
        {
            // An export reports either a file path or the number of files written.
            (!value.strip_suffix(" files").is_some_and(|count| count.parse::<usize>().is_ok())).then(|| value.to_string())
        }
        "e" | "error" | "why" => script_file_message(lang, value),
        "characters" | "file" | "folder" | "font" | "fonts" | "glyph" | "ident" | "name" | "names" | "path" | "script" | "specifier"
        | "text_font" | "title" | "workspace" => Some(value.to_string()),
        "language" if m.english.contains(" Language pack") => Some(pack_language(catalog, lang, value)),
        "from" if m.english == "no preset named {from}" => Some(value.to_string()),
        "new" if m.english == "{what} named {new} already exists" => Some(value.to_string()),
        "paths" if m.english == "{e} (these files stay written: {paths})" => Some(value.to_string()),
        "value" if m.english == "script file is not UTF-8 text: {value}" => Some(value.to_string()),
        "to" if value != "the default printer"
            && matches!(m.english, "Sent “{title}” to {to}" | "Sent “{title}” to {to}. The spooler replied: {note}") =>
        {
            Some(value.to_string())
        }
        "to" => Some(i18n().message_exact(lang, value).unwrap_or_else(|| value.to_string())),
        _ => None,
    })
}

/// Whether the placeholder `key` of `template` holds the caption of a dialog's field: the template starts with it, as
/// `{label} must be a number` does, and `value` starts with a capital letter. A parameter's name, such as `dx`, does not.
fn names_field(template: &str, key: &str, value: &str) -> bool {
    let after = template.strip_prefix('{').and_then(|rest| rest.strip_prefix(key));
    after.is_some_and(|after| after.starts_with("} must be ")) && value.starts_with(char::is_uppercase)
}

/// The caption of a dialog's field in `lang` by its plain row, or by the row that ends with a colon, which is left out.
/// A caption that the catalog has neither row for stays as it is.
fn field_caption(catalog: &I18n, lang: Lang, caption: &str) -> String {
    let row = |text: &str| catalog.get(lang, "", text).map(|shown| vectorcraft_ui_dialogs::para_style_options::caption(shown).to_owned());
    row(caption).or_else(|| row(&format!("{caption}:"))).unwrap_or_else(|| caption.to_owned())
}

/// The language that a message about a Language pack names, `Hindi` or `Hindi (हिन्दी)`, with the name of the document
/// language translated. The pack's own name between the parentheses stays as it is, and it is left out when the
/// translation says the same. A name that the list of document languages doesn't have stays as it is.
fn pack_language(catalog: &I18n, lang: Lang, value: &str) -> String {
    let named = vectorcraft_doc::setup::LANGUAGES.iter().find_map(|&(name, ..)| {
        let rest = value.strip_prefix(name)?;
        let own = rest.strip_prefix(" (").and_then(|own| own.strip_suffix(')'));
        (rest.is_empty() || own.is_some()).then_some((catalog.t(lang, name), own))
    });
    match named {
        Some((shown, Some(own))) if shown != own => format!("{shown} ({own})"),
        Some((shown, _)) => shown.to_string(),
        None => value.to_string(),
    }
}

/// The text a queued message shows in `lang`: VectorCraft's own is a [`message`], and the text of `app.toast` shows
/// as it was given.
pub(crate) fn toast_text(lang: Lang, toast: vectorcraft_engine::cmd::toast::Toast) -> String {
    toast_text_in(i18n(), lang, toast)
}

fn toast_text_in(catalog: &I18n, lang: Lang, toast: vectorcraft_engine::cmd::toast::Toast) -> String {
    if toast.translated { message_in(catalog, lang, &toast.message) } else { toast.message }
}

/// A note the status bar lists: a [`message`], or a UI label on its own, such as a feature a paste
/// dropped. A label shows by its exact message row, else by its plain row. The name in
/// [`crate::sysclip::UNKNOWN_FEATURE`] stays as it is, even when it reads like a message.
pub(crate) fn note(lang: Lang, s: &str) -> String {
    note_in(i18n(), lang, s)
}

fn note_in(catalog: &I18n, lang: Lang, s: &str) -> String {
    if let Some(before) = crate::sysclip::UNKNOWN_FEATURE.strip_suffix("{name}")
        && let Some(name) = s.strip_prefix(before)
    {
        return catalog.message_keeping(lang, before, name, "");
    }
    let exact = catalog.message_exact(lang, s).or_else(|| catalog.get(lang, "", s).map(str::to_string));
    exact.unwrap_or_else(|| message_in(catalog, lang, s))
}

/// The first words of the names of the jobs that report `<name> failed: <error>` (`background.rs`, `print.rs`
/// and `recovery.rs`).
const JOB_WORDS: [&str; 4] = ["Saving", "Exporting", "Packaging", "Printing"];

/// A job's failure, `Saving Poster.ai failed: <error>`, with the job's name and the error each translated on its
/// own. Matched whole, it would fit the template of the name (`Saving {_1}`), which keeps the error as part of
/// the file's name. The line of a job in progress (`Saving Poster.ai…`) and the browser's line for a print it was
/// handed are not failures, also when the file's own name holds ` failed: ` ([`job_name`]). `None` for any other
/// message. The name ends at the first ` failed: `, so when such a file's job does fail, the rest of the file's
/// name is translated with the error.
fn job_failure(catalog: &I18n, lang: Lang, s: &str) -> Option<String> {
    const TEMPLATES: [&str; 2] = ["{saving} failed: {e}", "{_1} failed: {e}"];
    let (job, error) = s.split_once(" failed: ")?;
    if !JOB_WORDS.contains(&job.split(' ').next()?) {
        return None;
    }
    if s.ends_with('…') || s.ends_with("”: pick the printer in the browser's print dialog") {
        return Some(job_name(catalog, lang, s));
    }
    let (job, error) = (message_whole(catalog, lang, job), message_whole(catalog, lang, error));
    let template = TEMPLATES.iter().find_map(|t| catalog.get(lang, "@msg", t)).unwrap_or(TEMPLATES[0]);
    // With isolates, as the catalog fills a message.
    Some(craft::i18n::fmt(template, &[("saving", &job), ("_1", &job), ("e", &error)]))
}

/// The name or the line of a job in progress, translated so that a file's own name that holds ` failed: ` does not
/// fit the template of a failure. A private-use character that the text does not hold stands for those words while
/// the text is matched, so every character of the file's own name stays as it is.
fn job_name(catalog: &I18n, lang: Lang, s: &str) -> String {
    const FAILED: &str = " failed: ";
    if !s.contains(FAILED) {
        return message_whole(catalog, lang, s);
    }
    // A text that holds all of these characters stays in English.
    let Some(marker) = ('\u{F0000}'..='\u{FFFFD}').find(|c| !s.contains(*c)) else { return s.to_string() };
    message_whole(catalog, lang, &s.replace(FAILED, marker.encode_utf8(&mut [0; 4]))).replace(marker, FAILED)
}

/// File access errors from scripts put the app's reason before the literal path.
fn script_file_message(lang: Lang, text: &str) -> Option<String> {
    let (reason, path) = text.split_once(": ")?;
    if !["Script file ", "Script folder ", "Script document "].iter().any(|prefix| reason.starts_with(prefix)) {
        return None;
    }
    // Keep the existing interpretation in catalogs that already distinguish this older diagnostic.
    if reason == "Script file access denied"
        && path.ends_with(" isn't valid text")
        && i18n().get(lang, "@msg", "Script file access denied: {_1} isn't valid text").is_some()
    {
        return None;
    }
    for key in ["path", "_1"] {
        let placeholder = format!("{{{key}}}");
        if let Some(template) = i18n().get(lang, "@msg", &format!("{reason}: {placeholder}")) {
            return Some(template.replace(&placeholder, path));
        }
    }
    i18n().message_exact(lang, reason).map(|shown| format!("{shown}: {path}"))
}

/// The kinds the warning about an SVG's variables that aren't text were left out (the engine's
/// `left_out_kind` in `crates/engine/src/cmd/variablecmds/library.rs`), each translated by its
/// `variable-kind` row.
const LEFT_OUT_KINDS: [&str; 4] = ["Visibility", "Linked File", "Graph Data", "Unknown"];

/// The catalog context of [`LEFT_OUT_KINDS`].
const VARIABLE_KIND_CONTEXT: &str = "variable-kind";

/// The catalog contexts of the patterns that join the entries of [`localized_list`]: two entries, the
/// middle ones of a longer list, and its last one.
const VARIABLE_LIST_CONTEXTS: [&str; 3] = ["variable-list-two", "variable-list-middle", "variable-list-end"];

/// The list of kinds in `lang` when `s` is the warning about an SVG's variables that aren't text
/// and `caps` are its captures. Each entry is a kind of [`LEFT_OUT_KINDS`] or a `trait` the file
/// names, in backticks with each backtick in it doubled, followed by its count in parentheses; the
/// entries are separated by `, `. A kind of [`LEFT_OUT_KINDS`] is shown in `lang`, a `trait` as the
/// warning writes it, and the entries keep their order and counts, joined with the
/// `variable-list-two` row for two, and the `variable-list-middle` and `variable-list-end` rows for
/// more; a missing row leaves its part in English. `None` for any other message, or a list that
/// does not have that form.
fn left_out_kinds(lang: Lang, s: &str, caps: &[(&str, &str)]) -> Option<String> {
    let [("kinds", kinds)] = caps else { return None };
    if s.strip_prefix("variables that aren't text were left out: ") != Some(*kinds) {
        return None;
    }
    let catalog = i18n();
    let mut entries = Vec::new();
    let mut rest = *kinds;
    loop {
        let (name, after) = if let Some(quoted) = rest.strip_prefix('`') {
            // The `trait` ends at the first backtick that is not doubled.
            let mut at = 0;
            let close = loop {
                let found = at + quoted[at..].find('`')?;
                if quoted[found + 1..].starts_with('`') {
                    at = found + 2;
                } else {
                    break found;
                }
            };
            rest.split_at(close + 2)
        } else {
            let kind = *LEFT_OUT_KINDS.iter().find(|k| rest.starts_with(**k))?;
            (catalog.get(lang, VARIABLE_KIND_CONTEXT, kind).unwrap_or(kind), &rest[kind.len()..])
        };
        let (count, after) = after.strip_prefix(" (")?.split_once(')')?;
        if count.is_empty() || !count.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        entries.push(format!("{name} ({count})"));
        if after.is_empty() {
            break;
        }
        rest = after.strip_prefix(", ")?;
    }
    localized_list(catalog, lang, &entries, "{0}, {1}")
}

/// The warnings that list settings a library text item does not keep, built in
/// `crates/engine/src/cmd/library/text.rs`.
const TEXT_ITEM_LOSS_WARNINGS: [&str; 5] = [
    "The text item does not keep its object's {lost}. Add it as a graphic to keep its look and settings.",
    "The text item does not keep its object's {lost}. Add all frames of the text as a graphic to keep its look and settings.",
    "The text item does not keep its object's {lost}. Add it together with the wrap objects as a graphic to keep its look and settings.",
    "The text item does not keep its object's {lost}. Add all frames of the text together with the wrap objects as a graphic to keep its look and settings.",
    "the text item does not keep the {lost} of its object, groups and layers",
];

/// The catalog context of [`TEXT_ITEM_LOSSES`].
const TEXT_ITEM_LOSS_CONTEXT: &str = "text-item-loss";

/// Translates a list of text item settings with the engine's commas and final "and".
fn text_item_losses(catalog: &I18n, lang: Lang, value: &str) -> Option<String> {
    let translate =
        |name: &str| TEXT_ITEM_LOSSES.contains(&name).then(|| catalog.get(lang, TEXT_ITEM_LOSS_CONTEXT, name).unwrap_or(name).to_string());
    let Some((head, last)) = value.rsplit_once(" and ") else { return translate(value) };
    let entries: Option<Vec<_>> = head.split(", ").chain(std::iter::once(last)).map(translate).collect();
    localized_list(catalog, lang, &entries?, "{0} and {1}")
}

/// The catalog context of [`UNREAD_KINDS`], [`UNKNOWN_OPERATORS`] and [`UNKNOWN_PART`].
const UNREAD_KIND_CONTEXT: &str = "unread-kind";

/// Whether the message template `english` lists kinds of art that the reader of `.ai` and EPS files leaves out or stops
/// at: its error (`unread_error` in `crates/eps-read/src/import/ai.rs`), or a note on left-out art
/// (`crates/eps-read/src/import/native/slots.rs`).
fn lists_unread_kinds(english: &str) -> bool {
    (english.starts_with("it has {") && english.ends_with("}, which VectorCraft doesn't read from it yet"))
        || english.starts_with("hidden layers have art this can't read ({")
        || english.starts_with("art VectorCraft can't read from the file yet is left out ({")
}

/// Translates a list of [`UNREAD_KINDS`] and operators in backticks, whose entries are separated by `, ` and, before the
/// last one, ` and `. A kind is shown by its `unread-kind` row, operators and the names of unknown parts stay as written; the entries are joined with
/// the `variable-list-*` rows. `shortened` says that a count of further kinds follows the list, so all its entries join as
/// those in the middle of a list do. `None` for a list with any other entry.
fn unread_kinds(catalog: &I18n, lang: Lang, list: &str, shortened: bool) -> Option<String> {
    let mut entries = Vec::new();
    let mut end = "{0}, {1}";
    let mut rest = list;
    loop {
        let (entry, after) = unread_kind(catalog, lang, rest)?;
        entries.push(entry);
        rest = if after.is_empty() {
            break;
        } else if let Some(last) = after.strip_prefix(" and ") {
            end = "{0} and {1}";
            last
        } else {
            after.strip_prefix(", ")?
        };
    }
    if shortened {
        let row = catalog.get(lang, "variable-list-middle", "{0}, {1}").unwrap_or("{0}, {1}");
        return entries.into_iter().reduce(|list, entry| fmt_plain(row, &[("0", &list), ("1", &entry)]));
    }
    localized_list(catalog, lang, &entries, end)
}

/// The entry at the start of `list` in `lang`, and the text after it ([`unread_kinds`]).
fn unread_kind<'a>(catalog: &I18n, lang: Lang, list: &'a str) -> Option<(String, &'a str)> {
    let row = |name: &'static str| catalog.get(lang, UNREAD_KIND_CONTEXT, name).unwrap_or(name);
    if let Some(operator) = list.strip_prefix('`') {
        let (entry, after) = list.split_at(unread_kind_end(operator, "`")? + 1);
        return Some((entry.to_string(), after));
    }
    for (entry, name) in [(UNKNOWN_OPERATORS, "ops"), (UNKNOWN_PART, "type")] {
        let (before, close) = entry.split_once(&format!("{{{name}}}"))?;
        if let Some(value) = list.strip_prefix(before) {
            let end = unread_kind_end(value, "`)")?;
            return Some((fmt_plain(row(entry), &[(name, &value[..end - close.len()])]), &value[end..]));
        }
    }
    UNREAD_KINDS.iter().find_map(|kind| {
        let after = list.strip_prefix(kind)?;
        unread_kind_boundary(after).then(|| (row(kind).to_string(), after))
    })
}

/// Where the entry that `value` starts with ends: after the first `close` at an [`unread_kind_boundary`]. The name of an
/// operator can hold a backtick.
fn unread_kind_end(value: &str, close: &str) -> Option<usize> {
    value.match_indices(close).map(|(start, mark)| start + mark.len()).find(|&end| unread_kind_boundary(&value[end..]))
}

/// Whether an entry of [`unread_kinds`]'s list can end before `after`.
fn unread_kind_boundary(after: &str) -> bool {
    after.is_empty() || after.starts_with(", ") || after.starts_with(" and ")
}

/// The catalog context of the page box names in a Crop To menu. The plain rows of "Crop", "Trim" and
/// "Art" name the Pathfinder operations and artwork.
const PAGE_BOX_CONTEXT: &str = "page-box";

/// The name of a PDF page box in the current language: its `page-box` row, or English without one.
pub(crate) fn page_box_name(page_box: vectorcraft_pdf::CropTo) -> &'static str {
    page_box_name_in(i18n(), current(), page_box)
}

fn page_box_name_in(catalog: &I18n, lang: Lang, page_box: vectorcraft_pdf::CropTo) -> &str {
    let name = page_box.label();
    catalog.get(lang, PAGE_BOX_CONTEXT, name).unwrap_or(name)
}

/// `entries`, already in `lang`, joined with the catalog's list rows. A missing row joins with a comma, and
/// before the last entry with `end`.
fn localized_list(catalog: &I18n, lang: Lang, entries: &[String], end: &str) -> Option<String> {
    let join = |context: &str, fallback: &str, a: &str, b: &str| {
        fmt_plain(catalog.get(lang, context, "{0}, {1}").unwrap_or(fallback), &[("0", a), ("1", b)])
    };
    let [two_context, middle_context, end_context] = VARIABLE_LIST_CONTEXTS;
    match entries {
        [] => None,
        [one] => Some(one.clone()),
        [a, b] => Some(join(two_context, end, a, b)),
        [first, middle @ .., last] => {
            let head = middle.iter().fold(first.clone(), |acc, w| join(middle_context, "{0}, {1}", &acc, w));
            Some(join(end_context, end, &head, last))
        }
    }
}

/// The tool labels in Liquify's warning about the objects under the brush that it left as they
/// were, each translated by its `liquify-tool` row.
const LIQUIFY_TOOLS: [&str; 7] = ["Warp", "Twirl", "Pucker", "Bloat", "Scallop", "Crystallize", "Wrinkle"];

/// The kinds of object that warning lists (the engine's `not_liquified` in
/// `crates/engine/src/cmd/distortcmds.rs`), each translated by its `liquify-kind` row.
const LIQUIFY_KINDS: [&str; 9] = ["graphs", "type", "symbols", "images", "meshes", "envelopes", "repeats", "placed documents", "blends"];

/// The catalog context of [`LIQUIFY_KINDS`].
const LIQUIFY_KIND_CONTEXT: &str = "liquify-kind";

/// The catalog context of [`LIQUIFY_TOOLS`].
const LIQUIFY_TOOL_CONTEXT: &str = "liquify-tool";

/// The catalog contexts for joining the list of object kinds.
const LIQUIFY_LIST_CONTEXTS: [&str; 3] = ["liquify-list-two", "liquify-list-middle", "liquify-list-end"];

/// The tool and the list of kinds in `lang` when `s` is Liquify's warning about the objects under
/// the brush that it left as they were and `caps` are its captures. The kinds keep their order and
/// are joined with the `liquify-list-two` row for two, and the `liquify-list-middle` and
/// `liquify-list-end` rows for more; a missing row leaves its part in English. `None` for any
/// other message, or a tool or kind that is not one of Liquify's.
fn liquify_skip_values(lang: Lang, s: &str, caps: &[(&str, &str)]) -> Option<(String, String)> {
    let cap = |name: &str| caps.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
    let (tool, n, kinds) = (cap("_1")?, cap("n")?, cap("_2")?);
    let english = if n == "1" {
        format!("{tool} left {n} object under the brush as it was ({kinds}): it reshapes paths only")
    } else {
        format!("{tool} left {n} objects under the brush as they were ({kinds}): it reshapes paths only")
    };
    if caps.len() != 3 || english != s || !LIQUIFY_TOOLS.contains(&tool) {
        return None;
    }
    let catalog = i18n();
    let words = kinds
        .split(", ")
        .map(|k| LIQUIFY_KINDS.contains(&k).then(|| catalog.get(lang, LIQUIFY_KIND_CONTEXT, k).unwrap_or(k)))
        .collect::<Option<Vec<&str>>>()?;
    let join = |context: &str, a: &str, b: &str| {
        let pattern = "{0}, {1}";
        fmt_plain(catalog.get(lang, context, pattern).unwrap_or(pattern), &[("0", a), ("1", b)])
    };
    let [two_context, middle_context, end_context] = LIQUIFY_LIST_CONTEXTS;
    let list = match words.as_slice() {
        [] => return None,
        [one] => (*one).to_string(),
        [a, b] => join(two_context, a, b),
        [first, middle @ .., last] => {
            let head = middle.iter().fold((*first).to_string(), |acc, w| join(middle_context, &acc, w));
            join(end_context, &head, last)
        }
    };
    Some((catalog.get(lang, LIQUIFY_TOOL_CONTEXT, tool).unwrap_or(tool).to_string(), list))
}

type LastMessage = Mutex<Option<(Lang, Vec<String>, String)>>;

/// The last answer for `key` in the current language. The status bar asks for the same message every frame.
fn remembered_in(cache: &LastMessage, key: &[impl AsRef<str>], make: impl FnOnce(Lang) -> String) -> String {
    let lang = current();
    let mut last = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((l, k, out)) = last.as_ref()
        && *l == lang
        && k.iter().map(String::as_str).eq(key.iter().map(AsRef::as_ref))
    {
        return out.clone();
    }
    let out = make(lang);
    *last = Some((lang, key.iter().map(|part| part.as_ref().to_owned()).collect(), out.clone()));
    out
}

fn remembered(key: &[&str], make: impl FnOnce(Lang) -> String) -> String {
    static LAST: LastMessage = Mutex::new(None);
    remembered_in(&LAST, key, make)
}

/// A status or error message of the app in the current language, remembering the last answer: its exact message row, else
/// its plain row, else its [`message`].
pub fn msg(s: &str) -> String {
    remembered(&[s], |lang| note(lang, s))
}

/// What a dialog shows in the current language for `why`, the English reason of a refusal: the plain row of a text of
/// the interface, else its [`message`].
pub fn reason(why: &str) -> String {
    i18n().get(current(), "", why).map_or_else(|| msg(why), str::to_owned)
}

/// The name of a job in progress (`Saving Poster.ai`) in the current language, remembering the last answer. Unlike
/// [`msg`], it never reads the name as a failure, also when the file's own name holds ` failed: `.
pub(crate) fn msg_job(name: &str) -> String {
    static LAST: LastMessage = Mutex::new(None);
    remembered_in(&LAST, &[name], |lang| job_name(i18n(), lang, name))
}

/// Translate each command warning before joining them for display.
pub(crate) fn msg_list(warnings: &[String]) -> String {
    static LAST: LastMessage = Mutex::new(None);
    remembered_in(&LAST, warnings, |lang| warnings.iter().map(|warning| note(lang, warning)).collect::<Vec<_>>().join("; "))
}

/// Translate each of `parts` before putting them one after the other as [`sentences`] does.
pub(crate) fn msg_sentences(parts: &[String]) -> String {
    static LAST: LastMessage = Mutex::new(None);
    remembered_in(&LAST, parts, |lang| sentences(parts.iter().map(|part| note(lang, part))))
}

/// `parts` as sentences one after the other, with a period after each one before the last that has no mark at its end.
pub(crate) fn sentences(parts: impl IntoIterator<Item = String>) -> String {
    let mut text = String::new();
    for part in parts {
        if !text.is_empty() {
            if !text.ends_with(['.', '!', '?', '…', '。', '！', '？', '।', '۔', '؟', '።', '។', '။']) {
                text.push('.');
            }
            text.push(' ');
        }
        text.push_str(&part);
    }
    text
}

/// Translate a print receipt and each warning it shows before joining them for display.
pub(crate) fn msg_print_parts(parts: &[String]) -> String {
    static LAST: LastMessage = Mutex::new(None);
    remembered_in(&LAST, parts, |lang| parts.iter().map(|part| note(lang, part)).collect::<Vec<_>>().join(" — "))
}

/// Translate an export status and its file-manager error with one status-bar cache entry.
pub(crate) fn msg_with_reveal_error(status: &str, error: &str) -> String {
    remembered(&[status, error], |lang| format!("{} ({})", note(lang, status), note(lang, error)))
}

/// Translate a Create Font error for the status bar as the window does, on one line.
pub(crate) fn msg_font_error(error: &str) -> String {
    static LAST: LastMessage = Mutex::new(None);
    remembered_in(&LAST, &[error], |lang| crate::font_studio::error_text(lang, error).replace('\n', " "))
}

/// The message `before`, `kept` and `after` make, with `before` and `after` translated as
/// [`message`] translates a message and `kept` (such as text a script threw) shown as it is, even
/// when it reads like a message that has a translation. When the translation does not hold the
/// place of `kept` exactly once, the message is shown in English.
pub fn message_keeping(lang: Lang, before: &str, kept: &str, after: &str) -> String {
    const MARKER: char = '\u{FFFC}';
    let english = || format!("{before}{kept}{after}");
    if before.contains(MARKER) || after.contains(MARKER) {
        return english();
    }
    let shown = message(lang, &format!("{before}{MARKER}{after}"));
    match shown.split_once(MARKER) {
        Some((head, tail)) if !tail.contains(MARKER) => format!("{head}{kept}{tail}"),
        _ => english(),
    }
}

/// [`message_keeping`] in the current language, remembering the last translation as [`msg`] does.
pub fn msg_keeping(before: &str, kept: &str, after: &str) -> String {
    // U+FFFC cannot start a message, so the key never equals one [`msg`] remembers.
    remembered(&[before, kept, after], |lang| message_keeping(lang, before, kept, after))
}

/// Translate a thrown script error around its literal script name and error text.
pub(crate) fn message_keeping_script_name(lang: Lang, name: &str, before: &str, kept: &str, after: &str) -> String {
    const NAME: char = '\u{F0000}';
    let Some(location) = before.strip_prefix(name).filter(|_| !name.is_empty()) else {
        return message_keeping(lang, before, kept, after);
    };
    if before.contains(NAME) || kept.contains(NAME) || after.contains(NAME) {
        return format!("{before}{kept}{after}");
    }
    let shown = message_keeping(lang, &format!("{NAME}{location}"), kept, after);
    match shown.split_once(NAME) {
        Some((head, tail)) if !tail.contains(NAME) => format!("{head}{name}{tail}"),
        _ => format!("{before}{kept}{after}"),
    }
}

/// A thrown script error in the current language, cached for redraws.
pub(crate) fn msg_keeping_script_name(name: &str, before: &str, kept: &str, after: &str) -> String {
    remembered(&[name, before, kept, after], |lang| message_keeping_script_name(lang, name, before, kept, after))
}

/// [`trn`] in the current language.
pub fn tn(n: u64, one: &str, other: &str) -> String {
    trn(current(), n, one, other)
}

/// A status or error message with a count, in English: `one` for a count of 1, else `other`, with
/// `{n}` and the `args` placeholders filled in one pass, so a value that holds `{name}` text stays
/// as it is. Unknown placeholders are left as written. The message stays English, and [`msg`]
/// shows it in the interface language through the catalogs' `@msgplural` rows.
pub fn msg_n(n: u64, one: &str, other: &str, args: &[(&str, &str)]) -> String {
    let count = n.to_string();
    let all: Vec<(&str, &str)> = std::iter::once(("n", count.as_str())).chain(args.iter().copied()).collect();
    fmt(if n == 1 { one } else { other }, &all)
}

#[cfg(test)]
pub(crate) mod tests;

/// `name` lowercased with the Latin accents that occur in language names folded away, so a
/// byte-wise sort reads alphabetically. Other scripts are left as they are.
pub fn name_sort_key(name: &str) -> String {
    name.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'è'..='ë' | 'ē' | 'ě' | 'ę' | 'ế' | 'ệ' => 'e',
            'ğ' | 'ģ' => 'g',
            'ì'..='ï' | 'ī' | 'ı' => 'i',
            'ł' | 'ļ' => 'l',
            'ñ' | 'ń' | 'ň' | 'ņ' => 'n',
            'ò'..='ö' | 'ø' | 'ő' => 'o',
            'ř' => 'r',
            'ś' | 'š' | 'ş' | 'ș' => 's',
            'ť' | 'ț' | 'ţ' => 't',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c => c,
        })
        .collect()
}
