use vectorcraft_engine::Session;

use super::*;
use crate::Services;
use crate::tests::picks::{cancel_dialog, close_shown, draw_dialogs, open_dialogs, show_question};

#[test]
fn synchronous_and_background_svg_open_apply_standard_sizing_and_legacy_override() {
    let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
    for background in [false, true] {
        for (params, expected) in [(json!({}), 72.0), (json!({"svgSizing": "legacy"}), 96.0)] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
            app.session.prefs.svg_import_standard_sizing = true;
            if background {
                start_with(&mut app, "sizing.svg", bytes.to_vec(), params);
                open_ready(&mut app);
            } else {
                crate::io::open_document(&mut app, "sizing.svg", bytes, None, &params).unwrap();
            }
            let board = &app.session.doc().unwrap().doc.artboards[0];
            assert_eq!(board.rect.width(), expected, "background={background}");
        }
    }
}

/// #9286: both real open consumers apply the same preference/explicit-option precedence and bind
/// the carried program to rendered text, rather than merely storing the requested option.
#[test]
fn synchronous_and_background_pdf_open_honor_embedded_font_preferences_and_overrides() {
    use std::fmt::Write as _;
    use vectorcraft_doc::{FILE_FONT_MIME, NodeKind};
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let mut glyph = FileGlyph { ch: 'x', outline: Default::default(), advance: 600.0 };
    glyph.outline.move_to((0.0, 0.0));
    glyph.outline.line_to((500.0, 0.0));
    glyph.outline.line_to((500.0, 700.0));
    glyph.outline.line_to((0.0, 700.0));
    glyph.outline.close_path();
    let info = FileFontInfo { family: "VectorCraftUIOpenPreference".into(), style: "Regular".into(), ..Default::default() };
    let font_bytes = build_file_font(&info, &[glyph]).unwrap();
    let mut hex = String::with_capacity(font_bytes.len() * 2);
    for b in font_bytes {
        write!(hex, "{b:02x}").unwrap();
    }
    let n = first_extra(1);
    let page = PdfPage { resources: format!("/Font << /F1 {n} 0 R >>"), ..PdfPage::new(100.0, 100.0, "BT /F1 24 Tf 10 40 Td (x) Tj ET") };
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+VectorCraftUIOpenPreference /FirstChar 120 /LastChar 120 /Widths [600] /Encoding /WinAnsiEncoding /FontDescriptor {} 0 R >>",
        n + 1
    );
    let descriptor = format!(
        "<< /Type /FontDescriptor /FontName /ABCDEF+VectorCraftUIOpenPreference /Flags 34 /FontBBox [0 -200 500 900] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 {} 0 R >>",
        n + 2
    );
    let program = format!("<< /Length {} /Filter /ASCIIHexDecode >>\nstream\n{hex}>\nendstream", hex.len() + 1);
    let bytes = pdf_with(&[page], &[&font, &descriptor, &program], None);
    for background in [false, true] {
        for (preference, explicit, expected) in [(false, None, false), (true, None, true), (false, Some(true), true), (true, Some(false), false)] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
            app.session.prefs.pdf_import_embedded_fonts = preference;
            let mut params = json!({"textAs": "text"});
            if let Some(value) = explicit {
                params["embeddedFonts"] = json!(value);
            }
            if background {
                start_with(&mut app, "embedded-preference.pdf", bytes.clone(), params);
                open_ready(&mut app);
            } else {
                crate::io::open_document(&mut app, "embedded-preference.pdf", &bytes, None, &params).unwrap();
            }
            let doc = &app.session.doc().unwrap().doc;
            let db = vectorcraft_text::FontDb::global();
            let mut text_count = 0;
            let mut carries_font = false;
            doc.walk(|node| {
                if let NodeKind::Text(text) = &node.kind {
                    assert_eq!(text.plain_text(), "x", "imported text content");
                    text_count += 1;
                    carries_font |= vectorcraft_text::layout(db, text).glyphs.iter().any(|glyph| db.is_file_font(glyph.font_id));
                }
            });
            assert_eq!(text_count, 1, "text survives: background={background}, preference={preference}, explicit={explicit:?}");
            assert_eq!(carries_font, expected, "rendered font: background={background}, preference={preference}, explicit={explicit:?}");
            assert_eq!(
                doc.images.values().any(|blob| blob.mime == FILE_FONT_MIME),
                expected,
                "owned font program: background={background}, preference={preference}, explicit={explicit:?}"
            );
        }
    }
}

