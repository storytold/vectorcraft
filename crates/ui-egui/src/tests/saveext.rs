//! A name typed in a save panel without an extension gets the chosen format's: Save, Save As,
//! Save a Copy, Export, Export Selection and other writes through a save panel. When the name
//! then names a file that is there, which the panel did not ask about, the app asks first.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::picks::{self, Picker, answer_dialog, answer_replace, cancel_dialog, open_dialogs, replace_asked, scripted};
use crate::{Services, VectorcraftApp, io};

include!("../tests/support/tests/saveext.rs");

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

/// The save panel closed while no file was at the name it answered, and one is there when the app takes the
/// answer: a question asks before it is replaced. Cancel leaves the file, and OK replaces it. A panel that found
/// the file asked about it itself.
#[test]
fn a_file_created_after_the_save_panel_closed_is_asked_about() {
    let cases = [
        ("file.saveCopy", json!({"format": "svg", "svg": {}}), "Late.svg"),
        ("document.exportForOffice", json!({"ppi": 72}), "Late.png"),
        ("shortcuts.exportText", json!({"format": "text"}), "Late.txt"),
    ];
    for (cmd, params, name) in cases {
        for (unasked, proceed) in [(true, false), (true, true), (false, true)] {
            let (mut app, held, dir) = on_disk("after-panel");
            let picker = if unasked { picks::scripted_unasked(&mut app) } else { held };
            let path = in_dir(&dir, name);
            std::fs::write(&path, b"another program's file").unwrap();
            save_with(&mut app, &picker, cmd, params.clone(), (&path, None));
            crate::background::wait_all(&mut app);
            assert_eq!(replace_asked(&app).as_deref(), unasked.then_some(name), "{cmd}: {}", app.ui.status);
            if unasked {
                assert_eq!(std::fs::read(&path).unwrap(), b"another program's file", "{cmd}: nothing replaces it while it asks");
                answer_replace(&mut app, proceed);
                crate::background::wait_all(&mut app);
            }
            assert!(!app.any_dialog_open(), "{cmd}: the answer asks nothing more");
            assert_eq!(std::fs::read(&path).unwrap() == b"another program's file", !proceed, "{cmd}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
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
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    app.services.open_file = Some(Box::new(move |path| {
        seen.borrow_mut().push(path.to_owned());
        Ok(())
    }));
    let path = in_dir(&dir, "card.pdf");
    vectorcraft_engine::cmd::fileio::expect_new(&path);
    std::fs::write(&path, b"another program's file").unwrap();
    let params = json!({"path": path, "viewAfterSaving": true});
    io::save_pdf(&mut app, vectorcraft_engine::cmd::fileio::SaveMode::SaveAs, params).unwrap();
    crate::background::wait_all(&mut app);
    assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![path.clone()]));
    assert!(opened.borrow().is_empty() && app.pending_url.is_none(), "another program's file is not opened");
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    assert!(std::fs::read(&path).unwrap().starts_with(b"%PDF"));
    assert_eq!(*opened.borrow(), [std::path::absolute(&path).unwrap().to_string_lossy().into_owned()]);
    assert!(app.pending_url.is_none(), "no browser URL");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A PDF saved with View PDF after Saving under the name of another open document opens once it is written under the
/// name picked instead.
#[test]
fn a_pdf_given_another_name_is_viewed_once_it_is_written() {
    let (mut app, picker, dir) = on_disk("open-elsewhere-view");
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    app.services.open_file = Some(Box::new(move |path| {
        seen.borrow_mut().push(path.to_owned());
        Ok(())
    }));
    let taken = in_dir(&dir, "proof.pdf");
    app.run("file.saveAs", json!({"path": taken})).unwrap();
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let params = json!({"path": taken, "viewAfterSaving": true});
    io::save_pdf(&mut app, vectorcraft_engine::cmd::fileio::SaveMode::SaveAs, params).unwrap();
    let (message, _, _) = crate::dialogs::confirm::open_question(&app).expect("the question is open");
    assert!(message.contains("proof.pdf"), "{message}");
    answer_top(&mut app, &[], true);
    poll(&mut app);
    assert_eq!(*opened.borrow(), [""; 0], "nothing is written yet");
    let named = in_dir(&dir, "proof two.pdf");
    picker.answer_saved(&named, None);
    poll(&mut app);
    crate::background::wait_all(&mut app);
    assert!(std::fs::read(&named).unwrap().starts_with(b"%PDF"));
    assert_eq!(*opened.borrow(), [std::path::absolute(&named).unwrap().to_string_lossy().into_owned()]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The OK of the question about a file there saves the document that asked, also when another one was made active while
/// the question was open.
#[test]
fn the_replace_question_saves_the_document_that_asked() {
    let (mut app, picker, dir) = on_disk("front");
    let card = dir.join("card.vectorcraft");
    std::fs::write(&card, b"the old card").unwrap();
    app.run("file.new", json!({"width": 200, "height": 160})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    let asked = app.session.active().unwrap().uid;
    save_with(&mut app, &picker, "file.save", json!({}), (&in_dir(&dir, "card"), None));
    assert!(replace_asked(&app).is_some(), "Save asks before replacing card.vectorcraft");
    app.run("document.activate", json!({"index": 1})).unwrap();
    answer_replace(&mut app, true);
    assert_ne!(std::fs::read(&card).unwrap(), b"the old card", "OK replaces it");
    let paths: Vec<_> = app.session.documents().iter().map(|d| (d.uid == asked, d.path.is_some())).collect();
    assert_eq!(paths, [(true, true), (false, false)], "{}", app.ui.status);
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

/// Creates another program's file at `p` when none is there, as `late` names it.
fn arrives(p: &str, late: &str) {
    if p == late && !Path::new(p).exists() {
        std::fs::write(p, b"another program's file").unwrap();
    }
}

/// An export asks about a file that only its writer finds, whether that is the picked file or a later
/// one of several. Cancel keeps that file, and OK replaces it.
#[test]
fn an_export_asks_about_a_file_that_only_its_writer_finds() {
    use vectorcraft_engine::cmd::fileio;

    for (picked, artboards, late) in [("Art.png", false, "Art.png"), ("Art.png", true, "Art-B.png")] {
        let (mut app, _, dir) = on_disk("writer-export");
        app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "B"})).unwrap();
        let (path, late) = (in_dir(&dir, picked), in_dir(&dir, late));
        app.services.write_new = Some(crate::testing::new_file_writer());
        let name = late.clone();
        app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
            arrives(p, &name);
            fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())
        }));
        for proceed in [false, true] {
            fileio::expect_new(&path);
            app.run("file.exportAs", json!({"format": "png", "useArtboards": artboards, "path": path})).unwrap();
            let asked = crate::dialogs::confirm::open_replace_files(&app);
            assert_eq!(asked, Some(vec![late.clone()]), "artboards: {artboards}");
            assert_eq!(std::fs::read(&late).unwrap(), b"another program's file", "nothing replaces it while it asks");
            answer_replace(&mut app, proceed);
            assert!(!app.any_dialog_open(), "the answer asks nothing more");
            let replaced = std::fs::read(&late).unwrap().starts_with(b"\x89PNG");
            assert_eq!(replaced, proceed, "artboards: {artboards}");
            fileio::settle_new(&path);
            std::fs::remove_dir_all(&dir).unwrap();
            std::fs::create_dir_all(&dir).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Background jobs that wait until the test runs them, on its own thread.
#[derive(Default)]
struct HeldJobs(Mutex<Vec<Box<dyn FnOnce() + Send>>>);

impl craft::host::Jobs for HeldJobs {
    fn spawn(&self, _name: &str, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push(job);
    }
}

/// Runs the jobs started so far, one after another, then applies their results.
fn run_held(app: &mut VectorcraftApp, jobs: &HeldJobs) {
    let held = std::mem::take(&mut *jobs.0.lock().unwrap());
    held.into_iter().for_each(|job| job());
    crate::background::poll(app);
}

/// Two background exports, or two saves, start for one name while no file is there: the second asks about the file of
/// the first. Cancel keeps that file, and OK replaces it.
#[test]
fn a_second_write_to_one_free_name_asks_about_the_file_of_the_first() {
    use vectorcraft_engine::cmd::fileio;

    // One of the two saves is a copy: a second Save As is refused while the first gives its document the file.
    for (first_cmd, cmd, name) in [
        ("file.exportAs", "file.exportAs", "card.png"),
        ("file.saveCopy", "file.saveAs", "card.vectorcraft"),
        ("file.saveAs", "file.saveCopy", "card.vectorcraft"),
    ] {
        for proceed in [false, true] {
            let (mut app, _, dir) = on_disk("one-free-name");
            let jobs = Arc::new(HeldJobs::default());
            super::background::with_jobs(&mut app, jobs.clone());
            let files = Arc::new(Mutex::new(Vec::new()));
            let written = files.clone();
            app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
                fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())?;
                written.lock().unwrap().push(b.to_vec());
                Ok(())
            }));
            let path = in_dir(&dir, name);
            let params = if cmd == "file.exportAs" { json!({"format": "png", "path": path}) } else { json!({"path": path, "options": {}}) };
            for (write, size) in [(first_cmd, 20), (cmd, 60)] {
                app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
                app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": size, "height": size})).unwrap();
                // The save panel answers with a name that is free.
                fileio::expect_new(&path);
                let r = app.run(write, params.clone()).unwrap();
                assert_eq!(r["background"], true, "{write}: {r}");
                assert!(!Path::new(&path).exists(), "{write}: the job waits");
            }
            run_held(&mut app, &jobs);
            assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![path.clone()]), "{cmd}: {}", app.ui.status);
            let first = files.lock().unwrap().clone();
            assert_eq!(first.len(), 1, "{cmd}: the second wrote nothing yet");
            assert_eq!(std::fs::read(&path).unwrap(), first[0], "{cmd}: nothing replaces the first while it asks");
            answer_replace(&mut app, proceed);
            run_held(&mut app, &jobs);
            assert!(!app.any_dialog_open(), "{cmd}: the answer asks nothing more");
            let all = files.lock().unwrap().clone();
            assert_eq!(all.len(), if proceed { 2 } else { 1 }, "{cmd}");
            assert_eq!(all.last(), std::fs::read(&path).ok().as_ref(), "{cmd}");
            assert_eq!(all.last() == first.last(), !proceed, "{cmd}: the two drawings differ");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}

