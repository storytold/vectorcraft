//! Text Import Options: placing a text file asks how to read it (platform and character set) and
//! what to clean up (line breaks inside paragraphs, blank lines between them, runs of spaces). OK
//! places it as area type (`file.place` with `text`) and remembers the options: the next text file
//! starts from them, and is placed with them when Show Import Options is off. Opening a text file
//! (File › Open, Open Recent, a drop) asks the same: OK opens it as a new document of its text
//! (`document.open` with `text`) and remembers the options.
//!
//! Fields: `platform` (`windows` | `mac`), `characterSet` (one of [`CHARACTER_SETS`]),
//! `removeLineReturns`, `removeParagraphReturns`, `replaceSpaces` (on or off) and `spaces` (how
//! many spaces make a tab, 2–100). The `file.place` params naming the file stay with the dialog's
//! OK, which places the file and keeps the dialog open with the error when that fails.
//!
//! PLAN: no `pump`: `open_held`'s `ok` closure runs the import, so fl.A9's `text_import::pump`
//! line has no work to call.

use std::sync::Arc;

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio::{FileBytes, OpenFile};

use super::host::open_held;
use crate::VectorcraftApp;

/// The dialog kind of Text Import Options.
pub const KIND: &str = "textImport";

/// The Character Set choices: `file.place`'s `text.characterSet` value and the menu label.
const CHARACTER_SETS: [(&str, &str); 11] = [
    ("unicode", "Unicode"),
    ("ansi", "ANSI"),
    ("shiftJis", "Shift JIS"),
    ("gb2312", "GB2312"),
    ("chineseBig5", tl_later!("Chinese Big 5")),
    ("cyrillic", tl_later!("Cyrillic")),
    ("gb18030", "GB18030"),
    ("greek", tl_later!("Greek")),
    ("turkish", tl_later!("Turkish")),
    ("baltic", tl_later!("Baltic")),
    ("centralEuropean", tl_later!("Central European")),
];

/// The platforms a file can come from: `file.place`'s `text.platform` value and the menu label.
const PLATFORMS: [(&str, &str); 2] = [("windows", "Windows"), ("mac", "Mac")];

/// The fewest and most spaces that make a tab.
const SPACES: std::ops::RangeInclusive<i64> = 2..=100;

/// Is the file `p` names (`path` or `name`) a text file?
pub fn is_text(p: &Value) -> bool {
    is_text_name(p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).unwrap_or_default())
}

/// Is the file named `name` a text file, by its extension?
fn is_text_name(name: &str) -> bool {
    vectorcraft_engine::cmd::fileio::TEXT_EXTS.contains(&vectorcraft_engine::cmd::fileio::extension(name).as_str())
}

/// The rows of the dialog.
fn params() -> Vec<Param> {
    let choices = |pairs: &[(&str, &'static str)]| -> Vec<(String, Label)> {
        pairs.iter().map(|(id, label)| ((*id).to_string(), tl!(*label).into())).collect()
    };
    vec![
        Param::section(tl!("Encoding")),
        Param::new("platform", tl!("Platform"), ParamKind::choice(choices(&PLATFORMS), None)),
        Param::new("characterSet", tl!("Character Set"), ParamKind::choice(choices(&CHARACTER_SETS), None)),
        Param::section(tl!("Line Breaks")),
        Param::new("removeLineReturns", tl!("Join the lines of each paragraph"), ParamKind::bool(false)),
        Param::new("removeParagraphReturns", tl!("Remove blank lines between paragraphs"), ParamKind::bool(false)),
        Param::section(tl!("Spaces")),
        Param::new("replaceSpaces", tl!("Replace"), ParamKind::bool(false)),
        Param::new("spaces", tl!("or more spaces with a tab"), ParamKind::int(Some(*SPACES.start()), Some(*SPACES.end()), 3))
            .enabled_when("replaceSpaces", true),
    ]
}

/// The dialog over its values.
fn build(fields: &mut DialogFields) -> ParamDialog<'_> {
    ParamDialog::new(KIND, tl!("Text Import Options"), params()).values(Bind::bound(fields))
}