#[test]
fn long_operation_busy_while_a_file_opens_or_a_background_save_runs() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    assert!(!long_operation_busy(&app));
    start(&mut app, "/art/Wait.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(10.0, 10.0), false));
    assert!(long_operation_busy(&app));
    open_ready(&mut app);
    assert!(!long_operation_busy(&app));
    let (release, held) = std::sync::mpsc::channel::<()>();
    let services = Services { write_shared: Some(std::sync::Arc::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
    app = VectorcraftApp::new(Session::new(), services);
    crate::background::run(
        &mut app,
        true,
        "Saving test.vectorcraft".into(),
        None,
        move |_| {
            let _ = held.recv();
            Ok(json!({}))
        },
        |_, r| r,
    )
    .unwrap();
    assert!(long_operation_busy(&app));
    let _ = release.send(());
    crate::background::wait_all(&mut app);
    assert!(!long_operation_busy(&app));
}

/// Wait until every file being opened has been read, keeping each result for [`poll`].
fn wait_read(app: &mut VectorcraftApp) {
    for p in &mut app.opening.pending {
        let (tx, done) = std::sync::mpsc::channel();
        // A reader that stopped without a result leaves the new channel closed too.
        if let Ok(r) = p.done.recv() {
            let _ = tx.send(r);
        }
        p.done = done;
    }
}

/// Wait until every file being opened has been read, and hand [`poll`] the error `e` in place of each result.
pub(crate) fn fail_reads(app: &mut VectorcraftApp, e: &str) {
    for p in &mut app.opening.pending {
        let (tx, done) = std::sync::mpsc::channel();
        let _ = p.done.recv();
        let _ = tx.send(Err(e.to_string()));
        p.done = done;
    }
}

std::thread_local! {
    /// Opening happens off the UI thread in this test ([`with_threads`]).
    static THREADS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Is opening off the UI thread turned on for this test ([`available`])?
pub(crate) fn threads_on() -> bool {
    THREADS.with(std::cell::Cell::get)
}

/// Run `f` with opening off the UI thread, as on the desktop.
pub(crate) fn with_threads<R>(f: impl FnOnce() -> R) -> R {
    THREADS.with(|t| t.set(true));
    let r = f();
    THREADS.with(|t| t.set(false));
    r
}

/// Whether the missing-fonts question is open once a frame has drawn the dialogs.
fn asks_fonts(app: &mut VectorcraftApp) -> bool {
    let ctx = app.ui_ctx.clone().expect("a window context");
    draw_dialogs(app, &ctx);
    open_dialogs(app).iter().any(|d| d.key.as_deref() == Some(crate::dialogs::missing_fonts::KIND))
}

/// Wait until every file being opened has been read, then open the files that may open now.
pub(crate) fn open_ready(app: &mut VectorcraftApp) {
    wait_read(app);
    poll(app);
}

/// Files picked together and read off the UI thread are read one at a time, the next once the one
/// before it has opened, so they open in the order picked (#11373).
#[test]
fn files_picked_together_are_read_and_opened_in_turn() {
    with_threads(|| {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        let bytes = vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false);
        app.services.read = Some(Box::new(move |_: &str| Ok(bytes.clone())));
        queue(&mut app, [("/art/first.vectorcraft".to_string(), None), ("/art/second.vectorcraft".to_string(), None)]);
        assert_eq!(app.opening.pending.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(), ["/art/first.vectorcraft"]);
        assert_eq!(app.opening.queued.len(), 1, "the second file waits while the first is read");
        open_ready(&mut app);
        assert_eq!(app.opening.pending.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(), ["/art/second.vectorcraft"]);
        open_ready(&mut app);
        let paths: Vec<Option<String>> = app.session.documents().iter().map(|d| d.path.clone()).collect();
        assert_eq!(paths, [Some("/art/first.vectorcraft".to_string()), Some("/art/second.vectorcraft".to_string())]);
    });
}

/// Continue in Background, chosen while one of the files picked together is read, holds for the
/// files that wait their turn: they are read in the status bar only, with no progress window.
#[test]
fn files_picked_together_stay_in_the_background_once_it_is_chosen() {
    with_threads(|| {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        let bytes = vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false);
        app.services.read = Some(Box::new(move |_: &str| Ok(bytes.clone())));
        let files = ["/art/first.vectorcraft", "/art/second.vectorcraft", "/art/third.vectorcraft"];
        queue(&mut app, files.map(|f| (f.to_string(), None)));
        assert!(any_shown(&app), "the first file shows in the progress window");
        assert_eq!(hide_all(&mut app)["hidden"], 3, "the file being read and the two that wait");
        open_ready(&mut app);
        assert_eq!(app.opening.pending.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(), ["/art/second.vectorcraft"]);
        assert!(!any_shown(&app), "the next file is read in the background too");
        open_ready(&mut app);
        assert!(!any_shown(&app));
        open_ready(&mut app);
        assert_eq!(app.session.documents().len(), 3);
    });
}

/// Cancel drops both the current read and the rest of the selection, including ready results.
#[test]
fn canceling_files_picked_together_discards_the_whole_batch() {
    with_threads(|| {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.services.read = Some(Box::new(|_: &str| Ok(bytes("Picked"))));
        queue(&mut app, ["/art/first.vectorcraft", "/art/second.vectorcraft"].map(|path| (path.into(), None)));
        wait_read(&mut app);
        assert_eq!(cancel_all(&mut app)["cancelled"], 2);
        poll(&mut app);
        assert!(app.session.documents().is_empty(), "neither the ready result nor the queued file opens");
        assert!(app.opening.pending.is_empty() && app.opening.queued.is_empty());
        assert_eq!(cancel_all(&mut app)["cancelled"], 0, "canceling again has nothing left to discard");
        queue(&mut app, [("/art/later.vectorcraft".into(), None)]);
        open_ready(&mut app);
        assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/later.vectorcraft"), "a fresh selection still opens");
    });
}

/// Text options deferred behind the previous file's progress must settle before another file
/// starts. A later read error keeps its own message and does not discard the remaining file.
#[test]
fn files_picked_together_wait_for_deferred_text_options() {
    for confirm in [false, true] {
        with_threads(|| {
            let drawing = bytes("First");
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
            app.services.read = Some(Box::new(move |path: &str| match path {
                "/art/notes.txt" => Ok(b"one two".to_vec()),
                "/art/bad.vectorcraft" => Err("read failed".into()),
                _ => Ok(drawing.clone()),
            }));
            let ctx = app.ui_ctx.clone().unwrap();
            queue(&mut app, ["/art/first.vectorcraft", "/art/notes.txt", "/art/bad.vectorcraft", "/art/last.vectorcraft"].map(|p| (p.into(), None)));
            age(&mut app);
            progress(&mut app, &ctx);
            progress(&mut app, &ctx);
            assert!(app.any_dialog_open() && !app.asking_dialog_open());
            open_ready(&mut app);
            assert_eq!(app.import_opens.len(), 1, "text options wait behind progress");
            assert_eq!(app.opening.queued.len(), 2, "later files wait for the deferred text options");
            assert!(crate::dialogs::confirm::open_message(&app).is_none());
            progress(&mut app, &ctx);
            crate::dialogs::host::pump(&mut app, &ctx);
            assert_eq!(dialog_keys(&app), [crate::dialogs::text_import::KIND]);
            let options = open_dialogs(&app).pop().unwrap().id;
            if confirm {
                crate::tests::picks::answer_dialog(&mut app, options, &[], true);
            } else {
                cancel_dialog(&mut app, options);
            }
            poll(&mut app);
            assert_eq!(app.session.documents().len(), 1 + usize::from(confirm), "only a confirmed text file opens");
            assert_eq!(crate::dialogs::confirm::open_message(&app), Some(("Can't open “bad.vectorcraft”.".into(), "read failed".into())));
            assert_eq!(app.opening.queued.len(), 1, "the failed read holds the last file");
            let message = open_dialogs(&app).pop().unwrap().id;
            cancel_dialog(&mut app, message);
            poll(&mut app);
            open_ready(&mut app);
            assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/last.vectorcraft"));
        });
    }
}

/// Deferred text options can interrupt opening progress even with two reads already started.
#[test]
fn deferred_text_options_supersede_progress_for_independent_reads() {
    for confirm in [false, true] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        let ctx = app.ui_ctx.clone().unwrap();
        start(&mut app, "/art/first.vectorcraft", bytes("First"));
        start(&mut app, "/art/second.vectorcraft", bytes("Second"));
        wait_read(&mut app);
        age(&mut app);
        progress(&mut app, &ctx);
        progress(&mut app, &ctx);
        assert!(app.any_dialog_open() && !app.asking_dialog_open());
        crate::io::open_bytes(&mut app, "/art/notes.txt", b"one two", Some("/art/notes.txt".into())).unwrap();
        assert_eq!(app.import_opens.len(), 1);
        poll(&mut app);
        assert_eq!(app.opening.pending.len(), 2, "the reads wait for text options");
        progress(&mut app, &ctx);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(dialog_keys(&app), [crate::dialogs::text_import::KIND], "text options supersede progress without hiding or canceling reads");
        let options = open_dialogs(&app).pop().unwrap().id;
        if confirm {
            crate::tests::picks::answer_dialog(&mut app, options, &[], true);
        } else {
            cancel_dialog(&mut app, options);
        }
        open_ready(&mut app);
        assert!(app.opening.pending.is_empty(), "both independent reads finish after the answer");
        assert_eq!(app.session.documents().len(), 2 + usize::from(confirm));
        assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/second.vectorcraft"));
    }
}

/// Missing Fonts also waits for the dialog slot while it blocks later ready reads.
#[test]
fn deferred_missing_fonts_supersede_progress_for_independent_reads() {
    let mut maker = VectorcraftApp::new(Session::new(), Services::default());
    maker.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    maker.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": "No Such Font Family"})).unwrap();
    let asks = vectorcraft_format::save(&maker.session.doc().unwrap().doc, false);
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    start(&mut app, "/art/asks.vectorcraft", asks);
    start(&mut app, "/art/second.vectorcraft", bytes("Second"));
    wait_read(&mut app);
    age(&mut app);
    progress(&mut app, &ctx);
    progress(&mut app, &ctx);
    assert!(app.any_dialog_open() && !app.asking_dialog_open());
    poll(&mut app);
    assert_eq!(app.opening.pending.len(), 1, "the second read waits for Missing Fonts");
    progress(&mut app, &ctx);
    crate::dialogs::host::pump(&mut app, &ctx);
    assert_eq!(dialog_keys(&app), [crate::dialogs::missing_fonts::KIND], "Missing Fonts supersedes progress");
    let question = open_dialogs(&app).pop().unwrap().id;
    assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, question)));
    poll(&mut app);
    assert_eq!(app.opening.pending.len(), 1, "the closed font question still waits for its answer to be consumed");
    for _ in 0..10 {
        if !ctx.has_requested_repaint() {
            break;
        }
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    }
    assert!(!ctx.has_requested_repaint(), "the context is idle before the answer is consumed");
    crate::dialogs::host::pump(&mut app, &ctx);
    assert!(ctx.has_requested_repaint(), "the released read gets a frame without further input");
    open_ready(&mut app);
    assert!(app.opening.pending.is_empty());
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/second.vectorcraft"));
}

/// Pending font entries for a plain or closed document cannot suppress a read's progress.
#[test]
fn stale_missing_font_entries_leave_opening_progress_visible() {
    for closed in [false, true] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        let ctx = app.ui_ctx.clone().unwrap();
        app.run("file.new", json!({"width": 120, "height": 80})).unwrap();
        let uid = app.session.doc().unwrap().uid;
        if closed {
            app.session.execute("file.close", &json!({})).unwrap();
        }
        app.ui.pending_fonts.push(uid);
        start(&mut app, "/art/next.vectorcraft", bytes("Next"));
        assert!(shown(&mut app).is_some(), "a stale entry does not hide progress");
        open_ready(&mut app);
        assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/next.vectorcraft"));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.ui.pending_fonts.is_empty(), "the stale entry is retired");
        assert!(dialog_keys(&app).is_empty(), "no font question was needed");
    }
}

fn install_importer(app: &mut VectorcraftApp, src: &str) {
    let wasm = wat::parse_str(src).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
}

