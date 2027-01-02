//! Injected writers and picker answers: no native panel or filesystem permissions are needed.

use std::cell::RefCell;
use std::io::ErrorKind;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use serde_json::{Value, json};
use vectorcraft_engine::{EngineError, Session};

use super::fileio;
use crate::dialogs::confirm;
use crate::tests::picks::{self, answer_replace, scripted};
use crate::{Services, VectorcraftApp, background};

include!("../../../ui-egui/src/tests/support/io/tests_read_only_save.rs");

#[test]
fn readonly_save_as_retargets_only_after_write_and_keeps_options() {
    let (mut app, files) = app("svg", ErrorKind::PermissionDenied);
    let before = state(&app);
    let uid = app.session.doc().unwrap().uid;
    let picker = scripted(&mut app);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "fileDialog");
    // Hold the second write after the picker answers: the chosen path is not yet the document's.
    let (entered, writing) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    let f = files.clone();
    app.services.save_write = Some(Arc::new(move |path, _| {
        entered.send(()).unwrap();
        released.lock().unwrap().recv().unwrap();
        write(&f, path)
    }));
    app.services.write_shared = Some(Arc::new(|_, _| panic!("typed saves must use their own writer")));
    app.session.prefs.background_save = true;
    picker.answer_saved("/home/artist/Documents/Poster.svg", None);
    poll(&mut app);
    writing.recv().unwrap();
    assert_eq!(state(&app), before);
    release.send(()).unwrap();
    background::wait_all(&mut app);
    let st = app.session.document_mut(uid).unwrap();
    assert_eq!(st.path.as_deref(), Some("/home/artist/Documents/Poster.svg"));
    assert!(!st.is_dirty());
    assert_eq!(st.format, before.2);
    assert_eq!(json!(st.save_options), before.3);
    assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.svg", "/home/artist/Documents/Poster.svg"]);
    assert!(picker.requests().len() == 1 && !app.any_dialog_open());
}

#[test]
fn readonly_background_completion_resumes_the_original_uid_without_repeating_save() {
    for streamed in [false, true] {
        let format = if streamed { "vectorcraft" } else { "svg" };
        let (mut app, files) = app(format, ErrorKind::ReadOnlyFilesystem);
        let original = files.lock().unwrap().original.clone();
        let uid = app.session.doc().unwrap().uid;
        let picker = scripted(&mut app);
        if streamed {
            let f = files.clone();
            app.services.save_stream = Some(Arc::new(move |path, fill| {
                let mut bytes = Vec::new();
                fill(&mut bytes).unwrap();
                write(&f, path)
            }));
            app.services.save_write = Some(Arc::new(|_, _| panic!("native save must stream")));
        }
        app.services.write_shared = Some(Arc::new(|_, _| panic!("typed writer required")));
        app.session.prefs.background_save = true;
        assert_eq!(app.run("file.save", json!({})).unwrap()["background"], true);
        app.run("file.new", json!({"width": 20, "height": 20})).unwrap();
        let other = app.session.doc().unwrap().uid;
        background::wait_all(&mut app);
        assert_eq!(app.session.doc().unwrap().uid, uid);
        assert_eq!(picker.requests().len(), 1);
        // Switch again while the native panel is open: its answer belongs to the original uid.
        app.run("document.activate", json!({"index": 1})).unwrap();
        let chosen = format!("/elsewhere/Poster.{format}");
        picker.answer_saved(&chosen, None);
        poll(&mut app);
        background::wait_all(&mut app);
        assert_eq!(app.session.doc().unwrap().uid, uid);
        assert_eq!(app.session.doc().unwrap().path.as_deref(), Some(chosen.as_str()));
        assert!(!app.session.doc().unwrap().is_dirty());
        assert!(app.session.document_mut(other).unwrap().path.is_none());
        assert_eq!(files.lock().unwrap().attempts, [original, chosen]);
        assert_eq!(picker.requests().len(), 1);
    }
}