/// The values the dialog opens with: the options confirmed last where they are ones the dialog offers
/// (a remembered value from another version falls back to the default).
fn starting_fields(app: &VectorcraftApp) -> DialogFields {
    let last = &app.ui.text_import;
    let text = |key: &str, offered: &[(&str, &str)], default: &str| {
        last.get(key).and_then(Value::as_str).filter(|v| offered.iter().any(|(id, _)| id == v)).unwrap_or(default).to_string()
    };
    let flag = |key: &str| last.get(key).and_then(Value::as_bool).unwrap_or(false);
    let spaces = last.get("replaceSpaces").and_then(Value::as_i64).filter(|n| SPACES.contains(n));
    let mut fields = DialogFields::new();
    let platform = if cfg!(target_os = "macos") { "mac" } else { "windows" };
    fields.set("platform", FieldValue::Text(text("platform", &PLATFORMS, platform)));
    fields.set("characterSet", FieldValue::Text(text("characterSet", &CHARACTER_SETS, "unicode")));
    fields.set("removeLineReturns", FieldValue::Bool(flag("removeLineReturns")));
    fields.set("removeParagraphReturns", FieldValue::Bool(flag("removeParagraphReturns")));
    fields.set("replaceSpaces", FieldValue::Bool(spaces.is_some()));
    fields.set("spaces", FieldValue::Int(spaces.unwrap_or(3)));
    fields
}

/// Ask how to place the text file `params` (`file.place` params) names, starting from the options
/// confirmed last.
pub fn open(app: &mut VectorcraftApp, params: &Value) -> Value {
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    let dialog = HostedParamDialog::new(&ctx, KIND, starting_fields(app), build).held_ok();
    let drawing = crate::place::import_options_drawing(app, params);
    let params = params.clone();
    open_held(app, dialog, move |app, result| {
        crate::place::check_import_options_drawing(app, drawing)?;
        confirm(app, &params, result)
    });
    json!({ "dialog": KIND })
}

/// Whether File › Open of the file `name` holding `bytes` with `document.open`'s params `p` asks how
/// to read it first: it is a text file that opens as text (not a PDF or Affinity file named `.txt`),
/// and `p` gives no `text` options and names no importer.
pub(crate) fn asks(app: &VectorcraftApp, name: &str, bytes: &[u8], p: &Value) -> bool {
    is_text_name(name)
        && vectorcraft_engine::cmd::place::opens_as_text(name, bytes)
        && p.get("text").is_none()
        && p.get("importer").is_none_or(Value::is_null)
        && app.ui_ctx.is_some()
}

/// File › Open of the file `name` holding `file` (read from `path`) with `document.open`'s params
/// `p` asks how to read it first (true) when it is a text file with a question ([`asks`]): OK opens
/// it as a new document with the options, and an error keeps the dialog open. The options are remembered
/// for the next text file once the document has opened, so not when a question about its color profile is
/// canceled. The dialog starts from the options confirmed last.
pub(super) fn offer_open(app: &mut VectorcraftApp, name: &str, file: FileBytes<'_>, path: Option<String>, p: &Value) -> bool {
    if !asks(app, name, file.bytes(), p) {
        return false;
    }
    let (name, bytes) = (name.to_string(), file.to_shared());
    ask_to_open(app, p, move |app, p| {
        crate::io::open_document_then(app, &name, (&bytes).into(), path.clone(), &p, Some(remembering(&p)))?;
        Ok(())
    })
}

/// Remembers the `text` options of `p` for the next text file, once the document opened with them.
fn remembering(p: &Value) -> crate::opening::Then {
    let options = p["text"].clone();
    Box::new(move |app: &mut VectorcraftApp| app.ui.text_import = options)
}

/// [`offer_open`] of `file`, opened at `path` and left on disk until OK, which reads it off the UI thread
/// where that is available. An error is then reported as that of another file read there.
pub(super) fn offer_open_on_disk(app: &mut VectorcraftApp, path: &str, file: &Arc<OpenFile>, p: &Value) -> bool {
    if !asks(app, path, file.head(), p) {
        return false;
    }
    let (path, file) = (path.to_string(), Arc::clone(file));
    ask_to_open(app, p, move |app, p| {
        let then = Some(remembering(&p));
        if !crate::opening::available() {
            return crate::io::open_document_on_disk_then(app, &path, &file, &p, then).map(|_| ());
        }
        let file = file.again();
        crate::opening::start_with_then(app, &path, file.into(), p, false, then);
        Ok(())
    })
}