/// File > Save of an EPS with a file per artboard asks about the file of a new artboard that another program created.
/// Another file of the set that changes while the question is open is asked about before it is replaced, also when
/// other saves of the document (`pressed`) run or wait as OK is pressed.
#[test]
fn a_save_in_place_asks_about_a_finished_file_that_changed_before_its_ok() {
    use crate::dialogs::confirm::open_replace_files;

    for pressed in [0, 1, 2] {
        let (mut app, _, dir) = on_disk("own-file-changed");
        let jobs = Arc::new(HeldJobs::default());
        super::background::with_jobs(&mut app, jobs.clone());
        app.services.write_shared = Some(Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
        let (path, changed, late) = (in_dir(&dir, "Art.eps"), in_dir(&dir, "Art_B.eps"), in_dir(&dir, "Art_C.eps"));
        app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "B"})).unwrap();
        let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
        app.run("file.saveAs", json!({"path": path, "options": options})).unwrap();
        run_held(&mut app, &jobs);
        assert!(Path::new(&changed).exists(), "the first save writes a file per artboard");
        app.run("artboard.new", json!({"x": 400, "y": 0, "width": 100, "height": 80, "name": "C"})).unwrap();
        let (own, arriving) = (path.clone(), late.clone());
        app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
            if p == own && !Path::new(&arriving).exists() {
                std::fs::write(&arriving, b"another program's file").map_err(|e| e.to_string())?;
            }
            std::fs::write(p, b).map_err(|e| e.to_string())
        }));
        // Runs the save whose file is compared, to its end.
        let ends = |app: &mut VectorcraftApp| {
            io::save::wait_for_checks(app);
            run_held(app, &jobs);
        };
        app.run("file.save", json!({})).unwrap();
        ends(&mut app);
        assert_eq!(open_replace_files(&app), Some(vec![late.clone()]), "pressed: {pressed}, {}", app.ui.status);
        for _ in 0..pressed {
            app.run("file.save", json!({})).unwrap();
            io::save::wait_for_checks(&mut app);
        }
        std::fs::write(&changed, b"changed").unwrap();
        answer_replace(&mut app, true);
        // OK starts immediately, queues behind the held save, or joins the second press.
        assert_eq!(app.background.queued_labels().count(), usize::from(pressed > 0), "pressed: {pressed}");
        if pressed > 0 {
            // The held save asks about the late file before the queued save starts.
            ends(&mut app);
            assert_eq!(open_replace_files(&app), Some(vec![late.clone()]), "pressed: {pressed}");
            answer_replace(&mut app, false);
        }
        ends(&mut app);
        assert_eq!(open_replace_files(&app), Some(vec![changed.clone()]), "pressed: {pressed}");
        assert_eq!(std::fs::read(&changed).unwrap(), b"changed", "it is not replaced while it asks");
        answer_replace(&mut app, true);
        ends(&mut app);
        assert!(!app.any_dialog_open(), "OK asks nothing more");
        assert!(!app.session.active().unwrap().is_dirty(), "{}", app.ui.status);
        for file in [&path, &changed, &late] {
            assert!(std::fs::read(file).unwrap().starts_with(b"%!PS"), "{file}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// A change to the document's own file after OK of a partial save opens the changed-on-disk question once.
#[test]
fn a_save_in_place_asks_once_about_its_own_file_that_changes_after_ok() {
    use craft::ui::dialog::{PromptKind, StandardPrompt};

    use crate::dialogs::confirm::open_replace_files;

    let (mut app, _, dir) = on_disk("own-file-changed-after-ok");
    let jobs = Arc::new(HeldJobs::default());
    super::background::with_jobs(&mut app, jobs.clone());
    app.services.write_shared = Some(Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    let (path, beside, late) = (in_dir(&dir, "Art.eps"), in_dir(&dir, "Art_B.eps"), in_dir(&dir, "Art_C.eps"));
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "B"})).unwrap();
    let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
    app.run("file.saveAs", json!({"path": path, "options": options})).unwrap();
    run_held(&mut app, &jobs);
    app.run("artboard.new", json!({"x": 400, "y": 0, "width": 100, "height": 80, "name": "C"})).unwrap();
    let written = Arc::new(Mutex::new(Vec::new()));
    let files = written.clone();
    let (own, arriving) = (path.clone(), late.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        if p == own && !Path::new(&arriving).exists() {
            std::fs::write(&arriving, b"another program's file").map_err(|e| e.to_string())?;
        }
        std::fs::write(p, b).map_err(|e| e.to_string())?;
        files.lock().unwrap().push(p.to_string());
        Ok(())
    }));
    app.run("file.save", json!({})).unwrap();
    io::save::wait_for_checks(&mut app);
    run_held(&mut app, &jobs);
    assert_eq!(open_replace_files(&app), Some(vec![late.clone()]));
    assert!(written.lock().unwrap().contains(&path), "the partial save writes the document's own file");

    // A held save keeps the retry queued after OK, so the change precedes the retry's comparison.
    app.run("file.save", json!({})).unwrap();
    io::save::wait_for_checks(&mut app);
    answer_replace(&mut app, true);
    assert_eq!(app.background.queued_labels().count(), 1, "the retry waits behind the held save");
    std::fs::write(&path, b"changed").unwrap();
    run_held(&mut app, &jobs);
    assert_eq!(open_replace_files(&app), Some(vec![late.clone()]), "the held save stops before writing");
    answer_replace(&mut app, false);
    io::save::wait_for_checks(&mut app);

    let question = open_dialogs(&app).pop().expect("the changed-on-disk question is open").id;
    assert!(app.dialogs().unwrap().with(|host| {
        let kind = host.get_by_id::<StandardPrompt>(question).map(StandardPrompt::kind);
        matches!(kind, Some(PromptKind::ChangedOnDisk { name, .. }) if name == "Art.eps")
    }));
    assert_eq!(std::fs::read(&path).unwrap(), b"changed", "the file stays as it is until Replace");
    written.lock().unwrap().clear();
    answer_dialog(&mut app, question, &[("choice", json!("proceed"))], true);
    run_held(&mut app, &jobs);
    assert!(!app.any_dialog_open(), "Replace asks nothing more");
    assert!(!app.session.active().unwrap().is_dirty(), "{}", app.ui.status);
    for file in [&path, &beside, &late] {
        assert!(written.lock().unwrap().contains(file), "Replace writes {file}");
        assert!(std::fs::read(file).unwrap().starts_with(b"%!PS"), "{file}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An export that fails or is canceled leaves the name free: the next export to it writes without a question, and once
/// it has ended alone, its name is an ordinary one again.
#[test]
fn an_export_that_writes_nothing_holds_no_name_afterwards() {
    use vectorcraft_engine::cmd::fileio;

    for canceled in [false, true] {
        let (mut app, _, dir) = on_disk("no-name-held");
        let jobs = Arc::new(HeldJobs::default());
        super::background::with_jobs(&mut app, jobs.clone());
        let path = in_dir(&dir, "card.png");
        let export = |app: &mut VectorcraftApp, write: crate::background::SharedWriteFn| {
            app.services.write_shared = Some(write);
            fileio::expect_new(&path);
            app.run("file.exportAs", json!({"format": "png", "path": path})).unwrap();
        };
        let ends = |app: &mut VectorcraftApp| {
            export(app, Arc::new(|_: &str, _: &[u8]| Err("the disk is full".into())));
            if canceled {
                app.background.jobs.last().unwrap().progress.as_ref().unwrap().cancel();
            }
        };
        ends(&mut app);
        run_held(&mut app, &jobs);
        assert!(!Path::new(&path).exists(), "canceled: {canceled}");
        assert!(!fileio::expects_new(&path), "canceled: {canceled}");
        ends(&mut app);
        export(&mut app, Arc::new(|p: &str, b: &[u8]| fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())));
        run_held(&mut app, &jobs);
        assert_eq!(crate::dialogs::confirm::open_replace_files(&app), None, "canceled: {canceled}");
        assert!(std::fs::read(&path).unwrap().starts_with(b"\x89PNG"), "canceled: {canceled}");
        fileio::settle_new(&path);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Another export writes the picked name while the options of the export that picked it are open, and in one case fails
/// before another program puts a file there: OK in the options asks about the file.
#[test]
fn an_export_with_its_options_open_keeps_its_free_name() {
    for fails in [false, true] {
        let (mut app, picker, dir) = on_disk("options-open");
        app.run("select.all", json!({})).unwrap();
        save_with(&mut app, &picker, "document.exportSelection", json!({}), (&in_dir(&dir, "card.png"), None));
        let path = dialog_path(&app).expect("the options dialog is open");
        let options = open_dialogs(&app).pop().unwrap().id;
        app.services.write = Some(Box::new(
            move |p: &str, b: &[u8]| {
                if fails { Err("the disk is full".into()) } else { std::fs::write(p, b).map_err(|e| e.to_string()) }
            },
        ));
        let other = app.run("file.exportAs", json!({"format": "png", "path": path}));
        assert_eq!(other.is_err(), fails, "{other:?}");
        if fails {
            std::fs::write(&path, b"another program's file").unwrap();
        }
        let there = std::fs::read(&path).unwrap();
        answer_dialog(&mut app, options, &[], true);
        let ctx = app.ui_ctx.clone().expect("a window context");
        picks::draw_dialogs(&mut app, &ctx);
        assert_eq!(app.saves.replace_unanswered.len(), 1, "fails: {fails}");
        assert_eq!(std::fs::read(&path).unwrap(), there, "fails: {fails}: nothing replaces it while it asks");
        vectorcraft_engine::cmd::fileio::settle_new(&path);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// An export of several files that is canceled after its first one ends without clearing the name that another export
/// picked, which is also one of its files: that export still asks about a file another program puts there.
#[test]
fn a_canceled_export_keeps_the_free_name_of_another() {
    use std::sync::OnceLock;
    use vectorcraft_engine::cmd::fileio;

    let (mut app, _, dir) = on_disk("name-of-another");
    let jobs = Arc::new(HeldJobs::default());
    super::background::with_jobs(&mut app, jobs.clone());
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "B"})).unwrap();
    let path = in_dir(&dir, "Art-B.png");
    let several = Arc::new(OnceLock::new());
    let (progress, late) = (several.clone(), path.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())?;
        if p.ends_with("Art-Artboard-1.png") {
            std::fs::write(&late, b"another program's file").unwrap();
            let progress: &Arc<fileio::progress::Progress> = progress.get().unwrap();
            progress.cancel();
        }
        Ok(())
    }));
    app.run("file.exportAs", json!({"format": "png", "useArtboards": true, "path": in_dir(&dir, "Art.png")})).unwrap();
    assert!(several.set(app.background.jobs[0].progress.clone().unwrap()).is_ok());
    fileio::expect_new(&path);
    app.run("file.exportAs", json!({"format": "png", "path": path})).unwrap();
    run_held(&mut app, &jobs);
    assert!(Path::new(&in_dir(&dir, "Art-Artboard-1.png")).exists(), "the first export wrote its first file");
    assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![path.clone()]), "{}", app.ui.status);
    assert_eq!(std::fs::read(&path).unwrap(), b"another program's file");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Without a window nobody can answer: a save or an export to a name that another program took fails each time, and
