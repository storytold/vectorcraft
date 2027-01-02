//! Injected writers and picker answers: no native panel or filesystem permissions are needed.

use std::io::ErrorKind;
use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Value, json};
use vectorcraft_engine::{EngineError, READ_ONLY_LOCATION, Session};

use super::{fileio, save};
use crate::dialogs::confirm;
use crate::tests::picks::{self, answer_dialog, open_dialogs, scripted};
use crate::{Services, VectorcraftApp, background};

include!("../tests/support/io/tests_read_only_save.rs");

const DOCUMENTS: &str = "/home/artist/Documents";

fn normal_error(app: &VectorcraftApp) {
    let (_, detail) = confirm::open_message(app).expect("a persistent error dialog");
    assert!(detail.contains("injected refusal"));
    assert!(!detail.contains(READ_ONLY_LOCATION));
    assert_eq!(app.told.0.len(), 1, "no duplicate error dialog");
}

/// The fields of the open dialog with `key`, as automation lists them.
fn fields_of(app: &VectorcraftApp, key: &str) -> Option<Value> {
    open_dialogs(app).into_iter().rfind(|d| d.key.as_deref() == Some(key)).and_then(|d| d.fields)
}

#[test]
fn readonly_fallback_prefills_save_as_and_cancel_keeps_the_failed_save_state() {
    for kind in [ErrorKind::PermissionDenied, ErrorKind::ReadOnlyFilesystem] {
        let (mut app, files) = app("svg", kind);
        let before = state(&app);
        let picker = scripted(&mut app);
        let r = save::save_current_in(&mut app, &json!({"modified": null}), Some(DOCUMENTS.into())).unwrap();
        assert_eq!(r["pending"], "fileDialog");
        let requests = picker.requests();
        assert_eq!(requests.len(), 1, "expected one save panel");
        let request = &requests[0];
        assert_eq!(request.file_name.as_deref(), Some("Poster.svg"));
        assert_eq!(request.directory.as_deref(), Some(std::path::Path::new(DOCUMENTS)));
        assert!(request.filters.first().is_some_and(|f| f.extensions.iter().any(|e| e == "svg")));
        assert!(app.ui.status.contains("choose where to save it"));
        assert_eq!(state(&app), before);
        assert!(!app.any_dialog_open());
        picker.cancel();
        poll(&mut app);
        assert_eq!(state(&app), before);
        assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.svg"]);
        assert!(!app.file_dialog_open());
    }
}

#[test]
fn readonly_second_failure_shows_one_dialog_without_reopening_the_picker() {
    let (mut app, files) = app("svg", ErrorKind::PermissionDenied);
    files.lock().unwrap().fail_second = true;
    let before = state(&app);
    let picker = scripted(&mut app);
    let _ = app.run("file.save", json!({}));
    picker.answer_saved("/elsewhere/Poster.svg", None);
    poll(&mut app);
    normal_error(&app);
    assert_eq!(state(&app), before);
    assert!(picker.requests().len() == 1 && !app.file_dialog_open());
    assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.svg", "/elsewhere/Poster.svg"]);
}

#[test]
fn readonly_other_errors_and_explicit_destinations_keep_the_dialog() {
    for (command, params, kind) in [
        ("file.save", json!({}), ErrorKind::StorageFull),
        ("file.save", json!({}), ErrorKind::NotFound),
        ("file.save", json!({}), ErrorKind::Other),
        ("file.save", json!({"path": "/locked/Poster.svg"}), ErrorKind::PermissionDenied),
        ("file.saveAs", json!({"path": "/locked/Poster.svg", "options": {"decimals": 2}}), ErrorKind::PermissionDenied),
        ("file.saveCopy", json!({"path": "/locked/Poster.svg", "options": {"decimals": 2}}), ErrorKind::PermissionDenied),
        ("file.exportAs", json!({"path": "/locked/Poster.svg", "format": "svg"}), ErrorKind::PermissionDenied),
    ] {
        let (mut app, _) = app("svg", kind);
        let before = state(&app);
        let picker = scripted(&mut app);
        assert!(app.run(command, params).is_err(), "{command}");
        normal_error(&app);
        assert_eq!(state(&app), before);
        assert!(picker.requests().is_empty(), "{command}: no fallback");
    }
}

#[test]
fn readonly_control_returns_the_prefix_and_never_opens_a_panel_even_after_completion() {
    for wait in [true, false] {
        let (mut app, _) = app("svg", ErrorKind::PermissionDenied);
        let picker = scripted(&mut app);
        app.services.write_shared = Some(Arc::new(|_, _| panic!("typed writer required")));
        app.session.prefs.background_save = true;
        let before = state(&app);
        let (tx, rx) = mpsc::channel();
        app = app.with_control(rx);
        let (req, reply) = craft::automation::ControlRequest::new("app.save", json!({"wait": wait}));
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        let reply = reply.try_recv().unwrap();
        if wait {
            assert_eq!(reply["ok"], false);
            assert!(reply["error"].as_str().unwrap().starts_with("READ_ONLY_LOCATION: "), "{reply}");
        } else {
            assert_eq!(reply["result"]["background"], true);
            assert!(!app.ui.answering_control);
            background::wait_all(&mut app);
            assert!(app.ui.status.contains("READ_ONLY_LOCATION: "));
        }
        assert_eq!(state(&app), before);
        assert!(!app.any_dialog_open() && app.told.0.is_empty() && !app.file_dialog_open());
        assert!(picker.requests().is_empty(), "automation never picks");
    }
}

