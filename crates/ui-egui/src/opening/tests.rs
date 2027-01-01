use vectorcraft_engine::Session;

use super::*;
use crate::Services;
use crate::tests::picks::{cancel_dialog, open_dialogs, show_question};

include!("../tests/support/opening/tests.rs");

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

/// The job keeps a shared buffer with little spare room and trims excess capacity regardless of
/// who holds the buffer.
#[test]
fn a_read_trims_excess_capacity_even_if_the_buffer_is_shared() {
    let compact = Arc::new(b"<svg/>".to_vec());
    assert!(Arc::ptr_eq(&trimmed(Arc::clone(&compact)), &compact));

    let mut bytes = Vec::with_capacity(4096);
    bytes.extend_from_slice(b"<svg/>");
    let roomy = Arc::new(bytes);
    let shared = trimmed(Arc::clone(&roomy));
    assert_eq!(shared.as_slice(), roomy.as_slice());
    assert_eq!(shared.capacity(), shared.len());
    let alone = trimmed(roomy);
    assert_eq!(alone.as_slice(), b"<svg/>");
    assert_eq!(alone.capacity(), alone.len());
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

/// A request of automation opens its files while the notice about an update is open. A person's reads and picks
/// wait until the notice closes, including files the person picks for a request.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn only_a_requests_files_open_behind_the_update_notice() {
    use crate::file_asks::as_automated;
    let paths = |app: &VectorcraftApp| app.session.documents().iter().filter_map(|d| d.path.clone()).collect::<Vec<_>>();
    with_threads(|| {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.services.read = Some(Box::new(|_: &str| Ok(bytes("Picked"))));
        crate::updates_ui::show_prompt_for_test(&app);
        as_automated(&mut app, true, |app| {
            queue(app, ["/art/first.vectorcraft", "/art/second.vectorcraft"].map(|path| (path.into(), None)));
            start(app, "/art/person.vectorcraft", bytes("Person"));
        });
        app.with_request_origin(|app| start(app, "/art/third.vectorcraft", bytes("Third"))).unwrap();
        open_ready(&mut app);
        assert_eq!(paths(&app), ["/art/third.vectorcraft"]);
        assert_eq!(app.opening.queued.len(), 2);

        crate::updates_ui::close_dialogs_for_test(&mut app);
        poll(&mut app);
        assert_eq!(paths(&app), ["/art/third.vectorcraft", "/art/person.vectorcraft"]);
        open_ready(&mut app);
        assert_eq!(paths(&app)[2..], ["/art/first.vectorcraft"]);
        open_ready(&mut app);
        assert_eq!(paths(&app)[2..], ["/art/first.vectorcraft", "/art/second.vectorcraft"]);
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

/// An app that reads files from the disk.
fn reading_app() -> VectorcraftApp {
    let read = |p: &str| std::fs::read(p).map_err(|e| e.to_string());
    VectorcraftApp::new(Session::new(), Services { read: Some(Box::new(read)), ..Services::default() })
}

/// A file asked for with parameters for its importer while it is being read without them opens as another document, as
/// it does once the first one is open. Parameters without a value ask for the same document.
#[test]
fn a_file_asked_for_with_importer_params_while_it_is_read_opens_beside_it() {
    use vectorcraft_plugins::wat::{self as tpl, Given};
    let art = |x: i64| {
        let anchors = json!([{"p": [x, 20]}, {"p": [110, 20]}, {"p": [110, 70]}]);
        json!({"objects": [{"type": "path", "path": {"subpaths": [{"closed": true, "anchors": anchors}]}}]}).to_string()
    };
    let (_dir, file) = importer_file("params-meanwhile");
    let mut app = reading_app();
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    let manifest = tpl::importer("test.opening.meanwhile", r#"["tob"]"#, params);
    install_importer(&mut app, &tpl::when_given_else(&manifest, Given::Params, r#""density":7"#, &art(60), &art(10)));

    assert_eq!(crate::io::open_file(&mut app, &file, true).unwrap()["background"], true);
    assert_eq!(app.run("file.open", json!({"path": file, "params": {}})).unwrap(), Value::Null);
    assert_eq!(app.opening.pending.len(), 1, "the file is read once for the same document");
    app.run("file.open", json!({"path": file, "params": {"density": 7}})).unwrap();
    open_ready(&mut app);
    let width = |st: &vectorcraft_engine::DocState| st.doc.layers.iter().find_map(|layer| layer.geometric_bounds()).map(|b| b.width());
    let widths = |app: &VectorcraftApp| {
        let mut opened: Vec<_> = app.session.documents().iter().filter_map(width).collect();
        opened.sort_by(f64::total_cmp);
        opened
    };
    assert_eq!(widths(&app), [50.0, 100.0]);

    // The other way round, the file is read for the request without parameters too, and read again when it changes.
    app.run("file.closeAll", json!({})).unwrap();
    assert!(app.session.documents().is_empty());
    let import = json!({"importer": "plugin.test.opening.meanwhile", "path": file, "params": {"density": 7}});
    assert_eq!(crate::io::open_with_on(&mut app, &import, true).unwrap()["background"], true);
    for reads in [2, 2] {
        assert_eq!(crate::io::open_file(&mut app, &file, true).unwrap()["background"], true);
        assert_eq!(app.opening.pending.len(), reads, "the import and one read of the file");
        let longer = [std::fs::read(&file).unwrap(), b" ".to_vec()].concat();
        std::fs::write(&file, longer).unwrap();
    }
    open_ready(&mut app);
    assert_eq!(widths(&app), [50.0, 100.0]);
    app.run("plugin.remove", json!({"id": "test.opening.meanwhile"})).unwrap();
}

/// A file that another program replaces while it is being read opens once, as it is when it is asked for again, also by
/// another path to it. When the new file can't be read, is no whole document, or is gone, the document from before opens.
#[test]
fn a_file_replaced_while_it_is_read_opens_as_it_is_now() {
    const BEFORE: &str = "The poster from before";
    const NEW: &str = "The new poster";
    #[cfg(unix)]
    const SAME_SIZE: &str = "The poster from beyond";
    for (change, way, title) in [
        ("replaced", "", NEW),
        ("replaced", "sub/../", NEW),
        #[cfg(unix)]
        ("replaced with the same size and time", "", SAME_SIZE),
        ("replaced and in use", "", BEFORE),
        ("replaced by a part of it", "", BEFORE),
        ("removed", "", BEFORE),
    ] {
        let reads_new = matches!(change, "replaced" | "replaced with the same size and time" | "replaced by a part of it");
        let dir = crate::tests_folder::Folder::new("ui-opening-replaced-meanwhile");
        std::fs::create_dir(dir.join("sub")).unwrap();
        let file = dir.file("Poster.vectorcraft", &bytes(BEFORE));
        #[cfg(unix)]
        if title == SAME_SIZE {
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
        }
        let again = dir.join(format!("{way}Poster.vectorcraft")).to_string_lossy().into_owned();
        let mut app = reading_app();
        assert_eq!(crate::io::open_file(&mut app, &file, true).unwrap()["background"], true);
        match change {
            "removed" => std::fs::remove_file(&file).unwrap(),
            "replaced by a part of it" => std::fs::write(&file, &bytes(NEW)[..20]).unwrap(),
            #[cfg(unix)]
            "replaced with the same size and time" => {
                let before = std::fs::metadata(&file).unwrap();
                let replacement = dir.file("Replacement.vectorcraft", &bytes(SAME_SIZE));
                let replacement = std::fs::File::options().write(true).open(&replacement).unwrap();
                assert_eq!(replacement.metadata().unwrap().len(), before.len());
                replacement.set_modified(before.modified().unwrap()).unwrap();
                std::fs::rename(dir.join("Replacement.vectorcraft"), &file).unwrap();
                assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), before.modified().unwrap());
            }
            _ => std::fs::write(&file, bytes(NEW)).unwrap(),
        }
        if change == "replaced and in use" {
            app.services.read = Some(Box::new(|_: &str| Err("the file is in use".into())));
        }
        let asked = crate::io::open_file(&mut app, &again, true);
        match change {
            "removed" => assert_eq!(asked.unwrap(), Value::Null),
            _ if reads_new => assert_eq!(asked.unwrap()["background"], true, "{change}"),
            _ => assert!(asked.as_ref().is_err_and(|e| e.contains("the file is in use")), "{asked:?}"),
        }
        assert_eq!(app.opening.pending.len(), 1, "{change}: the file is read once");
        if reads_new {
            assert_eq!(crate::io::open_file(&mut app, &file, true).unwrap(), Value::Null, "the new file is being read");
        }
        open_ready(&mut app);
        if change == "replaced by a part of it" {
            assert!(app.ui.status.starts_with("Couldn't open Poster.vectorcraft: "), "{}", app.ui.status);
            open_ready(&mut app);
        }
        let opened: Vec<_> = app.session.documents().iter().map(|st| (st.doc.title.clone(), st.path.clone())).collect();
        assert_eq!(opened, [(title.to_string(), Some(again))], "{change}");
    }
}

/// A replacement read keeps the preceding read and cancels the oldest one.
#[test]
fn repeated_replacement_reads_keep_one_fallback() {
    let dir = crate::tests_folder::Folder::new("ui-opening-replaced-twice");
    let file = dir.file("Poster.vectorcraft", &bytes("Old"));
    let mut app = reading_app();
    let mut read = || {
        assert_eq!(crate::io::open_file(&mut app, &file, true).unwrap()["background"], true);
        assert_eq!(app.opening.pending.len(), 1);
        app.opening.pending[0].token.clone()
    };
    let oldest = read();
    std::fs::write(&file, bytes("The intermediate poster")).unwrap();
    let previous = read();
    assert!(!oldest.is_cancelled(), "the first replacement keeps its predecessor");
    std::fs::write(&file, bytes("The latest version of the poster")).unwrap();
    read();

    assert!(oldest.is_cancelled(), "the oldest read has stopped");
    assert!(!previous.is_cancelled(), "the previous read can still finish");
    let fallback = &app.opening.pending[0].replaces;
    assert_eq!(fallback.pending.len(), 1);
    assert!(fallback.pending[0].replaces.pending.is_empty());
}

/// A file that is asked for again by another path, and can't be opened by that path once it is decoded, opens as it was
/// before, from the first path.
#[cfg(unix)]
#[test]
fn a_replacement_read_that_cannot_open_leaves_the_previous_read() {
    use vectorcraft_engine::file_access::{self, AutomationRoots};

    let dir = crate::tests_folder::Folder::new("opening-replacement-path");
    let sub = dir.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let file = dir.file("Poster.vectorcraft", &bytes("Original poster"));
    let again = dir.join("sub/../Poster.vectorcraft").to_string_lossy().into_owned();
    let roots = AutomationRoots::new(&[dir.as_path()], &[]).unwrap();
    let mut app = reading_app();
    file_access::confine(roots.as_ref(), || {
        assert_eq!(crate::io::open_file(&mut app, &file, true).unwrap()["background"], true);
        wait_read(&mut app);
        std::fs::write(&file, bytes("Replacement poster with a longer title")).unwrap();
        assert_eq!(crate::io::open_file(&mut app, &again, true).unwrap()["background"], true);
        assert_eq!(app.opening.pending.iter().map(|p| &p.path).collect::<Vec<_>>(), [&again]);
        wait_read(&mut app);
        std::fs::remove_dir(&sub).unwrap();
        assert!(file_access::check_read(&again).is_err());
    });

    poll(&mut app);
    assert!(app.ui.status.contains("parent traversal below a folder that doesn't exist"), "{}", app.ui.status);
    assert!(app.session.documents().is_empty());
    open_ready(&mut app);
    let opened = app.session.doc().unwrap();
    assert_eq!((opened.doc.title.as_str(), opened.path.as_deref()), ("Original poster", Some(file.as_str())));
}

/// `app.open` of a file that changed while it is read replies with what the new read gives: the document, or the error,
/// after which the document from before opens.
#[test]
fn app_open_replies_with_the_result_of_rereading_a_changed_file() {
    use craft::automation::{ControlRequest, Reply};

    for readable in [true, false] {
        let dir = crate::tests_folder::Folder::new("app-open-reread");
        let file = dir.file("Poster.vectorcraft", &bytes("Original"));
        let mut app = reading_app();
        assert_eq!(crate::io::open_file(&mut app, &file, true).unwrap()["background"], true);
        let ctx = crate::testing::ui_context();
        let (request, _rx) = ControlRequest::new("app.open", json!({"path": file}));
        let ask = |app: &mut VectorcraftApp| {
            let Reply::Done(reply) = crate::control::handle(app, &ctx, &request) else { panic!("app.open replies at once") };
            reply
        };
        let unchanged = ask(&mut app);
        assert_eq!(unchanged["ok"], true, "{unchanged}");
        assert_eq!(unchanged["result"], Value::Null);
        std::fs::write(&file, bytes("Replacement")).unwrap();
        if readable {
            let reply = ask(&mut app);
            assert_eq!(reply["result"]["index"], 0, "{reply}");
            assert_eq!(app.session.documents().len(), 1);
        } else {
            app.services.read = Some(Box::new(|_| Err("the replacement cannot be read".into())));
            let reply = ask(&mut app);
            assert!(reply["error"].as_str().is_some_and(|e| e.contains("the replacement cannot be read")), "{reply}");
            assert!(app.session.documents().is_empty());
        }
        open_ready(&mut app);
        assert_eq!(app.session.documents().len(), 1);
        assert_eq!(app.session.doc().unwrap().doc.title, if readable { "Replacement" } else { "Original" });
    }
}

/// A document saved to a file while that file is read to open: the read one does not open as a second document of the
/// file, and the saved one comes to the front.
#[test]
fn a_file_saved_to_while_it_is_read_opens_as_the_saved_document() {
    let dir = crate::tests_folder::Folder::new("ui-opening-saved-meanwhile");
    let read = bytes("Read");
    let file = dir.file("Poster.vectorcraft", &read);
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 30, "height": 30})).unwrap();
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let front = app.session.active().unwrap().uid;
    start(&mut app, &file, read);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let saved = app.session.active().unwrap().uid;
    app.run("document.save", json!({"path": file})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    open_ready(&mut app);
    let documents: Vec<_> = app.session.documents().iter().map(|st| (st.uid, st.path.clone())).collect();
    assert_eq!(documents, [(saved, Some(file)), (front, None)]);
    assert_eq!(app.session.active().unwrap().uid, saved);
}

/// A read opens the original file when the save to that path fails.
#[test]
fn a_file_read_while_a_save_to_it_is_running_opens_when_the_save_fails() {
    let dir = crate::tests_folder::Folder::new("ui-opening-failed-save");
    let read = bytes("Original");
    let file = dir.file("Poster.vectorcraft", &read);
    let services = Services { write_shared: Some(Arc::new(|_, _| Err("write failed".into()))), ..Services::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    crate::testing::background::with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
    app.run("file.new", json!({"width": 30, "height": 30})).unwrap();
    assert_eq!(app.run("file.saveAs", json!({"path": file})).unwrap()["background"], true);
    start(&mut app, &file, read);
    open_ready(&mut app);

    assert!(app.background.own_files().next().is_none());
    assert_eq!(app.session.documents().len(), 2);
    assert!(app.session.documents()[0].path.is_none());
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some(file.as_str()));
}

/// A page of a PDF opens as an untitled document, also when another document was saved to the PDF while it was read.
#[test]
fn a_page_of_a_pdf_saved_to_while_it_is_read_opens() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf_with};
    let read = pdf_with(&[PdfPage::new(100.0, 100.0, "0 0 10 10 re f")], &[], None);
    let dir = crate::tests_folder::Folder::new("ui-opening-page-saved-meanwhile");
    let file = dir.file("Pages.pdf", &read);
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 30, "height": 30})).unwrap();
    start_with(&mut app, &file, read, json!({"page": 1}));
    app.run("document.save", json!({"path": file})).unwrap();
    open_ready(&mut app);
    let files: Vec<_> = app.session.documents().iter().map(|st| st.path.clone()).collect();
    assert_eq!(files, [Some(file), None]);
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