/// that program's file stays.
#[test]
fn a_write_without_a_window_keeps_a_late_file_each_time() {
    use vectorcraft_engine::cmd::fileio;

    for (cmd, name) in [("file.exportAs", "card.png"), ("file.saveAs", "card.vectorcraft")] {
        let (mut app, _, dir) = on_disk("no-window");
        app.ui_ctx = None;
        let path = in_dir(&dir, name);
        let params = if cmd == "file.exportAs" { json!({"format": "png", "path": path}) } else { json!({"path": path, "options": {}}) };
        fileio::expect_new(&path);
        std::fs::write(&path, b"another program's file").unwrap();
        for attempt in 0..2 {
            let refused = app.run(cmd, params.clone()).unwrap_err();
            assert!(refused.contains("not ready to ask about replacing files"), "{cmd}, attempt {attempt}: {refused}");
            assert_eq!(std::fs::read(&path).unwrap(), b"another program's file", "{cmd}, attempt {attempt}");
        }
        fileio::settle_new(&path);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// The write that OK starts sets the Export As defaults, also when another export succeeds while the question is open.
#[test]
fn an_export_resumed_after_a_late_file_sets_the_export_as_defaults() {
    use crate::dialogs::export_as::{Scope, scoped};
    use vectorcraft_engine::cmd::fileio;

    let (mut app, _, dir) = on_disk("writer-export-defaults");
    app.session.prefs.background_export = false;
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "B"})).unwrap();
    let (path, late) = (in_dir(&dir, "Art.png"), in_dir(&dir, "Art-B.png"));
    app.services.write_new = Some(crate::testing::new_file_writer());
    let name = late.clone();
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        arrives(p, &name);
        fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())
    }));

    fileio::expect_new(&path);
    let scope = Scope::new(&app, true);
    let params = json!({"format": "png", "useArtboards": true, "path": path});
    scoped(&mut app, Some(scope), |app| app.run("file.exportAs", params)).unwrap();
    assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![late.clone()]));

    let scope = Scope::new(&app, false);
    let params = json!({"format": "jpg", "path": in_dir(&dir, "Other.jpg")});
    scoped(&mut app, Some(scope), |app| app.run("file.exportAs", params)).unwrap();
    assert_eq!(app.ui.export_as_last.as_ref().unwrap().format, "jpg");

    answer_replace(&mut app, true);
    assert!(std::fs::read(&late).unwrap().starts_with(b"\x89PNG"));
    let last = app.ui.export_as_last.as_ref().unwrap();
    assert_eq!((last.format.as_str(), last.use_artboards), ("png", true));
    fileio::settle_new(&path);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The exports that write bytes made already ask about a file that only their writer finds, with no error