/// A file for the importers below, in a folder of its own.
fn importer_file(tag: &str) -> (crate::tests_folder::Folder, String) {
    let dir = crate::tests_folder::Folder::new(&format!("ui-opening-{tag}"));
    let file = dir.file("a.tob", b"not json");
    (dir, file)
}

/// Open With off the UI thread: nothing opens until the importer has read the file with the
/// parameters it was given; then the document opens and joins Open Recent, and a failure is
/// reported in a dialog.
#[test]
fn open_with_runs_the_importer_off_the_ui_thread() {
    use vectorcraft_plugins::wat::{self as tpl, Given};
    let rect = r#"{"objects":[{"type":"path","path":{"subpaths":[{"closed":true,"anchors":[{"p":[10,20]},{"p":[110,20]},{"p":[110,70]},{"p":[10,70]}]}]}}]}"#;
    let (_dir, file) = importer_file("with");
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    install_importer(&mut app, &tpl::when_given(&tpl::importer("test.opening.with", r#"["tob"]"#, params), Given::Params, r#""density":7"#, rect));

    let open = |density: i64| json!({"importer": "plugin.test.opening.with", "path": file, "params": {"density": density}});
    let r = crate::io::open_with_on(&mut app, &open(7), true).unwrap();
    assert_eq!(r["background"], true, "{r}");
    assert!(app.session.documents().is_empty(), "nothing opens before the importer has read the file");
    assert!(app.ui.recent_files.is_empty());
    open_ready(&mut app);
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.ui.recent_files, std::slice::from_ref(&file));

    // Density 4 gives the file back, which isn't JSON.
    app.ui.recent_files.clear();
    crate::io::open_with_on(&mut app, &open(4), true).unwrap();
    open_ready(&mut app);
    assert_eq!(app.session.documents().len(), 1);
    assert!(!app.ui.status.is_empty(), "the failure reaches the status bar");
    assert!(crate::dialogs::confirm::open_message(&app).is_some(), "the failure is reported in a dialog");
    assert!(app.ui.recent_files.is_empty());
    app.run("plugin.remove", json!({"id": "test.opening.with"})).unwrap();
}

/// Import options that just closed still own their file until the callback consumes the answer.
/// Confirm opens its art first; Cancel and a failed read release the later file too.
#[test]
fn files_picked_together_wait_for_importer_option_answers() {
    use vectorcraft_plugins::wat as tpl;
    let rect = r#"{"objects":[{"type":"path","path":{"subpaths":[{"closed":true,"anchors":[{"p":[10,20]},{"p":[110,20]},{"p":[110,70]},{"p":[10,70]}]}]}}]}"#;
    for outcome in ["confirm", "cancel", "failure"] {
        let (_dir, file) = importer_file(&format!("pending-{outcome}"));
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        let ctx = app.ui_ctx.clone().unwrap();
        app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
        let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
        install_importer(&mut app, &tpl::returning(&tpl::importer("test.opening.waiting", r#"["tob"]"#, params), rect));
        crate::io::open_with_on(&mut app, &json!({"importer": "plugin.test.opening.waiting", "path": file}), false).unwrap();
        let later = vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false);
        queue(&mut app, [("later.vectorcraft".into(), Some(later))]);
        assert_eq!(app.opening.queued.len(), 1, "the later file waits for the live question");
        let options = open_dialogs(&app).pop().unwrap().id;
        if outcome == "failure" {
            std::fs::remove_file(&file).unwrap();
        }
        assert!(
            app.dialogs()
                .unwrap()
                .with(|host| { if outcome == "cancel" { host.cancel_by_id(&ctx, options) } else { host.confirm_by_id(&ctx, options) } })
        );
        poll(&mut app);
        assert_eq!(app.opening.queued.len(), 1, "the closed question still waits for its answer to be consumed");
        assert!(app.session.documents().is_empty());
        assert!(app.plugin_dialog.is_some());
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.plugin_dialog.is_none(), "the callback is retired, including when its read fails");
        if outcome == "failure" {
            poll(&mut app);
            assert_eq!(app.opening.queued.len(), 1, "the error holds the later file");
            assert!(crate::dialogs::confirm::open_message(&app).is_some_and(|(title, _)| title.contains("a.tob")));
            let message = open_dialogs(&app).pop().unwrap().id;
            cancel_dialog(&mut app, message);
        }
        poll(&mut app);
        assert!(app.opening.queued.is_empty());
        assert_eq!(app.session.documents().len(), 1 + usize::from(outcome == "confirm"));
        if outcome == "confirm" {
            assert!(!app.session.documents()[0].doc.layers[0].children().unwrap().is_empty(), "the imported artwork opens first");
        }
        assert!(app.session.doc().unwrap().doc.layers[0].children().unwrap().is_empty(), "the later drawing opens last");
        app.run("plugin.remove", json!({"id": "test.opening.waiting"})).unwrap();
    }
}

/// Cancel stops an importer that never returns, on the thread reading the file.
#[test]
fn cancel_stops_a_running_importer() {
    use vectorcraft_plugins::wat as tpl;
    let (_dir, file) = importer_file("cancel");
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    // The importer never returns: it must not run on the calling thread.
    crate::tests_background::threaded(&mut app);
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    install_importer(&mut app, &tpl::module(&tpl::importer("test.opening.spins", r#"["tob"]"#, "{}"), "(loop $l (br $l)) (i64.const 0)", "", 1));
    crate::io::open_with_on(&mut app, &json!({"importer": "plugin.test.opening.spins", "path": file}), true).unwrap();
    let done = std::mem::replace(&mut app.opening.pending[0].done, std::sync::mpsc::channel().1);
    assert_eq!(cancel_all(&mut app)["cancelled"], 1);
    let r = done.recv().unwrap();
    assert!(r.as_ref().err().is_some_and(|e| e.contains("cancelled")), "{:?}", r.err());
    assert!(app.session.documents().is_empty());
    app.run("plugin.remove", json!({"id": "test.opening.spins"})).unwrap();
}

/// #1694: a file that finishes opening while a dialog is up waits for it to close, so the
/// dialog's document stays the active one.
#[test]
fn a_file_ready_while_a_dialog_is_open_waits_for_it_to_close() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    let (first, before) = (app.session.doc().unwrap().uid, app.session.documents().len());
    let question = show_question(&mut app);
    start(&mut app, "/art/Second.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false));
    open_ready(&mut app);
    assert_eq!((app.session.documents().len(), app.session.doc().unwrap().uid), (before, first), "still the dialog's document");
    assert_eq!(app.opening.pending.len(), 1);
    close_shown(&mut app, question);
    poll(&mut app);
    assert!(app.opening.pending.is_empty());
    assert_eq!(app.session.documents().len(), before + 1);
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/Second.vectorcraft"));
}

/// A file that finishes opening while an object is being dragged waits for the drag to end, so
/// the drag is not canceled.
#[test]
fn a_file_ready_during_a_drag_waits_for_it_to_end() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let square = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    let view = vectorcraft_engine::ViewInfo::default();
    for (kind, x) in [(PointerKind::Down, 20.0), (PointerKind::Drag, 40.0), (PointerKind::Drag, 60.0)] {
        app.session.pointer(&PointerEvent::new(kind, x, 20.0), view).unwrap();
    }
    start(&mut app, "/art/Second.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false));
    open_ready(&mut app);
    assert!(app.session.documents().len() == 1 && app.session.in_interaction(), "the file waits for the drag");
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 60.0, 20.0), view).unwrap();
    poll(&mut app);
    assert_eq!(app.session.documents().len(), 2);
    let moved = app.session.documents()[0].doc.node(vectorcraft_doc::NodeId(square)).and_then(|n| n.geometric_bounds());
    assert_eq!(moved.map(|b| (b.x0, b.y0)), Some((50.0, 10.0)), "the drag was not canceled");
}

/// A file that finishes opening while the place cursor is being dragged, a drag the tool keeps
/// to itself, waits for the drag to end: the drag still places its file.
#[test]
fn a_file_ready_during_a_place_cursor_drag_waits_for_it_to_end() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::new(8, 8)).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    app.run("file.place.queue", json!({"files": [{"name": "a.png", "dataBase64": vectorcraft_format::base64_encode(&png)}]})).unwrap();
    let view = vectorcraft_engine::ViewInfo::default();
    for (kind, x) in [(PointerKind::Down, 20.0), (PointerKind::Drag, 60.0)] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, x, 20.0), view);
    }
    start(&mut app, "/art/Second.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false));
    open_ready(&mut app);
    assert!(app.session.documents().len() == 1 && app.session.tool_busy(), "the file waits for the drag");
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 60.0, 20.0), view);
    poll(&mut app);
    assert_eq!(app.session.documents().len(), 2);
    let first = &app.session.documents()[0].doc;
    let names: Vec<_> = first.layers.iter().flat_map(|l| l.children().into_iter().flatten()).filter_map(|n| n.name.clone()).collect();
    assert_eq!(names, ["a.png"], "the drag placed its file");
}