/// Whether Text Import Options leaves a text file on disk while it asks about it
/// ([`crate::placing::MAX_HELD`]).
pub(crate) fn stays_on_disk(file: &OpenFile) -> bool {
    file.len() > crate::placing::MAX_HELD
}

/// Asks how to read a text file. OK calls `open` with the params `p` and the chosen options.
fn ask_to_open(app: &mut VectorcraftApp, p: &Value, open: impl Fn(&mut VectorcraftApp, Value) -> Result<(), String> + 'static) -> bool {
    let params = p.clone();
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    let dialog = HostedParamDialog::new(&ctx, KIND, starting_fields(app), build).held_ok();
    open_held(app, dialog, move |app, result| {
        let mut p = params.clone();
        p["text"] = options(&result.fields);
        open(app, p)
    })
    .is_some()
}

/// The `text` options a text file is placed with when Show Import Options is off: those confirmed
/// last, else `file.place`'s defaults.
pub fn last_options(app: &VectorcraftApp) -> Value {
    if app.ui.text_import.is_object() { app.ui.text_import.clone() } else { json!({}) }
}

/// `file.place`'s `text` options from the answered values.
fn options(fields: &DialogFields) -> Value {
    let mut o = json!({
        "platform": fields.text("platform").unwrap_or("windows"),
        "characterSet": fields.text("characterSet").unwrap_or("unicode"),
        "removeLineReturns": fields.bool("removeLineReturns").unwrap_or(false),
        "removeParagraphReturns": fields.bool("removeParagraphReturns").unwrap_or(false),
    });
    if fields.bool("replaceSpaces").unwrap_or(false) {
        o["replaceSpaces"] = json!(fields.int("spaces").unwrap_or(3).clamp(*SPACES.start(), *SPACES.end()));
    }
    o
}

/// Places the file `params` name with the options and remembers them for the next text file; an
/// error keeps the dialog open.
fn confirm(app: &mut VectorcraftApp, params: &Value, result: &ParamResult) -> Result<(), String> {
    let mut params = params.clone();
    params["text"] = options(&result.fields);
    crate::place::run_for_user(app, &params)?;
    app.ui.text_import = params["text"].clone();
    Ok(())
}

/// What the three import dialogs' tests share: a window for the host, and the open dialog's fields,
/// field sets and held OK by dialog key.
// PLAN: the shared home of these helpers is `dialogs/host.rs` (hub-w2); they live here until it has one.
#[cfg(test)]
pub(super) mod test_support {
    use craft::ui::dialog::{HeldOk, OpenDialog};
    use serde_json::Value;
    use vectorcraft_engine::Session;

    use crate::VectorcraftApp;

    include!("../tests/support/dialogs/text_import/test_support.rs");
}

#[cfg(test)]
mod tests {
    use super::test_support as host;
    use super::*;
    use vectorcraft_engine::doc::NodeKind;

    include!("../tests/support/dialogs/text_import/tests.rs");

    /// A text file larger than the dialog holds in memory stays on disk until OK, also when it waits for
    /// another dialog to close, and opens from there. One that changes meanwhile doesn't open.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_large_text_file_is_asked_about_and_opened_on_disk() {
        let folder = vectorcraft_testkit::TempDir::new("text-import-large");
        let file = folder.join("notes.txt");
        // The spaces become one tab when the options say so.
        let words = format!("words{}end", " ".repeat(crate::placing::MAX_HELD as usize));
        std::fs::write(&file, &words).unwrap();
        let path = file.to_string_lossy().into_owned();
        let mut app = host::app();
        app.services.read = Some(Box::new(|_| panic!("the text file is left on disk")));
        app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
        let ctx = app.ui_ctx.clone().unwrap();
        for background in [false, true] {
            let other = crate::dialogs::circle_options::open(&mut app);
            let other = other["dialog"].as_str().expect("dialog kind").to_string();
            crate::io::open_file(&mut app, &path, background).unwrap();
            assert!(!host::is_open(&app, KIND), "it waits for the other dialog");
            host::cancel(&app, &other);
            crate::dialogs::host::pump(&mut app, &ctx);
            assert!(host::is_open(&app, KIND));
            host::cancel(&app, KIND);
            crate::dialogs::host::pump(&mut app, &ctx);
        }
        assert_eq!(app.session.documents().len(), 0);

