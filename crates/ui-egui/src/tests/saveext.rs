//! A name typed in a save panel without an extension gets the chosen format's: Save, Save As,
//! Save a Copy, Export, Export Selection and other writes through a save panel. When the name
//! then names a file that is there, which the panel did not ask about, the app asks first.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::picks::{self, Picker, answer_dialog, answer_replace, cancel_dialog, open_dialogs, replace_asked, scripted};
use crate::{Services, VectorcraftApp, io};

type Written = Rc<RefCell<Vec<String>>>;

/// An app over `services` with a held save panel and a document holding one rectangle.
fn with_document(services: Services) -> (VectorcraftApp, Picker) {
    let mut app = VectorcraftApp::new(Session::new(), services);
    let picker = scripted(&mut app);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    (app, picker)
}

/// An app whose writer records the paths it is given.
fn saving_app() -> (VectorcraftApp, Picker, Written) {
    let written = Written::default();
    let w = written.clone();
    let (app, picker) = with_document(Services {
        write: Some(Box::new(move |p: &str, _: &[u8]| {
            w.borrow_mut().push(p.to_string());
            Ok(())
        })),
        ..Default::default()
    });
    (app, picker, written)
}

/// An app in a folder of its own named after `tag`, where files are written and found → (the app, the folder).
fn on_disk(tag: &str) -> (VectorcraftApp, Picker, PathBuf) {
    let dir = std::env::temp_dir().join(format!("vc-saveext-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (app, picker) = with_document(Services {
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        exists: Some(Arc::new(|p: &str| Path::new(p).exists())),
        ..Default::default()
    });
    (app, picker, dir)
}