/// A PDF written to the place picked after its own location refused it opens in the viewer when that Save asked for it. A
/// Save that repeats the options of an earlier one opens nothing, also when a question comes before the write, and the
/// document keeps those options unless the Save leaves them out.
#[test]
fn readonly_retry_views_a_pdf_only_when_its_save_asked_for_it() {
    let view = json!({"viewAfterSaving": true});
    // The params of the Save, whether it asks for the viewer, and whether the document remembers the option after it.
    let saves = [
        (json!({"options": view}), true, true),
        // A null beside the options is one that is left out.
        (json!({"options": view, "viewAfterSaving": null}), true, true),
        (view, true, true),
        (json!({}), false, true),
        (json!({"useRememberedOptions": false}), false, false),
    ];
    for ((params, asked, kept), question) in saves.iter().flat_map(|save| [(save, false), (save, true)]) {
        let (mut app, files) = app("pdf", ErrorKind::ReadOnlyFilesystem);
        let opened = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen = opened.clone();
        app.services.open_file = Some(Box::new(move |path| {
            seen.borrow_mut().push(path.to_owned());
            Ok(())
        }));
        let st = app.session.doc_mut().unwrap();
        st.save_options = json!({"viewAfterSaving": true}).as_object().unwrap().clone();
        if question {
            st.imported_from = Some("/elsewhere/Poster.pdf".into());
            st.import_losses = vec!["hidden type".into()];
        }
        let picker = scripted(&mut app);
        app.run("file.save", params.clone()).unwrap();
        background::wait_all(&mut app);
        picker.answer_saved("/elsewhere/Poster.pdf", None);
        poll(&mut app);
        let case = format!("{params}, question: {question}");
        assert_eq!(confirm::open_question(&app).is_some(), question, "{case}");
        if question {
            let id = picks::open_dialogs(&app).pop().expect("the question is open").id;
            picks::answer_dialog(&mut app, id, &[], true);
        }
        background::wait_all(&mut app);
        assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.pdf", "/elsewhere/Poster.pdf"], "{case}");
        let viewed = std::path::absolute("/elsewhere/Poster.pdf").unwrap().to_string_lossy().into_owned();
        assert_eq!(*opened.borrow(), if *asked { vec![viewed] } else { vec![] }, "{case}");
        let (path, dirty, format, options) = state(&app);
        assert_eq!((path.as_deref(), dirty, format), (Some("/elsewhere/Poster.pdf"), false, "pdf"), "{case}");
        assert_eq!(options["viewAfterSaving"] == true, *kept, "{case}");
    }
}

/// A Save over the document's own file that asks for the viewer opens the PDF once, also when it goes on after the question
/// about what the file loses and when it is written in the background.
#[test]
fn a_save_in_place_views_its_pdf_once() {
    let view = json!({"viewAfterSaving": true});
    let saves = [(json!({"options": view}), true), (view, true), (json!({}), false)];
    for ((params, asked), (question, in_background)) in
        saves.iter().flat_map(|save| [(false, false), (true, false), (false, true), (true, true)].map(|way| (save, way)))
    {
        let (mut app, files) = app("pdf", ErrorKind::ReadOnlyFilesystem);
        // The location takes the write.
        files.lock().unwrap().original.clear();
        app.session.prefs.background_save = in_background;
        let opened = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen = opened.clone();
        app.services.open_file = Some(Box::new(move |path| {
            seen.borrow_mut().push(path.to_owned());
            Ok(())
        }));
        let st = app.session.doc_mut().unwrap();
        st.save_options = json!({"viewAfterSaving": true}).as_object().unwrap().clone();
        if question {
            st.imported_from = Some("/locked/Poster.pdf".into());
            st.import_losses = vec!["hidden type".into()];
        }
        let picker = scripted(&mut app);
        app.run("file.save", params.clone()).unwrap();
        let case = format!("{params}, question: {question}, in the background: {in_background}");
        assert_eq!(confirm::open_question(&app).is_some(), question, "{case}");
        if question {
            let id = picks::open_dialogs(&app).pop().expect("the question is open").id;
            picks::answer_dialog(&mut app, id, &[], true);
        }
        poll(&mut app);
        background::wait_all(&mut app);
        assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.pdf"], "{case}");
        assert_eq!(picker.requests().len(), 0, "{case}");
        let viewed = std::path::absolute("/locked/Poster.pdf").unwrap().to_string_lossy().into_owned();
        assert_eq!(*opened.borrow(), if *asked { vec![viewed] } else { vec![] }, "{case}");
    }
}

/// The file picked after a location refused a plain Save has the options that the Save had, also when another save changes
/// the ones that the document remembers while the picker is open. It opens no viewer.
#[test]
fn readonly_retry_keeps_the_options_of_its_save() {
    for before in [json!({"viewAfterSaving": true, "compatibility": "1.4"}), json!({"compatibility": "1.4"}), json!({})] {
        let (mut app, files) = app("pdf", ErrorKind::ReadOnlyFilesystem);
        let opened = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen = opened.clone();
        app.services.open_file = Some(Box::new(move |path| {
            seen.borrow_mut().push(path.to_owned());
            Ok(())
        }));
        app.session.doc_mut().unwrap().save_options = before.as_object().unwrap().clone();
        let picker = scripted(&mut app);
        app.run("file.save", json!({})).unwrap();
        background::wait_all(&mut app);
        assert_eq!(picker.requests().len(), 1, "{before}");
        // What a save with other options leaves with the document.
        app.session.doc_mut().unwrap().save_options = json!({"compatibility": "1.6", "thumbnails": true}).as_object().unwrap().clone();
        picker.answer_saved("/elsewhere/Poster.pdf", None);
        poll(&mut app);
        background::wait_all(&mut app);
        assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.pdf", "/elsewhere/Poster.pdf"], "{before}");
        let (path, dirty, format, options) = state(&app);
        assert_eq!((path.as_deref(), dirty, format), (Some("/elsewhere/Poster.pdf"), false, "pdf"), "{before}");
        for key in ["compatibility", "thumbnails", "viewAfterSaving"] {
            assert_eq!(options.get(key), before.get(key), "{key} of {before}");
        }
        assert_eq!(*opened.borrow(), [""; 0], "{before}");
    }
}