/// beside the question. Cancel keeps that file, and OK replaces it.
#[test]
fn an_export_of_made_bytes_asks_about_a_file_that_only_its_writer_finds() {
    use vectorcraft_engine::cmd::fileio;

    for name in ["Late.pdf", "Late.css", "Late.vclibrary", "Late.txt"] {
        for proceed in [false, true] {
            let (mut app, picker, dir) = on_disk("writer-made");
            let path = in_dir(&dir, name);
            let late = path.clone();
            app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
                arrives(p, &late);
                fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())
            }));
            let run = |a: &mut VectorcraftApp| match name {
                "Late.pdf" => io::export_pdf(a, json!({})),
                "Late.css" => io::write_named(a, None, name, b"the new notes".to_vec(), |_, path| Ok(json!({"path": path}))),
                "Late.vclibrary" => {
                    let id = a.run("library.create", json!({"name": "Brand"}))?["id"].as_str().unwrap_or_default().to_string();
                    io::save_command_output_named(a, "library.export", name, json!({"library": id}), |_, _| Ok(Value::Null))
                }
                _ => io::save_command_output(a, "document.export", "txt", json!({"format": "txt"}), |_, _| Ok(Value::Null)),
            };
            save_via(&mut app, &picker, run, (&path, None));
            assert_eq!(replace_asked(&app).as_deref(), Some(name), "{}", app.ui.status);
            assert_eq!(open_dialogs(&app).len(), 1, "{name}: only the question is open");
            assert_eq!(std::fs::read(&path).unwrap(), b"another program's file", "{name}: nothing replaces it while it asks");
            answer_replace(&mut app, proceed);
            assert!(!app.any_dialog_open(), "{name}: the answer asks nothing more");
            assert_eq!(std::fs::read(&path).unwrap() == b"another program's file", !proceed, "{name}");
            fileio::settle_new(&path);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}