fn in_dir(dir: &Path, name: &str) -> String {
    dir.join(name).to_string_lossy().into_owned()
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn last(w: &Written) -> String {
    w.borrow().last().cloned().unwrap_or_default()
}

fn poll(app: &mut VectorcraftApp) {
    picks::poll(app, &crate::testing::ui_context());
}

#[test]
fn export_selection_picker_refuses_changed_artwork_before_format_options() {
    assert_selection_picker_keeps_its_opening_artwork(json!({}), true);
}

#[test]
fn export_selection_picked_format_refuses_changed_artwork_before_writing() {
    assert_selection_picker_keeps_its_opening_artwork(json!({"scale": 1}), false);
}

fn assert_selection_picker_keeps_its_opening_artwork(params: Value, opens_options: bool) {
    let (mut app, picker, written) = saving_app();
    let first = app.session.active().unwrap().selection.objects[0];
    app.run("shape.rectangle", json!({"x": 45, "y": 40, "width": 10, "height": 15})).unwrap();
    let second = app.session.active().unwrap().selection.objects[0];
    assert_ne!(first, second);
    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.run("document.exportSelection", params.clone()).unwrap();
    app.run("select.set", json!({"ids": [second]})).unwrap();
    picker.answer_saved("/tmp/stale.png", None);
    poll(&mut app);
    assert!(open_dialogs(&app).is_empty(), "the old picker must not open options for the new selection");
    assert!(written.borrow().is_empty(), "the old picker must not write the new selection");
    assert!(app.ui.status.contains("The selection changed"), "{}", app.ui.status);

    app.run("document.exportSelection", params).unwrap();
    picker.answer_saved("/tmp/fresh.png", None);
    poll(&mut app);
    if opens_options {
        answer_top(&mut app, &[], true);
    }
    assert_eq!(written.borrow().as_slice(), ["/tmp/fresh.png"]);
}

/// The index of the file type with extension `ext` in the last save panel's list.
fn type_index(picker: &Picker, ext: &str) -> Option<usize> {
    picker.requests().last()?.filters.iter().position(|f| f.extensions.iter().any(|e| e == ext))
}

/// Press OK (or Cancel) on the top dialog after setting `fields`.
fn answer_top(app: &mut VectorcraftApp, fields: &[(&str, Value)], ok: bool) {
    let id = open_dialogs(app).pop().map(|d| d.id).expect("a dialog is open");
    answer_dialog(app, id, fields, ok);
    if !ok {
        cancel_dialog(app, id);
    }
}

/// A field of the top dialog, as automation lists it.
fn top_field(app: &VectorcraftApp, field: &str) -> Option<Value> {
    open_dialogs(app).pop()?.fields?.get(field).cloned()
}

/// The path the top dialog holds: the options of the format being written. Save PDF's dialog lists its options only;
/// the file it writes is the app's job.
fn dialog_path(app: &VectorcraftApp) -> Option<String> {
    let top = open_dialogs(app).pop()?;
    if let Some(open) = app.save_pdf.as_ref().filter(|open| open.id == top.id) {
        return open.job.as_ref()?.path.clone();
    }
    top.fields?.get("path")?.as_str().map(str::to_string)
}

/// Run `run`, which opens a save panel, and answer the panel with `path` and the file type with
/// extension `ext` (macOS and the Linux portal report it; Windows answers `None`).
fn save_via<R, E>(
    app: &mut VectorcraftApp,
    picker: &Picker,
    run: impl FnOnce(&mut VectorcraftApp) -> Result<R, E>,
    (path, ext): (&str, Option<&str>),
) {
    // The reply is pending, or an error saying the command waits for its panel.
    let _ = run(app);
    let file_type = ext.map(|e| type_index(picker, e).expect("the panel offers the picked type"));
    picker.answer_saved(path, file_type);
    poll(app);
}

/// [`save_via`] for a command.
fn save_with(app: &mut VectorcraftApp, picker: &Picker, cmd: &str, params: Value, answer: (&str, Option<&str>)) {
    save_via(app, picker, |a| a.run(cmd, params), answer);
}

/// Export As with `params`: its own dialog's OK asks for the file.
fn export_as(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    let r = app.run("file.exportAs", params)?;
    answer_top(app, &[], true);
    Ok(r)
}

/// Run `cmd` and answer its save panel → the path the save goes on with: the one written, or the one
/// the dialog that opens next holds (the options of SVG, PDF, and of native and .ai files on Save As).
fn saved_from(app: &mut VectorcraftApp, picker: &Picker, written: &Written, cmd: &str, answer: (&str, Option<&str>)) -> String {
    written.borrow_mut().clear();
    save_with(app, picker, cmd, json!({}), answer);
    dialog_path(app).unwrap_or_else(|| last(written))
}

/// Each row is (command, name typed, extension of the type picked, path saved), on a fresh app.
fn assert_saved(rows: &[(&str, &str, Option<&str>, &str)]) {
    for &(cmd, typed, ext, expected) in rows {
        let (mut app, picker, w) = saving_app();
        assert_eq!(saved_from(&mut app, &picker, &w, cmd, (typed, ext)), expected, "{cmd} {typed} {ext:?}");
    }
}

/// Run `run`, then check the types the save panel it opened lists, and close the panel.
fn shows(
    app: &mut VectorcraftApp,
    picker: &Picker,
    run: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String>,
    expected: &[(&str, &[&str])],
    what: &str,
) {
    let _ = run(app);
    let shown: Vec<(String, Vec<String>)> =
        picker.requests().pop().map(|r| r.filters.into_iter().map(|f| (f.name, f.extensions)).collect()).unwrap_or_default();
    let expected: Vec<(String, Vec<String>)> =
        expected.iter().map(|(name, exts)| (name.to_string(), exts.iter().map(|e| e.to_string()).collect())).collect();
    assert_eq!(shown, expected, "{what}");
    picker.cancel();
    poll(app);
}

/// Document Info's, the libraries', the presets', the CSS, the PostScript and the shortcut saves
/// show the one file type they write in the save panel, as Save and Export show theirs.
#[test]
fn save_panels_show_the_file_type_they_write() {
    use vectorcraft_engine::cmd::{flatten, pdfcmds, perspgrid, printpresets};
    let (mut app, picker, _) = saving_app();
    shows(&mut app, &picker, |a| a.run("docInfo.save", json!({})), &[("Text", &["txt"])], "Document Info › Save");
    for format in ["vcswatches", "gpl", "ase", "css"] {
        let label = if format == "css" { "CSS" } else { "Swatch libraries" };
        let run = |a: &mut VectorcraftApp| {
            a.run("ui.saveSwatchLibrary", json!({}))?;
            answer_top(a, &[("format", json!(format))], true);
            Ok(Value::Null)
        };
        shows(&mut app, &picker, run, &[(label, &[format])], &format!("Save Swatch Library as .{format}"));
    }
    let run = |a: &mut VectorcraftApp| {
        a.run("ui.saveGraphicStyleLibrary", json!({}))?;
        answer_top(a, &[], true);
        Ok(Value::Null)
    };
    shows(&mut app, &picker, run, &[("Graphic Style Libraries", &["vcstyles"])], "Save Graphic Style Library");
    let id = app.run("library.create", json!({"name": "Brand"})).unwrap()["id"].as_str().unwrap().to_string();
    let run = |a: &mut VectorcraftApp| {
        io::save_command_output_named(a, "library.export", "Brand.vclibrary", json!({"library": id}), |_, _| Ok(Value::Null))
    };
    shows(&mut app, &picker, run, &[("Libraries", &["vclibrary"])], "Libraries panel › Export Library…");
    shows(&mut app, &picker, |a| a.run("css.exportFile", json!({"scope": "all"})), &[("CSS", &["css"])], "CSS Properties › Export All…");
    shows(&mut app, &picker, |a| a.run("file.print", json!({"format": "postscript"})), &[("PostScript", &["ps"])], "Print to a PostScript file");
    shows(&mut app, &picker, |a| a.run("shortcuts.export", json!({})), &[("Shortcut sets", &["json"])], "Keyboard Shortcuts › Export…");
    shows(
        &mut app,
        &picker,
        |a| a.run("shortcuts.exportText", json!({})),
        &[("Text", &["txt"]), ("Shortcut sheet", &["pdf"]), ("CSV", &["csv"])],
        "Keyboard Shortcuts › Export Text…",
    );
    shows(
        &mut app,
        &picker,
        |a| a.run("shortcuts.exportText", json!({"format": "sheet"})),
        &[("Shortcut sheet", &["pdf"])],
        "shortcuts.exportText with a format",
    );
    let presets = [
        ("pdf.preset.save", json!({"name": "Mine"}), "pdf.preset.export", "PDF presets", pdfcmds::PRESET_EXTS),
        ("print.presets.save", json!({"name": "Mine"}), "print.presets.export", "Print presets", printpresets::PRESET_EXTS),
        ("flattener.presets.save", json!({"name": "Mine"}), "flattener.presets.export", "Flattener presets", flatten::PRESET_EXTS),
        ("perspective.presets.save", json!({"name": "Mine"}), "perspective.presets.export", "Perspective grid presets", perspgrid::PRESET_EXTS),
        (
            "document.exportPresets.save",
            json!({"name": "Mine", "settings": {"formats": [{"format": "svg"}]}}),
            "document.exportPresets.export",
            "Export presets",
            vectorcraft_engine::cmd::fileio::SCREEN_EXPORT_PRESET_EXTS,
        ),
    ];
    for (save, params, export, label, exts) in presets {
        app.run(save, params).unwrap();
        let run = |a: &mut VectorcraftApp| crate::dialogs::preset_manager::export(a, export, exts[0], "Mine").map(|_| Value::Null);
        shows(&mut app, &picker, run, &[(label, exts)], &format!("{export}: the presets dialog's Export…"));
    }
}

#[test]
fn saves_add_the_format_extension_to_a_bare_name() {
    for (cmd, params, typed, expected) in [
        ("file.save", json!({}), "/tmp/Untitled-1", "/tmp/Untitled-1.vectorcraft"),
        ("file.saveCopy", json!({"format": "svg", "svg": {}}), "/tmp/copy", "/tmp/copy.svg"),
        ("file.saveAs", json!({"format": "pdf", "options": {}}), "/tmp/as", "/tmp/as.pdf"),
    ] {
        let (mut app, picker, w) = saving_app();
        save_with(&mut app, &picker, cmd, params, (typed, None));
        assert_eq!(last(&w), expected, "{cmd}");
        if cmd == "file.save" {
            assert_eq!(app.session.active().unwrap().path.as_deref(), Some(expected));
        }
    }
}

/// The file type picked in a save dialog that reports it decides the format (#2679): a bare name, or
/// one with the suggested name's extension in any letter case, gets the picked type's extension; an
/// extension typed for another save format stays as typed, another format's extension is replaced
/// with the picked type's, and any other gets the picked type's added. The picked type's own
/// extension typed in another case stays as typed (`a.AI` with .ai picked).
#[test]
fn the_file_type_picked_in_the_save_dialog_decides_the_format() {
    assert_saved(&[
        ("file.save", "/art/poster", Some("ai"), "/art/poster.ai"),
        ("file.save", "/art/Untitled-1.vectorcraft", Some("ai"), "/art/Untitled-1.ai"),
        ("file.save", "/art/poster.SVG", Some("ai"), "/art/poster.SVG"),
        ("file.save", "/art/poster.foo", Some("ai"), "/art/poster.foo.ai"),
        ("file.save", "/art/poster.ai", Some("vectorcraft"), "/art/poster.ai"),
        ("file.save", "/art/poster", Some("svg"), "/art/poster.svg"),
        ("file.save", "/art/poster", Some("svgz"), "/art/poster.svgz"),
        // SVG and SVG Compressed are two formats: an extension typed for one stays with the other picked.
        ("file.save", "/art/poster.svg", Some("svgz"), "/art/poster.svg"),
        ("file.saveCopy", "/art/poster.svgz", Some("svg"), "/art/poster.svgz"),
        // A dialog that doesn't say, as on Windows: the default format's extension.
        ("file.save", "/art/poster", None, "/art/poster.vectorcraft"),
        ("file.save", "/art/Untitled-1.VECTORCRAFT", Some("ai"), "/art/Untitled-1.ai"),
        ("file.save", "/art/Untitled-1.VectorCraft", Some("svg"), "/art/Untitled-1.svg"),
        ("file.saveAsTemplate", "/art/Untitled-1.VCTemplate", Some("ait"), "/art/Untitled-1.ait"),
    ]);
    // A document saved as .ai suggests `a.ai`.
    let (mut app, picker, w) = saving_app();
    app.run("file.saveAs", json!({"path": "/art/a.ai", "options": {}})).unwrap();
    assert_eq!(saved_from(&mut app, &picker, &w, "file.saveAs", ("/art/a.AI", Some("ai"))), "/art/a.AI");
}

/// A name typed with the extension of a format the save does not write has it replaced, with or
/// without a picked type: `card.ait` and `card.png` are saved as `card.vectorcraft`, not
/// `card.ait.vectorcraft`. An extension that names no format stays part of the name.
#[test]
fn a_typed_extension_of_a_format_the_save_does_not_write_is_replaced() {
    assert_saved(&[
        ("file.save", "/art/card.ait", None, "/art/card.vectorcraft"),
        ("file.save", "/art/card.png", None, "/art/card.vectorcraft"),
        ("file.save", "/art/My.Card.PNG", None, "/art/My.Card.vectorcraft"),
        ("file.save", "/art/notes.v2", None, "/art/notes.v2.vectorcraft"),
        ("file.save", "/art/card.png", Some("ai"), "/art/card.ai"),
        ("file.saveCopy", "/art/card.tif", Some("svg"), "/art/card.svg"),
        ("file.saveAsTemplate", "/art/card.ai", None, "/art/card.vctemplate"),
        ("file.saveAsTemplate", "/art/card.pdf", Some("ait"), "/art/card.ait"),
        ("file.saveAsTemplate", "/art/card.ait", None, "/art/card.ait"),
    ]);
}

/// The name the app gave (the extension replaced, or the picked type's added) names a file that is
/// there, which the dialog did not ask about: the save asks first, and the question's OK writes that
/// file in the picked format.
#[test]
fn a_replaced_extension_asks_before_replacing_a_file_there() {
    for (typed, ext, there, format) in
        [("/art/card.png", None, "/art/card.vectorcraft", None), ("/art/poster", Some("ai"), "/art/poster.ai", Some("ai"))]
    {
        let (mut app, picker, w) = saving_app();
        app.services.exists = Some(Arc::new(move |p: &str| p == there));
        save_with(&mut app, &picker, "file.save", json!({}), (typed, ext));
        assert_eq!(replace_asked(&app).as_deref(), Some(name_of(there)), "{typed}");
        assert!(w.borrow().is_empty());
        answer_replace(&mut app, true);
        assert_eq!(*w.borrow(), [there]);
        if let Some(format) = format {
            assert_eq!(app.session.active().unwrap().format, format);
        }
    }
}

/// A save that automation confined to a folder started: its panel answers in a later frame, outside
/// the request, and the question before replacing a file the panel did not ask about goes on under
/// that folder and as automation.
#[test]
fn a_replace_question_after_a_save_panel_goes_on_under_the_access_of_the_request() {
    let (mut app, picker, w) = saving_app();
    let inside = vectorcraft_testkit::TempDir::new("save-replace-scope");
    let typed = inside.join("card.png").to_string_lossy().into_owned();
    let there = inside.join("card.vectorcraft").to_string_lossy().into_owned();
    let t = there.clone();
    app.services.exists = Some(Arc::new(move |p: &str| p == t));
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        crate::file_asks::as_automated(&mut app, true, |app| {
            let _ = app.run("file.save", json!({}));
        })
    });
    picker.answer_saved(&typed, None);
    poll(&mut app);
    assert_eq!(replace_asked(&app).as_deref(), Some("card.vectorcraft"));
    assert_eq!(app.file_asks.replace_access(), Some((true, true)), "(confined, as automation)");
    answer_replace(&mut app, true);
    assert_eq!(*w.borrow(), [there]);
}