/// A Save whose compression the document is not to remember keeps to that after its own location refused it. A PDF picked
/// there has no compression to remember: it asks for its own options and leaves the document as it was. Both hold also when
/// the first name picked is the one of another open document, which is a PDF.
#[test]
fn readonly_retry_remembers_its_compression_only_when_its_save_does() {
    let (native, pdf, taken) = ("/elsewhere/Poster.vectorcraft", "/elsewhere/Poster.pdf", "/elsewhere/Taken.pdf");
    for (picked, asks, remembered) in [
        (&[native][..], false, Value::Null),
        (&[pdf][..], true, json!(true)),
        (&[taken, pdf][..], true, json!(true)),
        (&[taken, native][..], false, Value::Null),
    ] {
        let (mut app, files) = app("vectorcraft", ErrorKind::ReadOnlyFilesystem);
        app.run("file.new", json!({"width": 40, "height": 40})).unwrap();
        app.session.doc_mut().unwrap().path = Some(taken.into());
        app.run("document.activate", json!({"index": 0})).unwrap();
        let picker = scripted(&mut app);
        app.run("file.save", json!({"options": {"compress": false}, "rememberCompression": false})).unwrap();
        background::wait_all(&mut app);
        for path in picked {
            picker.answer_saved(path, None);
            poll(&mut app);
            assert_eq!(confirm::open_question(&app).is_some(), *path == taken, "{picked:?}: {}", app.ui.status);
            if *path == taken {
                let id = picks::open_dialogs(&app).pop().expect("the question is open").id;
                picks::answer_dialog(&mut app, id, &[], true);
                poll(&mut app);
            }
        }
        background::wait_all(&mut app);
        assert_eq!(app.any_dialog_open(), asks, "{picked:?}: {}", app.ui.status);
        assert_eq!(files.lock().unwrap().attempts.len(), if asks { 1 } else { 2 }, "{picked:?}");
        assert_eq!(state(&app).3["compress"], remembered, "{picked:?}");
        if !asks {
            assert_eq!(state(&app).0.as_deref(), Some(native), "{picked:?}");
        }
    }
}

/// Typed saves keep the sidecar preflight both before the refused write and at the retry's
/// destination. Confirming the ordinary Save still permits its one read-only fallback.
#[test]
fn readonly_typed_save_checks_sidecars_before_writing_and_after_retry() {
    for in_background in [false, true] {
        let (mut app, files) = app("vectorcraft", ErrorKind::PermissionDenied);
        app.run("artboard.new", json!({"x": 100, "y": 0, "width": 40, "height": 40, "name": "B"})).unwrap();
        app.session.doc_mut().unwrap().save_options.insert("separateArtboards".into(), json!(true));
        let before = state(&app);
        let there = ["/locked/Poster-B.vectorcraft", "/elsewhere/Poster-B.vectorcraft"];
        app.services.exists = Some(Arc::new(move |path| there.contains(&path)));
        app.services.write_shared = Some(Arc::new(|_, _| panic!("typed writer required")));
        app.session.prefs.background_save = in_background;
        let picker = scripted(&mut app);

        app.run("file.save", json!({})).unwrap();
        background::wait_all(&mut app);
        let asked = confirm::open_replace_files(&app).expect("ask before writing the existing artboard file");
        assert_eq!(asked, ["/locked/Poster-B.vectorcraft"]);
        assert!(files.lock().unwrap().attempts.is_empty());
        assert!(picker.requests().is_empty());
        assert_eq!(state(&app), before);
        answer_replace(&mut app, false);
        assert_eq!(state(&app), before);
        assert!(files.lock().unwrap().attempts.is_empty());

        app.run("file.save", json!({})).unwrap();
        background::wait_all(&mut app);
        answer_replace(&mut app, true);
        background::wait_all(&mut app);
        assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.vectorcraft"]);
        assert_eq!(state(&app), before);
        let requests = picker.requests();
        assert_eq!(requests.len(), 1, "expected one fallback panel");
        assert_eq!(requests[0].file_name.as_deref(), Some("Poster.vectorcraft"));

        picker.answer_saved("/elsewhere/Poster.vectorcraft", None);
        poll(&mut app);
        background::wait_all(&mut app);
        let asked = confirm::open_replace_files(&app).expect("the retry also checks its destination's artboard file");
        assert_eq!(asked, ["/elsewhere/Poster-B.vectorcraft"]);
        assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.vectorcraft"]);
        assert_eq!(state(&app), before);
        answer_replace(&mut app, true);
        background::wait_all(&mut app);
        assert_eq!(
            files.lock().unwrap().attempts,
            [
                "/locked/Poster.vectorcraft",
                "/elsewhere/Poster.vectorcraft",
                "/elsewhere/Poster-Artboard-1.vectorcraft",
                "/elsewhere/Poster-B.vectorcraft"
            ]
        );
        assert_eq!(app.session.doc().unwrap().path.as_deref(), Some("/elsewhere/Poster.vectorcraft"));
        assert!(!app.session.doc().unwrap().is_dirty());
        assert!(picker.requests().len() == 1 && !app.any_dialog_open());
    }
}