/// OK checks the selection in the original drawing before replacing a late file.
#[test]
fn a_late_selection_export_checks_the_selection_in_its_drawing() {
    use vectorcraft_engine::cmd::fileio;

    for changes_selection in [true, false] {
        let (mut app, picker, dir) = on_disk("writer-selection");
        let path = in_dir(&dir, "Late.png");
        let late = path.clone();
        app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
            arrives(p, &late);
            fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())
        }));
        let opening = app.session.active_index();
        app.run("select.all", json!({})).unwrap();
        save_with(&mut app, &picker, "document.exportSelection", json!({"ppi": 72}), (&path, None));
        assert_eq!(replace_asked(&app).as_deref(), Some("Late.png"), "{}", app.ui.status);
        if changes_selection {
            app.session.execute("select.none", &json!({})).unwrap();
        } else {
            let other = app.session.add_document(vectorcraft_doc::Document::new(100., 100.), None);
            assert_eq!(app.session.active_index(), Some(other));
        }
        // The status bar keeps a refusal in English, whatever language the interface has.
        crate::i18n::in_language(crate::i18n::Lang::PSEUDO, || answer_replace(&mut app, true));
        let contents = std::fs::read(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(app.session.active_index(), opening);
        if changes_selection {
            assert_eq!(contents, b"another program's file");
            assert_eq!(app.ui.status, "The selection changed. Run Export Selection again.");
        } else {
            assert!(contents.starts_with(b"\x89PNG"), "{}", app.ui.status);
        }
    }
}