/// A file that finishes opening while a preview runs waits for the preview to end, so the
/// preview is not canceled: a slider's preview with the tool idle, a slider's preview while the
/// Dimension tool waits after its first point, and the Dimension tool's line following the
/// pointer after its second point.
#[test]
fn a_file_ready_during_a_preview_waits_for_it_to_end() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let view = vectorcraft_engine::ViewInfo::default();
    let click = |app: &mut VectorcraftApp, x: f64| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            crate::canvas::dispatch(app, &PointerEvent::new(kind, x, 20.0), view);
        }
    };
    for case in ["slider", "slider between clicks", "line"] {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.now_override = Some(0.0);
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        if case != "slider" {
            app.select_tool("dimension");
            click(&mut app, 20.0);
        }
        if case == "line" {
            click(&mut app, 80.0);
            crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Move, 50.0, 60.0), view);
        } else {
            app.session.begin_interaction("Preview").unwrap();
        }
        assert_eq!(app.session.tool_busy(), case != "slider", "{case}");
        start(&mut app, "/art/Second.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false));
        open_ready(&mut app);
        assert!(app.session.documents().len() == 1 && app.session.in_interaction(), "the file waits for the preview: {case}");
        age(&mut app);
        progress(&mut app, &ctx); // The first pass measures a new window.
        assert_eq!(progress(&mut app, &ctx), "", "the opening window would block the preview: {case}");
        assert!(!app.any_dialog_open(), "the preview must still receive input: {case}");
        if case == "line" {
            click(&mut app, 50.0);
        } else {
            app.session.cancel_interaction().unwrap();
        }
        poll(&mut app);
        assert_eq!(app.session.documents().len(), 2, "{case}");
    }
}

/// A file that finishes opening while a tool waits between its clicks with no preview open (the
/// Dimension tool after its first point, then after its second before the pointer moves) opens
/// without waiting for the next click, and the tool starts afresh in it, as when the user
/// switches documents.
#[test]
fn a_file_ready_between_a_tools_clicks_opens() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("dimension");
    let view = vectorcraft_engine::ViewInfo::default();
    let click = |app: &mut VectorcraftApp, x: f64| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            crate::canvas::dispatch(app, &PointerEvent::new(kind, x, 20.0), view);
        }
    };
    click(&mut app, 20.0);
    assert!(app.session.tool_busy() && !app.session.in_interaction(), "the first point waits for the second");
    start(&mut app, "/art/Second.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(400.0, 300.0), false));
    open_ready(&mut app);
    assert_eq!(app.session.documents().len(), 2, "the file opens after one click");
    assert!(!app.session.tool_busy(), "the tool starts afresh");
    click(&mut app, 20.0);
    click(&mut app, 80.0);
    assert!(app.session.tool_busy() && !app.session.in_interaction(), "the second point waits for the line's place");
    start(&mut app, "/art/Third.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false));
    open_ready(&mut app);
    assert_eq!(app.session.documents().len(), 3, "the file opens after two clicks");
    assert!(!app.session.tool_busy() && !app.session.in_interaction(), "the tool starts afresh");
    let second = &app.session.documents()[1].doc;
    assert!(second.layers.iter().all(|l| l.children().is_none_or(|c| c.is_empty())), "the unfinished dimension is not made");
}

#[test]
fn a_file_read_off_the_ui_thread_opens_as_one_read_at_once() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let mut d = vectorcraft_doc::Document::new(120.0, 80.0);
    d.title = "Poster".into();
    let bytes = vectorcraft_format::save(&d, false);
    let before = app.session.documents().len();
    let r = start(&mut app, "/art/Poster.vectorcraft", bytes);
    assert_eq!(r["background"], true);
    assert_eq!(app.ui.status, "Opening Poster.vectorcraft…");
    open_ready(&mut app);
    assert_eq!(app.session.documents().len(), before + 1);
    assert!(!app.ui.status.starts_with("Opening"), "{}", app.ui.status);
    let st = app.session.doc().unwrap();
    assert_eq!((st.path.as_deref(), st.doc.artboards[0].rect.width()), (Some("/art/Poster.vectorcraft"), 120.0));
    assert_eq!(app.ui.recent_files.first().map(String::as_str), Some("/art/Poster.vectorcraft"));
    // A file that can't be read: reported, nothing opened, not a recent file.
    start(&mut app, "/art/Broken.vectorcraft", b"{\"format\":\"vectorcraft\"".to_vec());
    open_ready(&mut app);
    assert_eq!(app.session.documents().len(), before + 1);
    assert!(app.ui.status.starts_with("Couldn't open Broken.vectorcraft"), "{}", app.ui.status);
    assert_ne!(app.ui.recent_files.first().map(String::as_str), Some("/art/Broken.vectorcraft"));
}

/// A file read off the UI thread opens as the document read at once. Its linked TIFF, BMP and JPEG
/// files are found beside it after its folder moved, a missing one shows its preview, a changed
/// one follows Update Links, and its Auto Size area type in two columns is fitted. Neither open
/// leaves a step to undo, and both ask the same question.
#[test]
fn a_file_read_off_the_ui_thread_has_its_links_and_type_as_one_read_at_once() {
    use craft_image_codecs::Format::{Bmp, Jpeg, Png, Tiff};
    let dir = crate::tests_folder::Folder::new("opening-links");
    let (before, after) = (dir.join("before"), dir.join("after"));
    std::fs::create_dir_all(&before).unwrap();
    let file = |folder: &std::path::Path, name: &str| folder.join(name).to_string_lossy().into_owned();
    let picture = |format: craft_image_codecs::Format, rgb: [u8; 3]| {
        let mut out = vec![];
        {
            let __dyn: image::DynamicImage = (image::RgbImage::from_pixel(60, 40, image::Rgb(rgb))).into();
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, format, &craft_image_codecs::EncodeOptions::default()).map(|__b| out.extend_from_slice(&__b))
        }
        .unwrap();
        out
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for (name, format) in [("a.tif", Tiff), ("b.bmp", Bmp), ("c.jpg", Jpeg), ("gone.png", Png), ("changed.png", Png)] {
        std::fs::write(file(&before, name), picture(format, [200, 40, 40])).unwrap();
        // The two opens compared below read the files at different times: with old file times, the
        // links of both keep the same times.
        crate::tests_folder::settle(file(&before, name));
        app.session.execute("file.place", &json!({"path": file(&before, name), "at": [200, 150]})).unwrap();
    }
    let area = json!({"width": 150, "height": 20, "fit": "autoHeight"});
    let t = app.session.execute("text.create", &json!({"x": 20, "y": 40, "text": "Type in two columns. ".repeat(12), "area": area})).unwrap();
    app.session.execute("text.areaOptions", &json!({"ids": [t["id"]], "columns": 2})).unwrap();
    app.session.execute("document.save", &json!({"path": file(&before, "poster.vectorcraft")})).unwrap();
    std::fs::remove_file(file(&before, "gone.png")).unwrap();
    let changed = file(&before, "changed.png");
    let stamp = std::fs::metadata(&changed).unwrap().modified().unwrap();
    std::fs::write(&changed, picture(Png, [40, 40, 200])).unwrap();
    // Link stamps use milliseconds: the new file is dated 2 s later.
    let later = std::fs::FileTimes::new().set_modified(stamp + std::time::Duration::from_secs(2));
    std::fs::OpenOptions::new().write(true).open(&changed).unwrap().set_times(later).unwrap();
    // The folder moves: the linked files are found beside the document.
    std::fs::rename(&before, &after).unwrap();
    let path = file(&after, "poster.vectorcraft");
    let bytes = std::fs::read(&path).unwrap();
    let asked = |app: &VectorcraftApp| open_dialogs(app).pop().map(|d| (d.key, d.fields));
    for update in ["askWhenModified", "automatically"] {
        app.session.prefs.update_links = update.into();
        let r = crate::io::open_bytes(&mut app, &path, &bytes, Some(path.clone())).unwrap();
        let rows = if update == "automatically" { &r["updatedLinks"] } else { &r["modifiedLinks"] };
        assert_eq!(rows[0]["name"], "changed.png", "{update}: {r}");
        let (at_once, question) = (app.session.doc().unwrap().doc.clone(), asked(&app));
        assert!(question.as_ref().and_then(|(_, f)| f.as_ref()).is_some_and(|f| f["missing"][0]["name"] == "gone.png"), "{update}: {question:?}");
        let open = open_dialogs(&app).pop().map(|d| d.id).expect("the links question is open");
        cancel_dialog(&mut app, open);
        start(&mut app, &path, bytes.clone());
        open_ready(&mut app);
        let st = app.session.doc().unwrap();
        let times = crate::tests_folder::link_times(&at_once);
        assert!(times.len() == 5 && times.iter().all(Option::is_some), "{update}: each link keeps its file's time: {times:?}");
        assert!(*st.doc == *at_once, "{update}: the same document");
        assert!(st.history.undo.is_empty() && !st.is_dirty(), "{update}");
        assert_eq!(asked(&app), question, "{update}");
    }
}