#[test]
fn readonly_automation_continuation_keeps_the_prefix_and_never_opens_a_panel() {
    let (mut app, files) = app("svg", ErrorKind::PermissionDenied);
    let before = state(&app);
    let picker = scripted(&mut app);
    assert!(!app.automation_is_acting());
    // PLAN: assumed `answering_control` is what `automation_is_acting` reads while a command runs for automation
    app.ui.answering_control = true;
    let r = app.run("file.save", json!({}));
    app.ui.answering_control = false;
    assert!(r.unwrap_err().starts_with("READ_ONLY_LOCATION: "));
    assert_eq!(state(&app), before);
    assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.svg"]);
    assert!(!app.any_dialog_open() && app.told.0.is_empty() && !app.file_dialog_open());
    assert!(picker.requests().is_empty(), "automation never picks");
}

#[test]
fn readonly_busy_picker_and_save_changes_keep_the_existing_error_flow() {
    let (mut app, files) = app("svg", ErrorKind::PermissionDenied);
    let picker = scripted(&mut app);
    let _ = app.run("file.saveAs", json!({}));
    assert_eq!(picker.requests().len(), 1);
    // The document's save is waiting on its picker (one save flow per document): Save is refused
    // as in progress, writes nothing and opens no second panel or dialog.
    let busy = app.run("file.save", json!({})).unwrap_err();
    assert_eq!(busy, craft::dialogs::save::SAVE_IN_PROGRESS.english);
    assert!(files.lock().unwrap().attempts.is_empty());
    assert!(!app.any_dialog_open() && app.told.0.is_empty());
    assert_eq!(picker.requests().len(), 1);
    picker.cancel();
    poll(&mut app);
    assert!(!app.any_dialog_open());
    let ctx = crate::testing::ui_context();
    let _ = crate::unsaved::close(&mut app, 0);
    let save = open_dialogs(&app).pop().expect("the unsaved-changes question").id;
    answer_dialog(&mut app, save, &[], true);
    crate::unsaved::pump(&mut app, &ctx);
    assert!(app.ui.status.contains("injected refusal"), "{}", app.ui.status);
    assert_eq!(picker.requests().len(), 1);
    assert_eq!(app.session.documents().len(), 1);
    assert!(app.session.doc().unwrap().is_dirty());
}

#[test]
fn readonly_changed_format_asks_for_its_options_before_writing() {
    let (mut app, files) = app("svg", ErrorKind::PermissionDenied);
    let before = state(&app);
    let picker = scripted(&mut app);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "fileDialog");
    picker.answer_saved("/elsewhere/Poster.pdf", None);
    poll(&mut app);
    assert!(fields_of(&app, "pdf-export").is_some(), "the picked format's Save dialog");
    let job = app.save_pdf.as_ref().and_then(|open| open.job.as_ref());
    assert_eq!(job.and_then(|job| job.path.as_deref()), Some("/elsewhere/Poster.pdf"));
    assert_eq!(state(&app), before);
    assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.svg"]);
}

/// The retry's save panel in the document portal, with PDF picked and `Poster.svg` kept: the panel
/// opens again for `Poster.pdf`, and its answer asks for the PDF options before writing.
#[test]
fn readonly_changed_format_in_the_document_portal_asks_for_its_options_before_writing() {
    let portal = "/run/user/1000/doc/a1b2c3d4";
    let (mut app, files) = app("svg", ErrorKind::PermissionDenied);
    let before = state(&app);
    let picker = scripted(&mut app);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], "fileDialog");
    let pdf = picker.requests()[0].filters.iter().position(|f| f.extensions.iter().any(|e| e == "pdf"));
    assert!(pdf.is_some(), "the retry's save panel offers PDF");
    picker.answer_saved(&format!("{portal}/Poster.svg"), pdf);
    poll(&mut app);
    assert!(fields_of(&app, "pdf-export").is_none(), "no options before the name is granted");
    assert_eq!(picker.requests().len(), 2, "the save panel opens again");
    assert_eq!(picker.requests()[1].file_name.as_deref(), Some("Poster.pdf"));
    picker.answer_saved(&format!("{portal}/Poster.pdf"), None);
    poll(&mut app);
    assert!(fields_of(&app, "pdf-export").is_some(), "the picked format's Save dialog");
    let job = app.save_pdf.as_ref().and_then(|open| open.job.as_ref());
    assert_eq!(job.and_then(|job| job.path.clone()), Some(format!("{portal}/Poster.pdf")));
    assert_eq!(state(&app), before);
    assert_eq!(files.lock().unwrap().attempts, ["/locked/Poster.svg"]);
}