/// If the drawing closes while PDF export asks about replacing a file, OK keeps that file and reports why.
#[test]
fn a_pdf_export_keeps_a_late_file_when_its_drawing_closes() {
    use vectorcraft_engine::cmd::fileio;

    let (mut app, picker, dir) = on_disk("writer-closed-pdf");
    let path = in_dir(&dir, "Late.pdf");
    let late = path.clone();
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        arrives(p, &late);
        fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())
    }));
    save_via(&mut app, &picker, |app| io::export_pdf(app, json!({})), (&path, None));
    assert_eq!(replace_asked(&app).as_deref(), Some("Late.pdf"));
    assert!(app.session.close_document(0));
    answer_replace(&mut app, true);
    let kept = std::fs::read(&path).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(kept, b"another program's file");
    assert_eq!(app.ui.status, crate::file_asks::closed());
}

/// A PDF export keeps its lossy source when the picked path links to it before the late replace question or before its OK.
#[cfg(unix)]
#[test]
fn a_pdf_export_refuses_a_late_link_to_the_lossy_source_before_asking_and_on_ok() {
    use vectorcraft_engine::cmd::fileio;

    for link_before_question in [true, false] {
        let (mut app, picker, dir) = on_disk("writer-lossy-link");
        let source = in_dir(&dir, "Original.pdf");
        let path = in_dir(&dir, "Late.pdf");
        std::fs::write(&source, b"original drawing").unwrap();
        let st = app.session.active_mut().unwrap();
        st.imported_from = Some(source.clone());
        st.import_losses = vec!["hidden layers".into()];
        let original = source.clone();
        app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
            if !Path::new(p).exists() {
                if link_before_question {
                    std::os::unix::fs::symlink(&original, p).unwrap();
                } else {
                    std::fs::write(p, b"another program's file").unwrap();
                }
            }
            fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())
        }));
        save_via(&mut app, &picker, |app| io::export_pdf(app, json!({})), (&path, None));
        if !link_before_question {
            assert_eq!(replace_asked(&app).as_deref(), Some("Late.pdf"), "{}", app.ui.status);
            assert_eq!(std::fs::read(&path).unwrap(), b"another program's file");
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&source, &path).unwrap();
            app.session.add_document(vectorcraft_doc::Document::new(100., 100.), None);
            answer_replace(&mut app, true);
        }
        assert_eq!(replace_asked(&app), None);
        assert!(app.ui.status.contains("writing over it would lose them for good"), "{}", app.ui.status);
        assert_eq!(std::fs::read(&source).unwrap(), b"original drawing");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Export Text of the shortcut set in use asks about a file that only its writer finds. Cancel keeps that
/// file, and OK replaces it.
#[test]
fn a_shortcut_text_export_asks_about_a_file_that_only_its_writer_finds() {
    use vectorcraft_engine::cmd::fileio;

    for proceed in [false, true] {
        let (mut app, picker, dir) = on_disk("writer-shortcuts");
        let path = in_dir(&dir, "Late.txt");
        let late = path.clone();
        app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
            arrives(p, &late);
            fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())
        }));
        save_with(&mut app, &picker, "shortcuts.exportText", json!({"format": "text"}), (&path, None));
        assert_eq!(replace_asked(&app).as_deref(), Some("Late.txt"), "{}", app.ui.status);
        assert_eq!(std::fs::read(&path).unwrap(), b"another program's file", "nothing replaces it while it asks");
        answer_replace(&mut app, proceed);
        assert!(!app.any_dialog_open(), "the answer asks nothing more");
        assert_eq!(std::fs::read(&path).unwrap() == b"another program's file", !proceed);
        fileio::settle_new(&path);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Presses OK on dialog `id` with a `ui.dialog.confirm` from the control channel, and draws frames until the app answers it.
fn request_ok(app: &mut VectorcraftApp, id: craft::ui::dialog::DialogId) {
    let ctx = app.ui_ctx.clone().expect("a window context");
    let (requests, rx) = std::sync::mpsc::channel();
    app.channel = Some(craft::automation::ControlChannel::new(rx));
    let (request, reply) = craft::automation::ControlRequest::new("ui.dialog.confirm", json!({"dialog": id.value().to_string()}));
    requests.send(request).unwrap();
    for _ in 0..8 {
        app.run_control(&ctx);
        // The first frame of a dialog can take two passes, and the second one closes a dialog whose OK the app accepted
        // in the first: the request is answered after each pass's pump, as in the window.
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            picks::dialogs(app, ui);
            app.poll_held();
        });
        out.textures_delta.clear();
        if let Ok(r) = reply.try_recv() {
            assert_eq!(r["ok"], true, "{r}");
            return;
        }
    }
    panic!("the request was not answered");
}