/// Save As to the type picked asks for that format's options: the .ai options (Version first),
/// not VectorCraft's.
#[test]
fn save_as_asks_for_the_options_of_the_file_type_picked() {
    let (mut app, picker, w) = saving_app();
    assert_eq!(saved_from(&mut app, &picker, &w, "file.saveAs", ("/art/poster", Some("ai"))), "/art/poster.ai");
    assert_eq!(top_field(&app, "format"), Some(json!("ai")));
}

/// A document saved as .ai lists .ai first: VectorCraft picked with a bare name or with the
/// suggested name saves a native file. Save a Copy and Save as Template follow the type picked too.
#[test]
fn a_document_in_another_format_saves_as_the_type_picked() {
    let (mut app, picker, w) = saving_app();
    app.run("file.saveAs", json!({"path": "/art/a.ai", "options": {}})).unwrap();
    assert_eq!(*w.borrow(), ["/art/a.ai"]);
    assert_eq!(saved_from(&mut app, &picker, &w, "file.saveAs", ("/art/poster", Some("vectorcraft"))), "/art/poster.vectorcraft");
    answer_top(&mut app, &[], false);
    assert_eq!(saved_from(&mut app, &picker, &w, "file.saveAs", ("/art/a.ai", Some("vectorcraft"))), "/art/a.vectorcraft");
    answer_top(&mut app, &[], false);
    assert_eq!(saved_from(&mut app, &picker, &w, "file.saveCopy", ("/art/copy", Some("svg"))), "/art/copy.svg");
    answer_top(&mut app, &[], false);
    assert_eq!(saved_from(&mut app, &picker, &w, "file.saveAsTemplate", ("/art/card", Some("ait"))), "/art/card.ait");
}