/// A file opened under automation roots is installed under them too: the open keeps the scope it
/// started in, not the desktop's access of the frame it finishes in.
#[test]
fn a_file_opened_under_automation_roots_finishes_under_them() {
    use vectorcraft_engine::file_access;
    let dir = crate::tests_folder::Folder::new("opening-scope");
    let roots = file_access::AutomationRoots::new(&[dir.as_path()], &[]).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    file_access::confine(roots.as_ref(), || {
        start(&mut app, "/art/Scoped.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(10.0, 10.0), false))
    });
    let scope = app.opening.pending[0].scope.clone();
    assert!(file_access::current().is_none(), "the desktop has no roots here");
    let (given, kept) = (roots.expect("roots for the folder"), scope.run(file_access::current).expect("the roots go with the open"));
    assert!(std::sync::Arc::ptr_eq(&given, &kept), "the open keeps the roots it started under");
}

/// A file asked for again while it is still being read is not read a second time (#3455).
#[test]
fn a_file_asked_for_again_while_it_is_read_opens_once() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let bytes = vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false);
    start(&mut app, "/art/Poster.vectorcraft", bytes);
    assert_eq!(crate::io::open_file(&mut app, "/art/Poster.vectorcraft", true).unwrap(), Value::Null);
    assert_eq!(app.opening.pending.len(), 1);
    open_ready(&mut app);
    assert_eq!(app.session.documents().len(), 1);
}

/// The steps the open documents have to undo.
fn undo_steps(app: &VectorcraftApp) -> Vec<usize> {
    app.session.documents().iter().map(|d| d.history.undo.len()).collect()
}

/// The file picked for File › New from Template… is read off the UI thread, with the progress window,
/// and then opens untitled, off the recent files and with nothing to undo. Until then, and when Cancel
/// drops it, the open documents stay as they were. File › Open of the same file opens it meanwhile as
/// a document of its own. A path that a caller gives opens before the reply.
#[test]
fn a_picked_template_is_read_off_the_ui_thread_and_opens_untitled() {
    const PATH: &str = "/art/Card.vectorcraft";
    with_threads(|| {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.now_override = Some(0.0);
        let card = bytes("Card");
        app.services.read = Some(Box::new(move |_: &str| Ok(card.clone())));
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        let (uid, before) = (app.session.doc().unwrap().uid, undo_steps(&app));
        let picker = crate::tests::picks::scripted(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let pick = |app: &mut VectorcraftApp| {
            crate::tests::picks::asks(app, "file.newFromTemplate");
            picker.answer(&[PATH]);
            crate::tests::picks::poll(app, &ctx);
        };

        pick(&mut app);
        assert_eq!(app.opening.pending.len(), 1, "the template is read on a job");
        assert_eq!(app.ui.status, "Opening Card.vectorcraft…");
        assert_eq!(shown(&mut app).unwrap().title, "Opening Card.vectorcraft…");
        assert_eq!(undo_steps(&app), before, "nothing opens until it is read");
        wait_read(&mut app);
        assert_eq!(app.run("file.cancelOpen", json!({})).unwrap()["cancelled"], 1);
        poll(&mut app);
        assert_eq!((app.session.doc().unwrap().uid, undo_steps(&app)), (uid, before.clone()), "Cancel opens nothing");

        pick(&mut app);
        open_ready(&mut app);
        let made = app.session.doc().unwrap();
        assert!(made.path.is_none() && made.title().starts_with("Untitled-"), "{}", made.title());
        assert_eq!(made.doc.artboards[0].rect.width(), 120.0);
        assert_eq!(undo_steps(&app), [before[0], 0]);
        assert!(app.ui.recent_files.is_empty(), "{:?}", app.ui.recent_files);

        pick(&mut app);
        crate::io::open_file(&mut app, PATH, true).unwrap();
        assert_eq!(app.opening.pending.len(), 2, "the file opens as itself too");
        open_ready(&mut app);
        let paths: Vec<Option<&str>> = app.session.documents().iter().map(|d| d.path.as_deref()).collect();
        assert_eq!(paths, [None, None, None, Some(PATH)]);
        assert_eq!(app.ui.recent_files, [PATH]);

        app.run("file.newFromTemplate", json!({"path": PATH})).unwrap();
        assert!(app.opening.pending.is_empty(), "a given path does not wait");
        assert_eq!(app.session.documents().len(), 5);
    });
}

/// An image file read before Color Settings change, opened or made a new document from, is taken in
/// again off the UI thread, once for each change made meanwhile, and then opens as at once with the
/// settings in force. Cancel meanwhile opens nothing and leaves the open document as it was.
#[test]
fn an_image_read_before_color_settings_change_is_converted_again_off_the_ui_thread() {
    if !crate::testing::in_own_process("opening::tests::an_image_read_before_color_settings_change_is_converted_again_off_the_ui_thread") {
        return;
    }
    const PATH: &str = "/art/Wide.png";
    let png = crate::placing::tests::wide_gamut_png();
    let images = |app: &VectorcraftApp| -> Vec<Vec<u8>> { app.session.doc().unwrap().doc.images.values().map(|i| i.bytes.to_vec()).collect() };
    with_threads(|| {
        for template in [false, true] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
            app.run("edit.colorSettings", json!({"rgb": vectorcraft_color::cms::SRGB, "rgbPolicy": "convert"})).unwrap();
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
            let (uid, before) = (app.session.doc().unwrap().uid, undo_steps(&app));
            let read = |app: &mut VectorcraftApp| if template { start_template(app, PATH, png.clone()) } else { start(app, PATH, png.clone()) };

            read(&mut app);
            for policy in ["off", "convert", "preserveEmbedded"] {
                wait_read(&mut app);
                app.run("edit.colorSettings", json!({"rgbPolicy": policy})).unwrap();
                poll(&mut app);
                assert_eq!(app.opening.pending.len(), 1, "{policy}, template: {template}: read again on a job");
                assert_eq!(app.ui.status, "Opening Wide.png…");
                assert_eq!((app.session.doc().unwrap().uid, undo_steps(&app)), (uid, before.clone()), "{policy}: nothing opens yet");
            }
            assert_eq!(app.run("file.cancelOpen", json!({})).unwrap()["cancelled"], 1);
            poll(&mut app);
            assert!(app.opening.pending.is_empty());
            assert_eq!((app.session.doc().unwrap().uid, undo_steps(&app)), (uid, before.clone()), "Cancel opens nothing");

            // Read as the file has it, then converted: its bytes tell which settings it opened with.
            read(&mut app);
            wait_read(&mut app);
            app.run("edit.colorSettings", json!({"rgbPolicy": "convert"})).unwrap();
            open_ready(&mut app);
            assert_eq!(app.opening.pending.len(), 1);
            open_ready(&mut app);
            assert!(app.opening.pending.is_empty(), "settings that stay leave nothing to do again");
            let mut at_once = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
            at_once.run("edit.colorSettings", json!({"rgbPolicy": "convert"})).unwrap();
            crate::io::open_document(&mut at_once, "Wide.png", &png, None, &Value::Null).unwrap();
            assert!(images(&app) == images(&at_once), "template: {template}: converted as at once");
            assert!(images(&app)[0] != png, "converted");
            assert_eq!(undo_steps(&app), [before[0], 0]);
            assert_eq!(app.session.doc().unwrap().title().starts_with("Untitled-"), template);
            assert_eq!(app.ui.recent_files.is_empty(), template, "a template stays off the recent files");
        }
    });
}