/// Plays an action at Pause For whose second step exports to `path`, which the frame tick runs once the pause has passed.
fn export_in_a_paced_action(app: &mut VectorcraftApp, path: &str) {
    use crate::panels::actions::{PlaybackOptions, PlaybackSpeed, play, tick_playback};
    use crate::testing::actions::{action, push_set};

    let steps = [("object.move", json!({"dx": 5, "dy": 0})), ("document.export", json!({"format": "svg", "path": path}))];
    app.ui.actions = craft::automation::actions::ActionList::new();
    push_set(app, "Exports", vec![action("Move and Export", &steps)]);
    app.ui.action_playback = PlaybackOptions { speed: PlaybackSpeed::Pause, seconds: 1 };
    assert_eq!(play(app, 0, 0).unwrap()["pending"], json!(1));
    assert_eq!(tick_playback(app, 0.0), Some(1.0), "the pause starts");
    assert!(!Path::new(path).exists(), "the export waits for its turn");
    assert_eq!(tick_playback(app, 1.0), None, "the action ends with the export");
}

/// Records a batch that exports to `path` in the Action Studio panel, deletes that file, and plays the entry at Step by
/// Step, which the frame tick runs.
fn export_in_a_stepped_entry(app: &mut VectorcraftApp, path: &str) {
    use crate::panels::action_studio::{PLAY_ENTRY, advance_playback};
    use crate::panels::actions::PlaybackSpeed;

    app.session.execute("actionStudio.setRecording", &json!({"paused": false})).unwrap();
    let batch = json!({"commands": [
        {"command": "object.move", "params": {"dx": 5, "dy": 0}},
        {"command": "document.export", "params": {"format": "svg", "path": path}},
    ]});
    vectorcraft_engine::cmd::fileio::NewNames::apart(|| app.session.execute("command.batch", &batch)).unwrap();
    std::fs::remove_file(path).unwrap();
    let entry = app.session.active().unwrap().action_studio.nodes.last().expect("the batch was recorded").id();
    app.ui.action_playback.speed = PlaybackSpeed::Step;
    app.run(PLAY_ENTRY, json!({"id": entry})).unwrap();
    assert!(!Path::new(path).exists(), "the entry waits for its turn");
    let ctx = app.ui_ctx.clone().expect("a window context");
    advance_playback(app, &ctx, 0.0);
}