/// An automation request's image opens beside the update notice after a color policy change sends it back to a worker.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_automated_read_sent_back_to_a_job_opens_beside_the_update_notice() {
    if !crate::testing::in_own_process("opening::tests::an_automated_read_sent_back_to_a_job_opens_beside_the_update_notice") {
        return;
    }
    with_threads(|| {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        crate::tests::background::with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
        app.run("edit.colorSettings", json!({"rgb": vectorcraft_color::cms::SRGB, "rgbPolicy": "convert"})).unwrap();
        app.with_request_origin(|app| start(app, "/art/Wide.png", crate::placing::tests::wide_gamut_png())).unwrap();
        app.run("edit.colorSettings", json!({"rgbPolicy": "off"})).unwrap();
        crate::updates_ui::show_prompt_for_test(&app);

        poll(&mut app);
        assert_eq!(app.opening.pending.len(), 1);
        assert!(app.session.documents().is_empty());
        poll(&mut app);
        assert_eq!(app.session.documents().len(), 1);
        assert!(app.opening.pending.is_empty());
        assert_eq!(open_dialogs(&app).len(), 1);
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

/// A drawing file that changed before it was read is reported as changed, also where it can't be read.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_changed_drawing_that_cannot_be_read_is_reported_as_changed() {
    use vectorcraft_doc::source::{OpenFile, SourceError};

    let dir = crate::tests_folder::Folder::new("opening-changed-drawing");
    let path = dir.join("plan.dxf");
    std::fs::write(&path, "not a drawing\n").unwrap();
    let file = Held::OnDisk(Arc::new(OpenFile::open(&path).unwrap()));
    let changed = SourceError::Changed.to_string();
    let error = |file: &Held| read_drawing(file, false).err().unwrap();
    assert_ne!(error(&file), changed, "the file is as it was opened");
    std::fs::write(&path, "no drawing here either\n").unwrap();
    assert_eq!(error(&file), changed);
}

/// Cancel stops a drawing read that has started in the background for Place.
#[cfg(not(target_family = "wasm"))]
#[test]
fn cancel_stops_an_in_flight_drawing_read() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    let (reading, started) = channel();
    let (resume, wait) = channel();
    let file = Held::Bytes(Arc::new(b"0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n".to_vec()));
    convert_drawing_with(&mut app, "plan.dxf", file, (None, ReadOrigin::default()), Some(json!({})), move |file, _| {
        let mut chunks = file.source().chunks(1);
        chunks.next().unwrap().map_err(|e| e.to_string())?;
        reading.send(()).unwrap();
        wait.recv().unwrap();
        for chunk in chunks {
            chunk.map_err(|e| e.to_string())?;
        }
        Ok((vectorcraft_cad::info_of(file.source())?, None))
    });
    let (_, unused) = channel();
    let done = std::mem::replace(&mut app.opening.converting[0].done, unused);
    started.recv().unwrap();
    assert_eq!(cancel_all(&mut app)["cancelled"], 1);
    resume.send(()).unwrap();
    let (_, result) = done.recv().unwrap();
    assert_eq!(result.err(), Some(cancel::Cancelled.to_string()));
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

/// A file read in parts fills the bar as its bytes are read. Once they all are, the bar moves until the
/// document made of them is ready.
#[test]
fn a_file_read_in_parts_fills_the_bar_of_the_progress_window() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    start(&mut app, "/art/Big.vectorcraft", bytes("Big"));
    wait_read(&mut app);
    let report = PageCount::sink(&app.opening.pending[0].pages);
    report(256, 1024, READ_STEP);
    let window = shown(&mut app).unwrap();
    assert_eq!((window.fraction, window.counts), (Some(0.25), None));
    report(1024, 1024, READ_STEP);
    assert_eq!(shown(&mut app).unwrap().fraction, None);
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