/// An image whose CMYK inks became RGB as it was read, opened or made a new document from, is decoded
/// again off the UI thread when the working CMYK space changed, and then opens as at once with the
/// settings in force. Cancel meanwhile opens nothing and leaves the open document as it was.
#[test]
fn an_image_whose_inks_became_rgb_is_decoded_again_off_the_ui_thread() {
    use vectorcraft_color::cms::{DEVICE_CMYK, GENERIC_CMYK};
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    if !crate::testing::in_own_process("opening::tests::an_image_whose_inks_became_rgb_is_decoded_again_off_the_ui_thread") {
        return;
    }
    const PATH: &str = "/art/Inks.tif";
    let data = [0u8, 128, 0, 200, 128].repeat(16);
    let image = Image { width: 4, height: 4, data: &data, photometric: Photometric::Separated, samples: 5, bits: 8, alpha: true };
    let tiff = write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).unwrap();
    let images = |app: &VectorcraftApp| -> Vec<Vec<u8>> { app.session.doc().unwrap().doc.images.values().map(|i| i.bytes.to_vec()).collect() };
    let at_once = |cmyk: &str| {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.run("edit.colorSettings", json!({"cmyk": cmyk})).unwrap();
        crate::io::open_document(&mut app, "Inks.tif", &tiff, None, &Value::Null).unwrap();
        images(&app)
    };
    let (generic, device) = (at_once(GENERIC_CMYK), at_once(DEVICE_CMYK));
    assert!(generic.len() == 1 && generic != device, "the two spaces give the inks other colors");
    with_threads(|| {
        for template in [false, true] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
            let (uid, before) = (app.session.doc().unwrap().uid, undo_steps(&app));
            let read_then_change = |app: &mut VectorcraftApp| {
                app.run("edit.colorSettings", json!({"cmyk": GENERIC_CMYK})).unwrap();
                if template {
                    start_template(app, PATH, tiff.clone())
                } else {
                    start(app, PATH, tiff.clone())
                };
                wait_read(app);
                app.run("edit.colorSettings", json!({"cmyk": DEVICE_CMYK})).unwrap();
                poll(app);
                assert_eq!(app.opening.pending.len(), 1, "template: {template}: decoded again on a job");
                assert_eq!(app.ui.status, "Opening Inks.tif…");
                assert_eq!((app.session.doc().unwrap().uid, undo_steps(app)), (uid, before.clone()), "nothing opens yet");
            };
            read_then_change(&mut app);
            assert_eq!(app.run("file.cancelOpen", json!({})).unwrap()["cancelled"], 1);
            poll(&mut app);
            assert!(app.opening.pending.is_empty());
            assert_eq!((app.session.doc().unwrap().uid, undo_steps(&app)), (uid, before.clone()), "Cancel opens nothing");

            read_then_change(&mut app);
            open_ready(&mut app);
            assert!(app.opening.pending.is_empty(), "settings that stay leave nothing to do again");
            assert!(images(&app) == device, "template: {template}: the colors of a read under the settings in force");
            assert_eq!(app.session.doc().unwrap().title().starts_with("Untitled-"), template);
        }
    });
}

/// A file sent back to a job opens in the frame after, also when the job ends before the frame that
/// sent it does, as each job here does.
#[test]
fn a_read_sent_back_to_a_job_waits_for_the_next_frame() {
    if !crate::testing::in_own_process("opening::tests::a_read_sent_back_to_a_job_waits_for_the_next_frame") {
        return;
    }
    with_threads(|| {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        crate::tests::background::with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
        app.run("edit.colorSettings", json!({"rgb": vectorcraft_color::cms::SRGB, "rgbPolicy": "convert"})).unwrap();
        start(&mut app, "/art/Wide.png", crate::placing::tests::wide_gamut_png());
        app.run("edit.colorSettings", json!({"rgbPolicy": "off"})).unwrap();
        poll(&mut app);
        assert_eq!(app.opening.pending.len(), 1, "converted again, and listed until the next frame");
        assert!(app.session.documents().is_empty());
        poll(&mut app);
        assert!(app.opening.pending.is_empty());
        assert_eq!(app.session.documents().len(), 1);
    });
}

/// A PDF read off the UI thread takes the Import PDF Text As preference: with Outlines its text opens as
/// outlines, with Editable as type.
#[test]
fn a_pdf_opened_off_the_ui_thread_takes_the_pdf_text_preference() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let font = format!("/Font << /F1 {} 0 R >>", first_extra(1));
    let page = PdfPage { resources: font, ..PdfPage::new(100.0, 100.0, "BT /F1 20 Tf 1 0 0 1 10 40 Tm (AB) Tj ET") };
    let bytes = pdf_with(&[page], &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"], None);
    let dir = crate::tests_folder::Folder::new("opening-pdf-text");
    let file = dir.file("one.pdf", &bytes);
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    let types = |app: &VectorcraftApp| {
        let mut n = 0;
        app.session.active().unwrap().doc.walk(|node| n += usize::from(matches!(node.kind, vectorcraft_doc::NodeKind::Text(_))));
        n
    };
    for (pref, want) in [("outlines", 0), ("text", 1)] {
        app.run("prefs.set", json!({"key": "pdfTextAs", "value": pref})).unwrap();
        crate::io::open_file(&mut app, &file, true).unwrap();
        assert_eq!(app.opening.pending.len(), 1, "read off the UI thread: {pref}");
        open_ready(&mut app);
        assert_eq!(types(&app), want, "{pref}");
        app.run("file.close", json!({})).unwrap();
        app.ui.pending_fonts.clear();
    }
}

/// A document asked for again while a dialog was open, closed meanwhile, opens again once the
/// dialog closes and asks about its fonts; a file read meanwhile waits for that question too, so
/// the dialog acts on its own document (#5369).
#[test]
fn a_queued_reopen_that_asks_holds_back_files_ready_to_open() {
    let dir = crate::tests_folder::Folder::new("opening-queued");
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    let (doc, other) = (dir.join("doc.vectorcraft"), dir.join("other.vectorcraft"));
    let (doc, other) = (doc.to_string_lossy().into_owned(), other.to_string_lossy().into_owned());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": "No Such Font Family"})).unwrap();
    app.run("document.save", json!({"path": doc})).unwrap();
    app.run("file.new", json!({})).unwrap();
    app.run("document.save", json!({"path": other})).unwrap();
    app.run("file.new", json!({})).unwrap();
    let question = show_question(&mut app);
    crate::io::open_reporting(&mut app, &doc).unwrap();
    crate::io::open_reporting(&mut app, &other).unwrap();
    assert_eq!(app.opening.activate.len(), 2);
    app.session.execute("file.close", &json!({"index": 1})).unwrap();
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    start(&mut app, "/art/Other.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false));
    // The other file is read; it waits for the dialog meanwhile.
    open_ready(&mut app);
    assert_eq!(app.opening.pending.len(), 1);
    close_shown(&mut app, question);
    poll(&mut app);
    assert!(asks_fonts(&mut app));
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some(&*doc), "the dialog's document stays active");
    assert_eq!(app.opening.activate.first().map(|(p, _)| p), Some(&other), "the later activation waits");
    assert_eq!(app.opening.pending.len(), 1, "the other file waits");
}

/// Of two files read off the UI thread and ready in the same frame, the first that opens and asks
/// about its fonts holds back the second, so the question acts on its own document (#5369).
#[test]
fn a_file_that_opens_and_asks_holds_back_the_next_one_ready() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": "No Such Font Family"})).unwrap();
    let asks = vectorcraft_format::save(&app.session.doc().unwrap().doc, false);
    app.session.execute("file.close", &json!({})).unwrap();
    let question = show_question(&mut app);
    start(&mut app, "/art/Asks.vectorcraft", asks);
    start(&mut app, "/art/Plain.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false));
    // Both files are read; they wait for the dialog meanwhile.
    open_ready(&mut app);
    assert_eq!(app.opening.pending.len(), 2);
    close_shown(&mut app, question);
    poll(&mut app);
    assert!(asks_fonts(&mut app));
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/Asks.vectorcraft"), "the dialog's document stays active");
    assert_eq!(app.opening.pending.len(), 1, "the next file waits");
}