/// While an export's options dialog holds a name that was free in the save panel, a control request, a script or a later
/// step of a playback exports to the same path. The dialog's OK asks about that file, also when a request presses it:
/// Cancel keeps it, and OK replaces it.
#[test]
fn an_options_dialog_asks_about_a_file_that_a_request_wrote_at_its_name() {
    type Write = fn(&mut VectorcraftApp, &str);
    let request: Write = |app, path| {
        let params = json!({"command": "document.export", "params": {"format": "svg", "path": path}});
        let r = crate::testing::control_reply(app, "command", params);
        assert_eq!(r["ok"], true, "{r}");
    };
    let script: Write = |app, path| {
        let source = format!("Folder.selectDialog('Folder'); vc.run('document.export', {{path: {path:?}, format: 'svg'}});");
        app.session.execute("script.run", &json!({"source": source, "name": "export.js"})).unwrap();
        for _ in 0..10_000 {
            if !app.session.script_running() {
                return;
            }
            if app.session.script_picker().is_some() {
                let paths = vec![Path::new(path).parent().unwrap().to_string_lossy().into_owned()];
                let allow = vectorcraft_engine::script::files::PickAnswer::Allow { paths, always: false };
                assert!(app.session.script_pick(allow), "the script takes the folder it asked for");
            }
            crate::script_runs::poll(app);
        }
        panic!("the script did not end");
    };
    let writers = [
        ("request", request, false),
        ("script", script, false),
        ("request that presses OK", request, true),
        ("paced action", export_in_a_paced_action as Write, false),
        ("stepped entry", export_in_a_stepped_entry as Write, false),
    ];
    for (by, write, requested_ok) in writers {
        for proceed in [false, true] {
            let (mut app, picker, dir) = on_disk("written-under-a-dialog");
            let path = in_dir(&dir, "card.svg");
            save_via(&mut app, &picker, |a| export_as(a, json!({"format": "svg"})), (&path, None));
            assert_eq!(dialog_path(&app).as_deref(), Some(path.as_str()), "the options dialog holds the free name");
            let options = open_dialogs(&app).pop().unwrap().id;
            write(&mut app, &path);
            assert!(std::fs::read_to_string(&path).unwrap().contains("<svg"), "{by}: {}", app.ui.status);
            // So that a replacement shows.
            std::fs::write(&path, b"the first export").unwrap();

            if requested_ok {
                request_ok(&mut app, options);
            } else {
                answer_dialog(&mut app, options, &[], true);
            }
            let ctx = app.ui_ctx.clone().expect("a window context");
            // The question can wait until the options dialog is gone.
            picks::draw_dialogs(&mut app, &ctx);
            let asked = crate::dialogs::confirm::open_replace_files(&app);
            assert_eq!(asked, Some(vec![path.clone()]), "{by}: {}", app.ui.status);
            let automated = crate::dialogs::confirm::open_replace_files_access(&app).map(|(_, automated)| automated);
            assert_eq!(automated, Some(requested_ok), "{by}: the export goes on as the one who pressed OK");
            assert_eq!(std::fs::read(&path).unwrap(), b"the first export", "{by}: nothing replaces it while it asks");
            answer_replace(&mut app, proceed);
            assert_eq!(std::fs::read(&path).unwrap() == b"the first export", !proceed, "{by}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}

/// A save that streams into the picked file asks when only its writer finds a file there, with either
/// writer a streamed save can have. Cancel keeps that file, and OK replaces it.
#[test]
fn a_streamed_save_asks_about_a_file_that_only_its_writer_finds() {
    use vectorcraft_engine::cmd::fileio;

    for typed in [false, true] {
        let (mut app, _, dir) = on_disk("writer-stream");
        let path = in_dir(&dir, "card.vectorcraft");
        let name = path.clone();
        if typed {
            app.services.save_stream = Some(Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
                arrives(p, &name);
                fileio::write_save_file_with(p, fill)
            }));
        } else {
            app.services.stream_shared = Some(Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
                arrives(p, &name);
                fileio::write_file_with(p, fill).map_err(|e| e.to_string())
            }));
        }
        for proceed in [false, true] {
            let _ = std::fs::remove_file(&path);
            fileio::expect_new(&path);
            app.run("file.saveAs", json!({"path": path, "options": {}})).unwrap();
            crate::background::wait_all(&mut app);
            let asked = crate::dialogs::confirm::open_replace_files(&app);
            assert_eq!(asked, Some(vec![path.clone()]), "typed: {typed}");
            assert_eq!(std::fs::read(&path).unwrap(), b"another program's file", "nothing replaces it while it asks");
            answer_replace(&mut app, proceed);
            crate::background::wait_all(&mut app);
            assert!(!app.any_dialog_open(), "the answer asks nothing more");
            let kept = std::fs::read(&path).unwrap() == b"another program's file";
            assert_eq!(kept, !proceed, "typed: {typed}");
            assert_eq!(app.session.active().unwrap().path.is_some(), proceed, "typed: {typed}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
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

/// The OK of the question about a file there exports nothing once the document that asked was closed or reverted, and
/// the status bar says why. It keeps the reason in English whatever language the interface has.
#[test]
fn the_replace_question_exports_nothing_without_the_document_that_asked() {
    for close in [true, false] {
        let (mut app, dir, art) = web_export_asking(if close { "export-closed" } else { "export-reverted" });
        if close {
            assert!(app.session.close_document(0));
        } else {
            app.session.active_mut().unwrap().reverts += 1;
        }
        crate::i18n::in_language(crate::i18n::Lang::PSEUDO, || {
            answer_replace(&mut app, true);
            crate::background::wait_all(&mut app);
        });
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

/// The part of the app that asked for the file and the status bar get the reason that the replace question's OK does not
/// go on in English, whatever language the interface has.
#[test]
fn the_replace_question_tells_the_requester_that_its_document_closed() {
    let (mut app, dir, told) = proof_asking("told");
    assert!(app.session.close_document(0));
    crate::i18n::in_language(crate::i18n::Lang::PSEUDO, || answer_replace(&mut app, true));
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

/// A file made before its save panel opened is written also when its document was closed or reverted while the panel
/// was open.
#[test]
fn the_save_panel_writes_a_file_made_before_its_document_closed() {
    for close in [true, false] {
        let (mut app, picker, dir) = on_disk(if close { "made-closed" } else { "made-reverted" });
        let ask = |app: &mut VectorcraftApp| {
            let asked = io::write_named(app, None, "notes.css", b"the notes".to_vec(), |_, path| Ok(json!({"path": path})));
            assert_eq!(asked, Ok(json!({"pending": "fileDialog"})), "closed: {close}");
            if close {
                assert!(app.session.close_document(0));
            } else {
                app.session.active_mut().unwrap().reverts += 1;
            }
            asked
        };
        save_via(&mut app, &picker, ask, (&in_dir(&dir, "notes.css"), None));
        let written = std::fs::read(dir.join("notes.css"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(written.ok().as_deref(), Some(b"the notes".as_slice()), "closed: {close}: {}", app.ui.status);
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

/// Save As suggests the whole name of a document without a file, less a file extension the app
/// knows. A recovered document's name has none left to take off, and a folder in a title goes.
#[test]
fn save_as_suggests_every_part_of_a_name_with_a_dot() {
    let rows = [
        ("project.v2", false, "project.v2"),
        ("art.png", false, "art"),
        ("logo.svg", true, "logo.svg"),
        ("a/project.v2", true, "project.v2"),
        ("drafts/.svg", false, ".svg"),
        ("drafts/..svg", false, "."),
    ];
    for (title, recovered, name) in rows {
        let (mut app, picker, _) = saving_app();
        let st = app.session.doc_mut().unwrap();
        Arc::make_mut(&mut st.doc).title = title.into();
        if recovered {
            st.mark_recovered();
        }
        let _ = app.run("file.saveAs", json!({}));
        assert_eq!(suggested_name(&picker), Some(format!("{name}.vectorcraft")), "{title}, recovered: {recovered}");
    }
}

/// Export As, Save for Web and Document Info suggest the same name for a document without a file as
/// Save As does.
#[test]
fn exports_suggest_every_part_of_a_name_with_a_dot() {
    for (title, stem) in [("project.v2", "project.v2"), ("art.png", "art")] {
        for (cmd, params, end) in [
            ("file.exportAs", json!({"format": "jpg"}), ".jpg"),
            ("file.saveForWeb", json!({"format": "png24"}), ".png"),
            ("docInfo.save", json!({}), " Info.txt"),
        ] {
            let (mut app, picker, _) = saving_app();
            Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).title = title.into();
            let _ = if cmd == "file.exportAs" { export_as(&mut app, params) } else { app.run(cmd, params) };
            assert_eq!(suggested_name(&picker), Some(format!("{stem}{end}")), "{cmd} of {title}");
        }
    }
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