/// An open `.svg` saved with SVG Compressed picked, and an open `.svgz` saved with SVG picked, get the picked type's
/// extension and are written in that format (only a `.svgz` file starts with the gzip mark), by Save As and Save a Copy.
#[test]
fn svg_and_svg_compressed_save_as_each_other() {
    for (cmd, opened, picked) in
        [("file.saveAs", "svg", "svgz"), ("file.saveAs", "svgz", "svg"), ("file.saveCopy", "svg", "svgz"), ("file.saveCopy", "svgz", "svg")]
    {
        let what = format!("{cmd}: {opened} to {picked}");
        let (mut app, picker, dir) = on_disk(&format!("svg-{}-{opened}", &cmd[5..]));
        app.run("file.saveAs", json!({"path": in_dir(&dir, &format!("art.{opened}")), "svg": {}})).unwrap();
        save_with(&mut app, &picker, cmd, json!({}), (&in_dir(&dir, &format!("poster.{opened}")), Some(picked)));
        answer_top(&mut app, &[], true);
        let written = std::fs::read(dir.join(format!("poster.{picked}"))).unwrap_or_default();
        assert!(!written.is_empty(), "{what}");
        assert_eq!(written.starts_with(&[0x1f, 0x8b]), picked == "svgz", "{what}");
        assert!(!dir.join(format!("poster.{opened}")).exists(), "{what}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `card` typed in the save panel becomes `card.vectorcraft`, a file the panel did not ask about:
/// Save asks before replacing it, Cancel leaves it as it was, and OK replaces it.
#[test]
fn a_name_given_its_extension_asks_before_replacing_a_file_there() {
    let (mut app, picker, dir) = on_disk("ask");
    let card = dir.join("card.vectorcraft");
    let path = card.to_string_lossy().into_owned();
    let typed = in_dir(&dir, "card");
    std::fs::write(&card, b"the old card").unwrap();
    save_with(&mut app, &picker, "file.save", json!({}), (&typed, None));
    assert!(replace_asked(&app).is_some(), "Save asks before replacing card.vectorcraft");
    answer_replace(&mut app, false);
    assert!(!app.any_dialog_open());
    assert_eq!(std::fs::read(&card).unwrap(), b"the old card", "Cancel leaves the file as it was");
    assert_eq!(app.session.active().unwrap().path, None);
    save_with(&mut app, &picker, "file.save", json!({}), (&typed, None));
    answer_replace(&mut app, true);
    assert!(!app.any_dialog_open());
    assert_ne!(std::fs::read(&card).unwrap(), b"the old card", "OK replaces it");
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some(path.as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A name given its extension writes at once when no file is there, and a name typed with its
/// extension writes at once too (the save panel checked that file itself).
#[test]
fn a_name_given_its_extension_writes_at_once_when_no_file_is_there() {
    let (mut app, picker, dir) = on_disk("fresh");
    save_with(&mut app, &picker, "file.save", json!({}), (&in_dir(&dir, "fresh"), None));
    assert!(replace_asked(&app).is_none());
    assert!(dir.join("fresh.vectorcraft").exists());
    let _ = std::fs::remove_dir_all(&dir);
    let (mut app, picker, dir) = on_disk("typed");
    std::fs::write(dir.join("card.vectorcraft"), b"the old card").unwrap();
    save_with(&mut app, &picker, "file.save", json!({}), (&in_dir(&dir, "card.vectorcraft"), None));
    assert!(replace_asked(&app).is_none());
    assert_ne!(std::fs::read(dir.join("card.vectorcraft")).unwrap(), b"the old card");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another program creates the picked file while the options dialog after the save panel is open:
/// its OK asks before replacing that file. Cancel leaves the file as it was, and OK replaces it.
fn assert_asks_about_a_file_created_meanwhile(tag: &str, cmd: &str, typed: &str, streams: bool) {
    let (mut app, picker, dir) = on_disk(tag);
    if streams {
        app.services.stream_shared = Some(Arc::new(|p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
            std::fs::File::create(p).and_then(|mut f| fill(&mut f)).map_err(|e| e.to_string())
        }));
    }
    app.run("select.all", json!({})).unwrap();
    for proceed in [false, true] {
        save_with(&mut app, &picker, cmd, json!({}), (&in_dir(&dir, typed), None));
        let path = dialog_path(&app).expect("the options dialog is open");
        std::fs::write(&path, b"another program's file").unwrap();
        answer_top(&mut app, &[], true);
        // An export asks while its options dialog closes, so the question opens in the next frame.
        let ctx = app.ui_ctx.clone().expect("a window context");
        picks::draw_dialogs(&mut app, &ctx);
        assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![path.clone()]), "{cmd} {typed}");
        assert_eq!(std::fs::read(&path).unwrap(), b"another program's file", "{cmd} {typed}: nothing is written while it asks");
        answer_replace(&mut app, proceed);
        let kept = std::fs::read(&path).unwrap() == b"another program's file";
        assert_eq!(kept, !proceed, "{cmd} {typed}, OK: {proceed}");
        if !proceed {
            std::fs::remove_file(&path).unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_export_asks_about_a_file_created_while_its_options_are_open() {
    assert_asks_about_a_file_created_meanwhile("meanwhile-export", "document.exportSelection", "card.png", false);
    assert_asks_about_a_file_created_meanwhile("meanwhile-export-bare", "document.exportSelection", "card", false);
}

#[test]
fn save_as_asks_about_a_file_created_while_its_options_are_open() {
    assert_asks_about_a_file_created_meanwhile("meanwhile-save", "file.saveAs", "card.vectorcraft", false);
    assert_asks_about_a_file_created_meanwhile("meanwhile-stream", "file.saveAs", "card.vectorcraft", true);
}

/// View PDF after Saving opens nothing while the save asks about another program's file, and the PDF
/// once OK has written it.
#[test]
fn a_pdf_is_viewed_once_the_replace_question_is_answered() {
    let (mut app, _, dir) = on_disk("meanwhile-view");
    let path = in_dir(&dir, "card.pdf");
    vectorcraft_engine::cmd::fileio::expect_new(&path);
    std::fs::write(&path, b"another program's file").unwrap();
    let params = json!({"path": path, "viewAfterSaving": true});
    io::save_pdf(&mut app, vectorcraft_engine::cmd::fileio::SaveMode::SaveAs, params).unwrap();
    crate::background::wait_all(&mut app);
    assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![path.clone()]));
    assert_eq!(app.pending_url, None, "another program's file is not opened");
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    assert!(std::fs::read(&path).unwrap().starts_with(b"%PDF"));
    assert!(app.pending_url.as_deref().is_some_and(|url| url.ends_with("/card.pdf")), "{:?}", app.pending_url);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A name picked for an export that is canceled in its options is an ordinary name again: an export
/// given that path replaces the file another program puts there later, without asking.
#[test]
fn a_canceled_export_leaves_no_name_to_ask_about() {
    let (mut app, picker, dir) = on_disk("meanwhile-canceled");
    app.run("select.all", json!({})).unwrap();
    save_with(&mut app, &picker, "document.exportSelection", json!({}), (&in_dir(&dir, "card.png"), None));
    let path = dialog_path(&app).expect("the options dialog is open");
    let id = open_dialogs(&app).pop().unwrap().id;
    cancel_dialog(&mut app, id);
    std::fs::write(&path, b"another program's file").unwrap();
    let r = app.run("file.exportAs", json!({"format": "png", "path": path})).unwrap();
    assert!(r.get("pending").is_none(), "{r}");
    assert_eq!(std::fs::read(&path).unwrap()[1..4], *b"PNG");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An export of several files asks about one that another program creates while the ones before it
/// are written. OK replaces that one and leaves the finished files alone.
#[test]
fn an_export_asks_about_a_later_file_created_while_the_first_is_written() {
    let (mut app, _, dir) = on_disk("meanwhile-later");
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "B"})).unwrap();
    let writes = Rc::new(RefCell::new(0));
    let count = writes.clone();
    app.services.write_new = Some(crate::testing::new_file_writer());
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        *count.borrow_mut() += 1;
        if p.ends_with("Art-Artboard-1.png") {
            std::fs::write(p.replace("Art-Artboard-1.png", "Art-B.png"), b"another program's file").map_err(|e| e.to_string())?;
        }
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    let (first, second) = (in_dir(&dir, "Art-Artboard-1.png"), in_dir(&dir, "Art-B.png"));
    app.run("file.exportAs", json!({"format": "png", "useArtboards": true, "path": in_dir(&dir, "Art.png")})).unwrap();
    assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![second.clone()]));
    assert_eq!(std::fs::read(&second).unwrap(), b"another program's file");
    let written = std::fs::read(&first).unwrap();
    assert_eq!(written[1..4], *b"PNG");
    answer_replace(&mut app, true);
    assert_eq!(std::fs::read(&second).unwrap()[1..4], *b"PNG", "OK replaces it");
    assert_eq!(std::fs::read(&first).unwrap(), written);
    assert_eq!(*writes.borrow(), 2, "the finished file is not written again");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Save a Copy, Export Selection, Export for Office and Export As's OK ask the same way before
/// replacing a file that a name given its extension names, and the question's OK writes it.
#[test]
fn every_write_through_a_save_panel_asks_before_replacing() {
    let cases = [
        ("file.saveCopy", json!({"format": "svg", "svg": {}}), "/tmp/out.svg"),
        ("document.exportSelection", json!({}), "/tmp/out.png"),
        ("document.exportForOffice", json!({"ppi": 150}), "/tmp/out.png"),
    ];
    for (cmd, params, path) in cases {
        let (mut app, picker, w) = saving_app();
        app.services.exists = Some(Arc::new(|_: &str| true));
        app.run("select.all", json!({})).unwrap();
        save_with(&mut app, &picker, cmd, params, ("/tmp/out", None));
        assert!(w.borrow().is_empty(), "{cmd}: nothing is written while it asks");
        assert_eq!(replace_asked(&app).as_deref(), Some(name_of(path)), "{cmd}");
        answer_replace(&mut app, true);
        // Export Selection without params continues in the format's options, whose OK writes it.
        if cmd == "document.exportSelection" {
            assert_eq!(dialog_path(&app).as_deref(), Some(path), "{cmd}");
            assert!(w.borrow().is_empty(), "{cmd}: nothing is written before the options' OK");
            answer_top(&mut app, &[], true);
        }
        assert_eq!(last(&w), path, "{cmd}");
    }
    // Export As: the question's OK goes on to PNG Options.
    let (mut app, picker, w) = saving_app();
    app.services.exists = Some(Arc::new(|_: &str| true));
    save_via(&mut app, &picker, |a| export_as(a, json!({"format": "png"})), ("/tmp/out", None));
    assert_eq!(replace_asked(&app).as_deref(), Some("out.png"));
    answer_replace(&mut app, true);
    assert_eq!(dialog_path(&app).as_deref(), Some("/tmp/out.png"));
    assert!(w.borrow().is_empty());
}

/// An [`on_disk`] app with a second, 200 by 160 document behind the first, 100 by 100 one, whose Save for Web to the
/// name `art` asks whether to replace the `art.png` that is there → (the app, the folder, that file).
fn web_export_asking(tag: &str) -> (VectorcraftApp, PathBuf, PathBuf) {
    let (mut app, picker, dir) = on_disk(tag);
    let art = dir.join("art.png");
    std::fs::write(&art, b"the old art").unwrap();
    app.run("file.new", json!({"width": 200, "height": 160})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    save_with(&mut app, &picker, "file.saveForWeb", json!({"format": "png24"}), (&in_dir(&dir, "art"), None));
    assert_eq!(replace_asked(&app).as_deref(), Some("art.png"));
    (app, dir, art)
}

/// The OK of the question about a file there exports the document that asked, also when another one was made active
/// while the question was open.
#[test]
fn the_replace_question_exports_the_document_that_asked() {
    let (mut app, dir, art) = web_export_asking("export-front");
    let asked = app.session.active().unwrap().uid;
    app.run("document.activate", json!({"index": 1})).unwrap();
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    let written = std::fs::read(&art).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(written.starts_with(b"\x89PNG"), "OK replaces the file: {}", app.ui.status);
    // The width and height of a PNG's header.
    let size = |at: usize| u32::from_be_bytes(written[at..at + 4].try_into().unwrap());
    assert_eq!((size(16), size(20)), (100, 100), "the first document is exported");
    assert_eq!(app.session.active().unwrap().uid, asked, "the exported document is in front");
}

/// The OK of the question about a file there exports nothing once the document that asked was closed or reverted, and
/// the status bar says why.
#[test]
fn the_replace_question_exports_nothing_without_the_document_that_asked() {
    for close in [true, false] {
        let (mut app, dir, art) = web_export_asking(if close { "export-closed" } else { "export-reverted" });
        if close {
            assert!(app.session.close_document(0));
        } else {
            app.session.active_mut().unwrap().reverts += 1;
        }
        answer_replace(&mut app, true);
        crate::background::wait_all(&mut app);
        let kept = std::fs::read(&art).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept, b"the old art", "closed: {close}");
        let why = if close { crate::file_asks::closed() } else { crate::file_asks::reverted() };
        assert_eq!(app.ui.status, why, "closed: {close}");
    }
}

/// An [`on_disk`] app whose save panel answer asks whether to replace the `proof.pdf` that is there, for a requester
/// that hears why its file is not written → (the app, the folder, what the requester heard).
fn proof_asking(tag: &str) -> (VectorcraftApp, PathBuf, Written) {
    use crate::file_asks::Owner;

    let (mut app, picker, dir) = on_disk(tag);
    std::fs::write(dir.join("proof.pdf"), b"the old proof").unwrap();
    let told = Written::default();
    let t = told.clone();
    let ask = |app: &mut VectorcraftApp| {
        let reply = io::save::ask_save_path(
            app,
            craft::host::PickRequest::save("font specimen").file_name("proof.pdf"),
            Owner::Document,
            ("pdf".into(), |_| false),
            |path| Ok(path.to_string_lossy().into_owned()),
            Some(move |_: &mut VectorcraftApp, error: &str| t.borrow_mut().push(error.to_string())),
            |_, _| panic!("nothing is exported"),
        );
        Ok::<_, String>(reply)
    };
    save_via(&mut app, &picker, ask, (&in_dir(&dir, "proof"), None));
    assert_eq!(replace_asked(&app).as_deref(), Some("proof.pdf"));
    (app, dir, told)
}

/// The part of the app that asked for the file hears in English why the replace question's OK does not go on.
#[test]
fn the_replace_question_tells_the_requester_that_its_document_closed() {
    let (mut app, dir, told) = proof_asking("told");
    assert!(app.session.close_document(0));
    answer_replace(&mut app, true);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(*told.borrow(), ["The document was closed while its file dialog was open"]);
    assert_eq!(app.ui.status, crate::file_asks::closed());
}

/// When a plug-in run keeps the document that asked from being made active, the requester and the status bar give
/// that refusal, not that the document was closed.
#[test]
fn the_replace_question_tells_the_requester_that_a_plugin_holds_the_documents() {
    let (mut app, dir, told) = proof_asking("held");
    app.run("file.new", json!({"width": 200, "height": 160})).unwrap();
    super::plugin_runs::hold_documents(&mut app);
    answer_replace(&mut app, true);
    let kept = std::fs::read(dir.join("proof.pdf")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let busy = vectorcraft_engine::EngineError::PluginBusy.to_string();
    assert_eq!(*told.borrow(), [busy.as_str()]);
    assert_eq!(app.ui.status, busy);
    assert_eq!(kept, b"the old proof");
    assert_eq!(app.session.active_index(), Some(1), "the other document stays active");
}

/// Export for Office draws its picture before the save panel opens. The replace question's OK writes it also after
/// the document closed, but not over the file that document was read from with losses.
#[test]
fn the_replace_question_checks_the_file_a_closed_document_was_read_from() {
    for own in [false, true] {
        let (mut app, picker, dir) = on_disk(if own { "office-source" } else { "office-other" });
        let art = dir.join("art.png");
        std::fs::write(&art, b"the old art").unwrap();
        let st = app.session.doc_mut().unwrap();
        st.imported_from = Some(in_dir(&dir, if own { "art.png" } else { "elsewhere.eps" }));
        st.import_losses = vec!["hidden layers".into()];
        save_with(&mut app, &picker, "document.exportForOffice", json!({"ppi": 72}), (&in_dir(&dir, "art"), None));
        assert_eq!(replace_asked(&app).as_deref(), Some("art.png"), "own file: {own}");
        assert!(app.session.close_document(0));
        answer_replace(&mut app, true);
        let kept = std::fs::read(&art).unwrap() == b"the old art";
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept, own, "own file: {own}: {}", app.ui.status);
        assert_eq!(app.ui.status.contains("hidden layers"), own, "{}", app.ui.status);
    }
}

/// A file made before its save panel opened is written after the replace question, whatever document is open then.
#[test]
fn the_replace_question_writes_a_file_made_before_its_document_closed() {
    let (mut app, picker, dir) = on_disk("made");
    let notes = dir.join("notes.css");
    std::fs::write(&notes, b"the old notes").unwrap();
    let write = |app: &mut VectorcraftApp| io::write_named(app, None, "notes.css", b"the new notes".to_vec(), |_, path| Ok(json!({"path": path})));
    save_via(&mut app, &picker, write, (&in_dir(&dir, "notes"), None));
    assert_eq!(replace_asked(&app).as_deref(), Some("notes.css"));
    assert!(app.session.close_document(0));
    answer_replace(&mut app, true);
    let written = std::fs::read(&notes).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(written, b"the new notes", "{}", app.ui.status);
}

/// Export As to a format without Use Artboards (a template holds the whole document) gives the
/// export no artboard option, so an export that automation confirms gets no note that one was
/// not used.
#[test]
fn export_as_a_template_is_given_no_artboard_option() {
    for use_artboards in [false, true] {
        let (mut app, picker, w) = saving_app();
        app.ui.answering_control = true;
        let params = json!({"format": "template", "useArtboards": use_artboards});
        save_via(&mut app, &picker, |a| export_as(a, params), ("/tmp/out", None));
        assert_eq!(last(&w), "/tmp/out.vctemplate");
        assert!(!app.ui.status.contains("was not used"), "{}", app.ui.status);
    }
}

#[test]
fn typed_extensions_are_kept() {
    for (typed, format, expected) in [
        ("/tmp/art.svg", "svg", "/tmp/art.svg"),
        ("/tmp/My.Poster.SVG", "svg", "/tmp/My.Poster.SVG"),
        // A dot in the name isn't an extension.
        ("/tmp/v1.2", "png", "/tmp/v1.2.png"),
    ] {
        let (mut app, picker, w) = saving_app();
        save_via(&mut app, &picker, |a| io::export(a, Some(format), None, &json!({})), (typed, None));
        assert_eq!(last(&w), expected);
    }
}

/// A name typed in an export's save panel with the extension of another format than the one the
/// export writes gets the written format's extension: Export As PNG with `card.svg` typed goes
/// on to PNG Options with `card.png`, and each export in the table below does the same.
#[test]
fn an_export_replaces_a_typed_extension_of_another_format() {
    let (mut app, picker, _) = saving_app();
    save_via(&mut app, &picker, |a| export_as(a, json!({"format": "png"})), ("/tmp/card.svg", None));
    assert_eq!(dialog_path(&app).as_deref(), Some("/tmp/card.png"), "Export As");
    for (typed, expected, what) in [
        ("/tmp/card.svg", "/tmp/card.png", "export"),
        ("/tmp/card.PNG", "/tmp/card.pdf", "Save as PDF"),
        ("/tmp/card.ai", "/tmp/card.pdf", "Save as PDF"),
        ("/tmp/card.svg", "/tmp/card.png", "document.exportForOffice"),
        ("/tmp/sel.png", "/tmp/sel.svg", "document.exportSelection"),
        ("/tmp/sel.svgz", "/tmp/sel.svg", "document.exportSelection"),
        ("/tmp/sel", "/tmp/sel.svg", "document.exportSelection"),
        ("/tmp/art.svg", "/tmp/art.txt", "Text Export Options"),
        ("/tmp/Brand.svg", "/tmp/Brand.vclibrary", "Export Library…"),
    ] {
        let (mut app, picker, w) = saving_app();
        app.run("select.all", json!({})).unwrap();
        let run = |a: &mut VectorcraftApp| match what {
            "export" => io::export(a, Some("png"), None, &json!({})).map(|_| ()),
            "Save as PDF" => io::export_pdf(a, json!({})).map(|_| ()),
            "document.exportForOffice" => a.run(what, json!({"ppi": 150})).map(|_| ()),
            "document.exportSelection" => a.run(what, json!({"format": "svg"})).map(|_| ()),
            "Text Export Options" => {
                io::save_command_output(a, "document.export", "txt", json!({"format": "txt"}), |_, _| Ok(Value::Null)).map(|_| ())
            }
            _ => {
                let id = a.run("library.create", json!({"name": "Brand"}))?["id"].as_str().unwrap_or_default().to_string();
                io::save_command_output_named(a, "library.export", "Brand.vclibrary", json!({"library": id}), |_, _| Ok(Value::Null)).map(|_| ())
            }
        };
        save_via(&mut app, &picker, run, (typed, None));
        assert_eq!(last(&w), expected, "{what} with {typed}");
    }
}

/// A name typed with an extension of the format the export writes stays as typed, in any letter
/// case (`photo.JPEG` for a JPEG), and `art.svgz` for an SVG export is written compressed. Export
/// Selection without a `format` writes the format the typed extension names.
#[test]
fn an_export_keeps_a_typed_extension_of_the_format_it_writes() {
    let (mut app, picker, w) = saving_app();
    save_via(&mut app, &picker, |a| io::export(a, Some("jpg"), None, &json!({})), ("/tmp/photo.JPEG", None));
    assert_eq!(last(&w), "/tmp/photo.JPEG");
    let (mut app, picker, _) = saving_app();
    save_via(&mut app, &picker, |a| export_as(a, json!({"format": "svg"})), ("/tmp/art.svgz", None));
    assert_eq!(dialog_path(&app).as_deref(), Some("/tmp/art.svgz"), "Export As SVG");
    let (mut app, picker, dir) = on_disk("svgz");
    save_via(&mut app, &picker, |a| io::export(a, Some("svg"), None, &json!({})), (&in_dir(&dir, "art.svgz"), None));
    assert_eq!(std::fs::read(dir.join("art.svgz")).unwrap()[..2], [0x1f, 0x8b], "written compressed");
    let _ = std::fs::remove_dir_all(&dir);
    let (mut app, picker, w) = saving_app();
    app.run("select.all", json!({})).unwrap();
    save_with(&mut app, &picker, "document.exportSelection", json!({}), ("/tmp/sel.pdf", None));
    // Save PDF follows the save panel, and its OK writes the file.
    assert_eq!(dialog_path(&app).as_deref(), Some("/tmp/sel.pdf"));
    answer_top(&mut app, &[], true);
    assert_eq!(last(&w), "/tmp/sel.pdf", "Export Selection takes its format from the typed name");
}

/// The file name the last save panel suggested.
fn suggested_name(picker: &Picker) -> Option<String> {
    picker.requests().last()?.file_name.clone()
}

/// The folder the last save panel opened in.
fn panel_folder(picker: &Picker) -> Option<PathBuf> {
    picker.requests().last()?.directory.clone()
}

/// In a Flatpak sandbox the save panel answers with a path in the document portal, which puts only
/// that name into the folder picked. A name the export has to change (`poster` for a PDF) is not
/// written: the save panel opens again suggesting `poster.pdf`, and its answer is written. A
/// look-alike path outside the portal gets the extension at once.
#[test]
fn an_export_asks_again_for_a_name_the_document_portal_did_not_grant() {
    for portal in ["/run/user/1000/doc/a1b2c3d4", "/run/flatpak/doc/a1b2c3d4"] {
        let (mut app, picker, w) = saving_app();
        save_via(&mut app, &picker, |a| io::export_pdf(a, json!({})), (&format!("{portal}/poster"), None));
        assert!(w.borrow().is_empty(), "nothing is written under a name the portal did not grant: {:?}", w.borrow());
        assert_eq!(picker.requests().len(), 2, "the save panel opens again");
        assert_eq!(suggested_name(&picker).as_deref(), Some("poster.pdf"));
        assert_eq!(panel_folder(&picker).as_deref(), Some(Path::new(portal)), "the folder of the last answer");
        assert!(app.ui.status.contains("poster.pdf"), "{}", app.ui.status);
        picker.answer_saved(&format!("{portal}/poster.pdf"), None);
        poll(&mut app);
        assert_eq!(w.borrow().as_slice(), [format!("{portal}/poster.pdf")]);
        assert_eq!(picker.requests().len(), 2, "a granted name is written without asking again");
    }
    let (mut app, picker, w) = saving_app();
    save_via(&mut app, &picker, |a| io::export_pdf(a, json!({})), ("/home/me/run/user/1000/doc/a1b2/poster", None));
    assert_eq!(w.borrow().as_slice(), ["/home/me/run/user/1000/doc/a1b2/poster.pdf"]);
    assert_eq!(picker.requests().len(), 1);
}

/// Save As in the document portal with PDF picked and the suggested `Untitled-1.vectorcraft` kept:
/// the save panel opens again suggesting `Untitled-1.pdf` with PDF as the file type, and the PDF
/// options and the write follow its answer.
#[test]
fn save_as_asks_again_for_a_name_the_document_portal_did_not_grant() {
    let portal = "/run/user/1000/doc/a1b2c3d4";
    let (mut app, picker, w) = saving_app();
    let _ = app.run("file.saveAs", json!({}));
    let pdf = type_index(&picker, "pdf").expect("Save As offers PDF");
    picker.answer_saved(&format!("{portal}/Untitled-1.vectorcraft"), Some(pdf));
    poll(&mut app);
    assert!(w.borrow().is_empty(), "{:?}", w.borrow());
    assert!(dialog_path(&app).is_none(), "no PDF options before the name is granted");
    assert_eq!(picker.requests().len(), 2, "the save panel opens again");
    assert_eq!(suggested_name(&picker).as_deref(), Some("Untitled-1.pdf"));
    assert_eq!(panel_folder(&picker).as_deref(), Some(Path::new(portal)), "the folder of the last answer");
    assert_eq!(type_index(&picker, "pdf"), Some(0), "PDF is the first file type offered");
    picker.answer_saved(&format!("{portal}/Untitled-1.pdf"), Some(0));
    poll(&mut app);
    assert_eq!(dialog_path(&app), Some(format!("{portal}/Untitled-1.pdf")));
    answer_top(&mut app, &[], true);
    assert_eq!(last(&w), format!("{portal}/Untitled-1.pdf"));
}