/// Makes every file being read old enough for its window.
fn age(app: &mut VectorcraftApp) {
    for p in &mut app.opening.pending {
        p.started -= 2.0 * crate::export_progress::DELAY;
    }
}

/// Draws the progress window → the texts it drew.
fn progress(app: &mut VectorcraftApp, ctx: &egui::Context) -> String {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::export_progress::show(app, ui));
    out.textures_delta.clear();
    let mut texts = String::new();
    for (t, _) in crate::tests_labels::text_shapes(&out) {
        texts.push_str(t.galley.text());
        texts.push('\n');
    }
    texts
}

/// A document's bytes, `title` naming it.
fn bytes(title: &str) -> Vec<u8> {
    let mut d = vectorcraft_doc::Document::new(120.0, 80.0);
    d.title = title.into();
    vectorcraft_format::save(&d, false)
}

/// #5930: a file that takes a while to open shows a progress window with its name and a moving
/// bar, after [`crate::export_progress::DELAY`] so a quick open doesn't flash it; a second file
/// says it waits.
#[test]
fn a_file_that_takes_a_while_to_open_shows_a_progress_window() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    // The app's clock stands still: a read is only old enough for its window after `age`.
    app.now_override = Some(0.0);
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    assert_eq!(progress(&mut app, &ctx), "", "nothing opening");
    start(&mut app, "/art/Big.vectorcraft", bytes("Big"));
    assert_eq!(progress(&mut app, &ctx), "", "not at once");
    age(&mut app);
    progress(&mut app, &ctx); // a new window measures itself unseen first
    for _ in 0..6 {
        let texts = progress(&mut app, &ctx);
        for want in ["Opening Big.vectorcraft…", "Reading the file…", "Cancel", "Continue in Background"] {
            assert!(texts.contains(want), "{want} in {texts}");
        }
        assert!(!texts.contains("waiting"), "{texts}");
        assert!(app.any_dialog_open(), "progress remains modal for input");
    }
    // A read that waits for the installed fonts says so.
    wait_read(&mut app);
    app.opening.pending[0].pages.fonts.store(true, Ordering::Release);
    let texts = progress(&mut app, &ctx);
    assert!(texts.contains("Loading fonts…") && !texts.contains("Reading the file…"), "{texts}");
    start(&mut app, "/art/Next.vectorcraft", bytes("Next"));
    let texts = progress(&mut app, &ctx);
    assert!(texts.contains("Opening Big.vectorcraft…") && texts.contains("waiting"), "{texts}");
    // Continue in Background: the window closes, the files still open.
    let before = app.session.documents().len();
    assert!(crate::menus::enabled(&app, "file.openInBackground"));
    assert_eq!(app.run("file.openInBackground", json!({})).unwrap()["hidden"], 2);
    assert_eq!(progress(&mut app, &ctx), "");
    assert!(!crate::menus::enabled(&app, "file.openInBackground"));
    assert!(long_operation_busy(&app), "the status bar still shows them");
    open_ready(&mut app);
    assert_eq!(app.session.documents().len(), before + 2);
}

/// The window of a file being opened draws its title, step, page count and queue in the interface
/// language, with the file's name as it is.
#[test]
fn the_opening_window_is_drawn_in_the_interface_language() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    for code in ["zh-hans", "zh-hant"] {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.now_override = Some(0.0);
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        let pages: Vec<PdfPage> = (0..2).map(|_| PdfPage::new(100.0, 80.0, "0 0 1 rg 10 10 20 20 re f")).collect();
        start(&mut app, "/art/Pages.pdf", pdf(&pages, None));
        wait_read(&mut app);
        start(&mut app, "/art/Next.vectorcraft", bytes("Next"));
        age(&mut app);
        let texts = crate::i18n::in_language(crate::i18n::tests::lang(code), || {
            progress(&mut app, &ctx); // a new window measures itself unseen first
            progress(&mut app, &ctx)
        });
        assert!(texts.contains("Pages.pdf"), "{code}: {texts}");
        for english in ["Opening", "Reading", "Page 2", "waiting"] {
            assert!(!texts.contains(english), "{code}: {english} in {texts}");
        }
        open_ready(&mut app);
    }
}

/// The titles of a file being opened and a drawing being converted keep the file's name, also one
/// that reads like a message with a translation of its own.
#[test]
fn opening_and_converting_titles_keep_the_file_name() {
    let zh = crate::i18n::tests::lang("zh-hans");
    let name = "not found";
    assert_ne!(crate::i18n::message(zh, name), name, "the name reads like a translated message");
    for title in [format!("Opening {name}"), format!("Converting {name}")] {
        let shown = crate::i18n::message(zh, &title);
        assert!(shown != title && shown.contains(name), "{shown}");
    }
}

/// A PDF of several pages counts its pages in the progress window as the thread reads them; a
/// file that reports no pages keeps the moving bar without a count.
#[test]
fn a_pdf_being_opened_counts_its_pages_in_the_progress_window() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.now_override = Some(0.0);
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    let pages: Vec<PdfPage> = (0..4).map(|n| PdfPage::new(100.0, 80.0, &format!("0 0 1 rg {} 10 20 20 re f", 10 * n))).collect();
    start(&mut app, "/art/Pages.pdf", pdf(&pages, None));
    // The file has been read; its result waits for the next poll, so the window still shows it.
    wait_read(&mut app);
    assert_eq!(app.opening.pending[0].pages.step().map(|s| (s.done, s.total)), Some((4, 4)), "the report after the last page");
    age(&mut app);
    progress(&mut app, &ctx); // a new window measures itself unseen first
    let texts = progress(&mut app, &ctx);
    assert!(texts.contains("Opening Pages.pdf…") && texts.contains("Page 4 of 4"), "{texts}");
    // The steps of a second reading: the bar goes on from the last page of the first one.
    let report = PageCount::sink(&app.opening.pending[0].pages);
    report(3, 4, vectorcraft_pdf::PAGE_STEP);
    assert_eq!(shown(&mut app).and_then(|s| s.fraction), Some(0.75));
    for (done, fraction, line) in
        [(12, 0.75, "Second reading: page 1 of 4"), (14, 0.875, "Second reading: page 3 of 4"), (16, 1.0, "Second reading: page 4 of 4")]
    {
        report(done, 16, vectorcraft_pdf::PAGE_AGAIN_STEP);
        assert_eq!(shown(&mut app).and_then(|s| s.fraction), Some(fraction));
        let texts = progress(&mut app, &ctx);
        assert!(texts.contains(line), "{line}: {texts}");
    }
    open_ready(&mut app);
    assert_eq!(app.session.doc().unwrap().doc.artboards.len(), 4);
    start(&mut app, "/art/Big.vectorcraft", bytes("Big"));
    wait_read(&mut app);
    assert!(app.opening.pending[0].pages.step().is_none(), "a VectorCraft document reports no pages");
    age(&mut app);
    progress(&mut app, &ctx);
    let texts = progress(&mut app, &ctx);
    assert!(texts.contains("Opening Big.vectorcraft…") && !texts.contains("Page "), "{texts}");
    open_ready(&mut app);
}

/// The page count of a PDF being opened is announced through a polite live region in the frame
/// that first shows it. Later repaints with the same count stay quiet, and the next PDF announces
/// its count even when the window title and count match the previous PDF's.
#[test]
fn a_pdf_page_count_is_announced_once_while_it_opens() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.now_override = Some(0.0);
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    app.adopt_context(&ctx);
    let pages: Vec<PdfPage> = (0..3).map(|n| PdfPage::new(100.0, 80.0, &format!("0 0 1 rg {} 10 20 20 re f", 10 * n))).collect();
    start(&mut app, "/art/Pages.pdf", pdf(&pages, None));
    wait_read(&mut app);
    age(&mut app);
    // Whether the frame at `time` seconds carries the count in a polite status node.
    let announces = |app: &mut VectorcraftApp, time: f64| {
        let raw = egui::RawInput { time: Some(time), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| crate::export_progress::show(app, ui));
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        nodes.iter().any(|(_, node)| {
            node.role() == egui::accesskit::Role::Status
                && node.live() == Some(egui::accesskit::Live::Polite)
                && node.label().is_some_and(|text| text.contains("Page 3 of 3"))
        })
    };
    let first = announces(&mut app, 0.0) | announces(&mut app, 0.05);
    assert!(first, "the count is announced when the window shows it");
    assert!(!announces(&mut app, 0.5) && !announces(&mut app, 0.6), "an unchanged count is not announced on later repaints");
    open_ready(&mut app);

    app.now_override = Some(0.6);
    start(&mut app, "/other/Pages.pdf", pdf(&pages, None));
    wait_read(&mut app);
    age(&mut app);
    let second = announces(&mut app, 0.65) | announces(&mut app, 0.7);
    assert!(second, "the next PDF announces the same count again");
    open_ready(&mut app);
}