        crate::io::open_file(&mut app, &path, true).unwrap();
        host::set(&app, KIND, "replaceSpaces", json!(true));
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(placed_text(&app).as_deref(), Some("words\tend"));

        let other = folder.join("other.txt");
        std::fs::write(&other, &words).unwrap();
        crate::io::open_file(&mut app, &other.to_string_lossy(), false).unwrap();
        std::fs::write(&other, b"other words").unwrap();
        let refused = host::confirm(&mut app, KIND).unwrap_err();
        assert!(refused.contains(&vectorcraft_doc::source::SourceError::Changed.to_string()), "{refused}");
        assert_eq!(app.session.documents().len(), 1);
        host::cancel(&app, KIND);

        // OK reads it off the UI thread where that is available.
        std::fs::write(&other, &words).unwrap();
        crate::opening::tests::with_threads(|| {
            crate::io::open_file(&mut app, &other.to_string_lossy(), false).unwrap();
            host::set(&app, KIND, "removeLineReturns", json!(true));
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.opening.pending.len(), 1);
            assert_eq!(app.ui.text_import["removeLineReturns"], false);
            crate::opening::wait_read(&mut app);
            crate::opening::poll(&mut app);
        });
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(placed_text(&app).as_deref(), Some("words\tend"));
        assert_eq!(app.ui.text_import["removeLineReturns"], true);
    }

    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_failed_background_open_does_not_remember_text_options() {
        let folder = vectorcraft_testkit::TempDir::new("text-import-blank");
        let file = folder.join("blank.txt");
        std::fs::write(&file, vec![b' '; crate::placing::MAX_HELD as usize + 1]).unwrap();
        let mut app = host::app();
        app.services.read = Some(Box::new(|_| panic!("the text file is left on disk")));
        app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
        let last = json!({ "removeLineReturns": false });
        app.ui.text_import = last.clone();
        crate::opening::tests::with_threads(|| {
            crate::io::open_file(&mut app, &file.to_string_lossy(), false).unwrap();
            host::set(&app, KIND, "removeLineReturns", json!(true));
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.opening.pending.len(), 1);
            assert_eq!(app.ui.text_import, last);
            crate::opening::wait_read(&mut app);
            crate::opening::poll(&mut app);
        });
        assert!(app.opening.pending.is_empty());
        assert!(app.session.documents().is_empty());
        assert_eq!(app.ui.text_import, last);
    }

    /// A text file opened while another dialog is open waits for that dialog to close before
    /// Text Import Options asks about it.
    #[test]
    fn a_text_file_opened_under_another_dialog_waits_for_it_to_close() {
        let mut app = host::app();
        let other = crate::dialogs::circle_options::open(&mut app);
        let other = other["dialog"].as_str().expect("dialog kind").to_string();
        assert!(host::is_open(&app, &other));
        crate::io::open_bytes(&mut app, "notes.txt", b"words", None).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(!host::is_open(&app, KIND), "Text Import Options waits while another dialog is open");
        host::cancel(&app, &other);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(host::is_open(&app, KIND), "asked once the other dialog closes");
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(placed_text(&app).as_deref(), Some("words"));
    }

    /// A saved step of `file.place` with a key that the command does not take asks for the options when it is played, and
    /// OK places the text.
    #[test]
    fn ok_places_the_text_of_a_played_step_with_an_old_key() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let text = vectorcraft_format::base64_encode(b"words");
        app.replay("file.place", json!({"name": "notes.txt", "dataBase64": text, "lnk": false})).unwrap();
        assert!(host::is_open(&app, KIND));
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(placed_text(&app).as_deref(), Some("words"));
    }
}