#[test]
fn a_file_ready_while_progress_is_visible_opens_without_hiding_progress() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.now_override = Some(0.0);
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    start(&mut app, "/art/Big.vectorcraft", bytes("Big"));
    age(&mut app);
    progress(&mut app, &ctx);
    assert!(progress(&mut app, &ctx).contains("Opening Big.vectorcraft"));
    assert!(app.any_dialog_open());

    open_ready(&mut app);
    assert!(app.opening.pending.is_empty());
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/Big.vectorcraft"));
    assert_eq!(progress(&mut app, &ctx), "", "completion closes progress");
}

/// #5930: the progress window's Cancel (`file.cancelOpen`): the file doesn't open, even once it
/// has been read, and the status bar no longer says it is opening.
#[test]
fn cancelling_an_open_opens_nothing() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    assert!(!crate::menus::enabled(&app, "file.cancelOpen"));
    let before = app.session.documents().len();
    start(&mut app, "/art/Big.vectorcraft", bytes("Big"));
    assert!(crate::menus::enabled(&app, "file.cancelOpen"));
    // The file has been read and its result waits for the next frame when Cancel is pressed.
    wait_read(&mut app);
    assert_eq!(app.run("file.cancelOpen", json!({})).unwrap()["cancelled"], 1);
    assert!(app.opening.pending.is_empty() && !long_operation_busy(&app));
    assert!(!app.ui.status.starts_with("Opening"), "{}", app.ui.status);
    poll(&mut app);
    assert_eq!(app.session.documents().len(), before);
    assert_ne!(app.ui.recent_files.first().map(String::as_str), Some("/art/Big.vectorcraft"));
}

/// A file opened while a panel shows in its icon column's flyout opens while the flyout stays open: the flyout asks
/// nothing, so the status bar does not stay at "Opening" (#11312).
#[test]
fn a_file_opened_while_a_panel_shows_in_its_flyout_opens() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    let ctx = app.ui_ctx.clone().expect("a window");
    let mut time = 0.0;
    let mut frame = move |app: &mut VectorcraftApp| {
        time += 0.05;
        crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), ..Default::default() });
    };
    frame(&mut app);
    app.run("window.panel.dock", json!({"panel": "imageTrace", "onto": "gradient"})).unwrap();
    for _ in 0..3 {
        frame(&mut app);
    }
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the panel shows in its icon column's flyout");
    let before = app.session.documents().len();
    start(&mut app, "/art/Second.vectorcraft", bytes("Second"));
    wait_read(&mut app);
    frame(&mut app);
    assert!(app.opening.pending.is_empty(), "the file was opened");
    assert_eq!(app.session.documents().len(), before + 1);
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/Second.vectorcraft"));
    assert!(!app.ui.status.starts_with("Opening"), "{}", app.ui.status);
}

/// A window with a document and the Image Trace panel showing in its icon column's flyout ([`panel_in_flyout`]) → the
/// app and a runner of whole app frames.
pub(crate) fn with_panel_in_flyout() -> (VectorcraftApp, impl FnMut(&mut VectorcraftApp)) {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    panel_in_flyout(app)
}

/// `app` in a window (the one it has, or a new one) with the Image Trace panel showing in its icon column's flyout → the
/// app and a runner of whole app frames.
pub(crate) fn panel_in_flyout(app: VectorcraftApp) -> (VectorcraftApp, impl FnMut(&mut VectorcraftApp)) {
    let mut app = if app.ui_ctx.is_some() { app } else { crate::testing::windowed(app) };
    let ctx = app.ui_ctx.clone().expect("a window");
    let mut time = 0.0;
    let mut frame = move |app: &mut VectorcraftApp| {
        time += 0.05;
        crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), ..Default::default() });
    };
    frame(&mut app);
    app.run("window.panel.dock", json!({"panel": "imageTrace", "onto": "gradient"})).unwrap();
    for _ in 0..3 {
        frame(&mut app);
    }
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the panel shows in its icon column's flyout");
    assert_only_the_flyout(&app);
    (app, frame)
}

/// The flyout is open as a popup layer, and nothing else that takes the keys is.
pub(crate) fn assert_only_the_flyout(app: &VectorcraftApp) {
    assert!(app.any_dialog_open(), "the flyout is open as a popup");
    assert!(!app.dialog_has_keys(), "no modal dialog or other popup is open");
}

/// The keys of the open dialogs.
fn dialog_keys(app: &VectorcraftApp) -> Vec<String> {
    open_dialogs(app).into_iter().filter_map(|d| d.key).collect()
}

/// A document that opens while a panel shows in its icon column's flyout and uses a font that isn't available asks
/// about it at once. A file read after it waits for that answer, not for the flyout to close, and opens once it is
/// given (#11411: the next file stayed at "Opening" with no dialog shown).
#[test]
fn a_document_opened_while_a_panel_shows_in_its_flyout_asks_about_its_fonts() {
    let mut maker = VectorcraftApp::new(Session::new(), Services::default());
    maker.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    maker.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": "No Such Font Family"})).unwrap();
    let asks = vectorcraft_format::save(&maker.session.doc().unwrap().doc, false);
    let (mut app, mut frame) = with_panel_in_flyout();
    start(&mut app, "/art/Asks.vectorcraft", asks);
    wait_read(&mut app);
    frame(&mut app);
    frame(&mut app);
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/Asks.vectorcraft"));
    assert_eq!(dialog_keys(&app), [crate::dialogs::missing_fonts::KIND], "the Missing Fonts dialog asks");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");

    start(&mut app, "/art/Second.vectorcraft", bytes("Second"));
    wait_read(&mut app);
    frame(&mut app);
    assert_eq!(app.opening.pending.len(), 1, "the next file waits for the question");
    let question = open_dialogs(&app).pop().expect("the Missing Fonts dialog").id;
    cancel_dialog(&mut app, question);
    frame(&mut app);
    frame(&mut app);
    assert!(app.opening.pending.is_empty(), "the next file opened once the question was answered");
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/art/Second.vectorcraft"));
}

/// A text file File › Open opens while a panel shows in its icon column's flyout asks for its Text Import Options at
/// once. One opened while a question is open waits for the question, asks once it is answered while the flyout still
/// shows, and opens on OK.
#[test]
fn a_text_file_opened_while_a_panel_shows_in_its_flyout_asks_for_its_options() {
    let (mut app, mut frame) = with_panel_in_flyout();
    let ctx = app.ui_ctx.clone().expect("a window");
    let before = app.session.documents().len();
    let open = |app: &mut VectorcraftApp| crate::io::open_bytes(app, "/art/notes.txt", b"one two", Some("/art/notes.txt".into())).unwrap();
    open(&mut app);
    assert_eq!(dialog_keys(&app), [crate::dialogs::text_import::KIND], "Text Import Options asks at once");
    assert!(app.import_opens.is_empty(), "the file does not wait");
    assert_eq!(app.session.documents().len(), before, "nothing opens before the answer");
    let options = open_dialogs(&app).pop().expect("Text Import Options").id;
    cancel_dialog(&mut app, options);
    frame(&mut app);
    assert_only_the_flyout(&app);

    let question = show_question(&mut app);
    frame(&mut app);
    open(&mut app);
    assert_eq!(app.import_opens.len(), 1, "the file waits for the question");
    assert!(app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, question)), "the question closed");
    frame(&mut app);
    frame(&mut app);
    assert_eq!(dialog_keys(&app), [crate::dialogs::text_import::KIND], "Text Import Options asks once the question is answered");
    assert!(app.import_opens.is_empty());
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
    let options = open_dialogs(&app).pop().expect("Text Import Options").id;
    crate::tests::picks::answer_dialog(&mut app, options, &[], true);
    frame(&mut app);
    assert_eq!(app.session.documents().len(), before + 1, "OK opens the text file");
    let mut texts = Vec::new();
    app.session.doc().unwrap().doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            texts.push(t.plain_text());
        }
    });
    assert_eq!(texts, ["one two"], "the new document holds the file's text");
}
