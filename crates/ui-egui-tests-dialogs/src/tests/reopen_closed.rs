//! File › Reopen Closed Document in the app: the documents a person closed come back with their
//! view, edits and undo steps, and the files that changed, went or are open already.

use std::path::Path;
use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::automation::ControlRequest;
use craft::quit::CloseAnswer;
use craft::ui::dialog::HostedUnsavedChangesDialog;
use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_testkit::TempDir;

use crate::closed_docs::LAST;
use crate::{Services, VectorcraftApp, io, menus};

include!("../../../ui-egui/src/tests/support/tests/reopen_closed.rs");

/// The submenu's rows as `ui.menu.list` gives them: (label, whether it can be chosen).
fn rows(app: &VectorcraftApp) -> Vec<(String, bool)> {
    let of_list = |e: &menus::MenuEntry| e.command.as_deref().is_some_and(|id| id.starts_with(LAST));
    menus::menu_entries(app).into_iter().filter(of_list).map(|e| (e.label, e.enabled)).collect()
}

#[test]
fn a_document_closed_without_saving_comes_back_with_its_edits_and_view() {
    let mut app = app();
    for name in ["A", "B", "C"] {
        new_doc(&mut app, name);
    }
    app.session.set_active(1);
    rect(&mut app);
    app.sync_views();
    (app.views[1].zoom, app.views[1].center, app.views[1].fitted) = (3.0, Point::new(12.0, 34.0), true);
    let nodes = objects(&app);
    close(&mut app, 1);
    assert_eq!((titles(&app), listed(&app)), (vec!["A".to_owned(), "C".into()], vec!["B".to_owned()]));

    assert_eq!(run(&mut app, LAST, json!({})), json!({"index": 1, "title": "B"}));
    assert_eq!(titles(&app), ["A", "B", "C"]);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!((app.views[1].zoom, app.views[1].center), (3.0, Point::new(12.0, 34.0)));
    assert!(app.session.active().unwrap().is_dirty());
    assert_eq!(objects(&app), nodes);
    run(&mut app, "edit.undo", json!({}));
    assert!(objects(&app) < nodes, "its undo steps came back too");
}

#[test]
fn the_submenu_lists_the_closed_documents_and_each_row_reopens_its_own() {
    let mut app = app();
    assert_eq!(rows(&app), [("Last Closed".to_owned(), false)], "nothing was closed");
    for name in ["A", "B", "C"] {
        new_doc(&mut app, name);
    }
    for _ in 0..3 {
        close(&mut app, 0);
    }
    let on = |labels: &[&str]| labels.iter().map(|l| ((*l).to_owned(), true)).collect::<Vec<_>>();
    assert_eq!(rows(&app), on(&["Last Closed", "C", "B", "A"]));
    run(&mut app, "file.reopenClosed2", json!({}));
    assert_eq!((titles(&app), rows(&app)), (vec!["B".to_owned()], on(&["Last Closed", "C", "A"])));
    run(&mut app, LAST, json!({"position": 2}));
    assert_eq!((titles(&app), rows(&app)), (vec!["A".to_owned(), "B".into()], on(&["Last Closed", "C"])));
}

#[test]
fn a_position_that_names_no_closed_document_is_an_error() {
    let mut app = app();
    assert!(app.run(LAST, json!({})).is_err(), "the list is empty");
    new_doc(&mut app, "A");
    close(&mut app, 0);
    for position in [json!(0), json!(2), json!(6), json!(-1), json!("1")] {
        assert!(app.run(LAST, json!({"position": position})).is_err(), "{position}");
    }
    assert!(titles(&app).is_empty());
    assert_eq!(listed(&app), ["A"], "the list is as it was");
}

/// A script works on the current document until it ends.
#[test]
fn nothing_reopens_under_a_running_script() {
    let mut app = app();
    new_doc(&mut app, "A");
    new_doc(&mut app, "B");
    close(&mut app, 0);
    app.session.script_frames = true;
    run(&mut app, "script.run", json!({"source": "$.writeln('running')", "name": "running.js"}));
    assert!(app.session.script_running());
    assert_eq!(app.run(LAST, json!({})).unwrap_err(), vectorcraft_engine::SCRIPT_BUSY);
    assert_eq!((titles(&app), listed(&app)), (vec!["B".to_owned()], vec!["A".to_owned()]));
}

/// Close All asks about each modified document, and lists them all in one order.
#[test]
fn close_all_lists_the_front_document_first() {
    let mut app = app();
    for name in ["A", "B", "C"] {
        new_doc(&mut app, name);
        rect(&mut app);
    }
    app.session.set_active(0);
    run(&mut app, "file.closeAll", json!({}));
    for _ in 0..3 {
        dont_save(&mut app);
    }
    assert!(titles(&app).is_empty());
    assert_eq!(listed(&app).first().map(String::as_str), Some("A"), "the document in front when it began");
    for _ in 0..3 {
        run(&mut app, LAST, json!({}));
    }
    assert_eq!(titles(&app), ["A", "B", "C"]);
}

/// Close Others lists the documents it closes as Close All does, and each goes back to its place beside the one that
/// stayed.
#[test]
fn close_others_lists_the_front_document_first() {
    let mut app = app();
    for name in ["A", "B", "C", "D"] {
        new_doc(&mut app, name);
    }
    app.session.set_active(2);
    run(&mut app, "file.closeOthers", json!({"index": 1}));
    assert_eq!(titles(&app), ["B"]);
    assert_eq!(listed(&app).first().map(String::as_str), Some("C"), "the document in front when it began");
    for _ in 0..3 {
        run(&mut app, LAST, json!({}));
    }
    assert_eq!(titles(&app), ["A", "B", "C", "D"]);
}

#[test]
fn a_document_whose_file_is_gone_reopens_and_says_so() {
    let folder = TempDir::new("reopen-missing");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    let nodes = objects(&app);
    close(&mut app, 0);
    std::fs::remove_file(&path).unwrap();
    run(&mut app, LAST, json!({}));
    assert_eq!((titles(&app), objects(&app)), (vec!["a.vectorcraft".to_owned()], nodes));
    assert!(app.ui.status.contains("no longer there"), "{}", app.ui.status);
}

/// A library graphic's document that is reopened while another document edits the graphic says that it
/// no longer saves there.
#[test]
fn a_reopened_library_graphic_that_is_open_elsewhere_says_so() {
    for open_again in [true, false] {
        let mut app = app();
        new_doc(&mut app, "A");
        rect(&mut app);
        run(&mut app, "library.create", json!({"name": "Brand"}));
        run(&mut app, "library.add", json!({"kind": "graphic", "name": "Logo"}));
        run(&mut app, "library.editGraphic", json!({"item": "Logo"}));
        close(&mut app, 1);
        if open_again {
            run(&mut app, "library.editGraphic", json!({"item": "Logo"}));
        }
        let r = run(&mut app, LAST, json!({}));
        assert_eq!(r.get("warnings"), open_again.then(|| json!([app.ui.status])).as_ref());
        assert_eq!(titles(&app).len(), if open_again { 3 } else { 2 });
        assert_eq!(app.session.active().unwrap().is_dirty(), open_again);
        assert_eq!(app.ui.status.contains("no longer saves to its library item"), open_again, "{}", app.ui.status);
    }
}

/// The file open in another tab is brought to the front. The closed document leaves the list only
/// when it had nothing the open one lacks.
#[test]
fn a_file_open_already_comes_to_the_front() {
    for modified in [false, true] {
        let folder = TempDir::new("reopen-open");
        let mut app = app();
        let path = saved(&mut app, &folder, "a.vectorcraft");
        if modified {
            rect(&mut app);
        }
        close(&mut app, 0);
        io::open_path(&mut app, &path).unwrap();
        new_doc(&mut app, "B");
        run(&mut app, LAST, json!({}));
        assert_eq!(titles(&app), ["a.vectorcraft", "B"], "modified: {modified}");
        assert_eq!(app.session.active_index(), Some(0), "modified: {modified}");
        assert_eq!(listed(&app).len(), usize::from(modified), "modified: {modified}");
        assert_eq!(app.ui.status.contains("close this tab first"), modified, "{}", app.ui.status);
    }
}

/// Reopening waits for the save and brings the document that takes the file to the front.
#[test]
fn a_file_being_saved_to_comes_to_the_front() {
    let folder = TempDir::new("reopen-saving");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    close(&mut app, 0);
    assert_eq!(listed(&app), ["a.vectorcraft"]);

    app.services.write_shared = Some(Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    crate::testing::background::with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
    new_doc(&mut app, "B");
    new_doc(&mut app, "C");
    assert_eq!(run(&mut app, "file.saveAs", json!({"path": path}))["background"], true);
    run(&mut app, "document.activate", json!({"index": 0}));
    assert_eq!(app.session.active_index(), Some(0));
    let paths: Vec<_> = app.session.documents().iter().map(|doc| doc.path.as_deref()).collect();
    assert_eq!(paths, [None, None], "the save has not ended");

    run(&mut app, LAST, json!({}));
    assert_eq!(app.session.active_index(), Some(1));
    let paths: Vec<_> = app.session.documents().iter().map(|doc| doc.path.as_deref()).collect();
    assert_eq!(paths, [None, Some(path.as_str())]);
}

/// The open tab holds a newer version of the file: the closed one stays on the list.
#[test]
fn an_older_version_stays_listed_beside_the_open_file() {
    let folder = TempDir::new("reopen-older");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    let nodes = objects(&app);
    close(&mut app, 0);
    change_on_disk(&path);
    io::open_path(&mut app, &path).unwrap();
    run(&mut app, LAST, json!({}));
    assert_eq!((titles(&app).len(), objects(&app)), (1, nodes + 1));
    assert_eq!(listed(&app), ["a.vectorcraft"]);
}

/// Past the memory limit an unchanged document is read from its file, into its old tab and view.
#[test]
fn a_document_let_go_for_memory_is_read_again_in_its_place() {
    let folder = TempDir::new("reopen-read");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    let nodes = objects(&app);
    new_doc(&mut app, "B");
    app.sync_views();
    (app.views[0].zoom, app.views[0].fitted) = (3.0, true);
    app.session.history_budget = 0;
    close(&mut app, 0);
    assert!(!app.session.closed_documents()[0].is_kept());

    assert_eq!(run(&mut app, LAST, json!({}))["index"], 0);
    assert_eq!((titles(&app), listed(&app).len()), (vec!["a.vectorcraft".to_owned(), "B".into()], 0));
    assert_eq!((app.session.active_index(), objects(&app), app.views[0].zoom), (Some(0), nodes, 3.0));

    // Without its file, the error leaves it on the list.
    close(&mut app, 0);
    std::fs::remove_file(path).unwrap();
    assert!(app.run(LAST, json!({})).is_err());
    assert_eq!((titles(&app), listed(&app)), (vec!["B".to_owned()], vec!["a.vectorcraft".to_owned()]));
}

#[test]
fn a_control_clients_close_is_not_listed_and_a_persons_is() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
    new_doc(&mut app, "A");
    new_doc(&mut app, "B");
    let ctx = app.ui_ctx().clone().unwrap();
    let (request, reply) = ControlRequest::new("engine.execute", json!({"command": "file.close", "params": {"index": 0}}));
    tx.send(request).unwrap();
    app.run_control(&ctx);
    crate::dialogs::host::pump(&mut app, &ctx);
    assert_eq!(reply.try_recv().unwrap()["ok"], true);
    assert_eq!((titles(&app), listed(&app).len()), (vec!["B".to_owned()], 0));
    close(&mut app, 0);
    assert_eq!(listed(&app), ["B"]);
}

/// The closes of saved steps are not listed.
#[test]
fn a_saved_steps_close_is_not_listed() {
    let mut app = app();
    new_doc(&mut app, "A");
    app.replay("file.close", json!({"index": 0})).unwrap();
    assert!(titles(&app).is_empty() && listed(&app).is_empty());
}

/// A confined client neither learns the name of a document it may not read nor reopens it.
#[test]
fn a_confined_client_reaches_only_the_files_it_may_read() {
    let (inside, outside) = (TempDir::new("reopen-inside"), TempDir::new("reopen-outside"));
    let mut app = app();
    saved(&mut app, &inside, "in.vectorcraft");
    saved(&mut app, &outside, "out.vectorcraft");
    new_doc(&mut app, "Never saved");
    for _ in 0..3 {
        close(&mut app, 0);
    }
    assert_eq!(listed(&app), ["Never saved", "out.vectorcraft", "in.vectorcraft"]);
    let roots = AutomationRoots::new(&[inside.as_path()], &[]).unwrap();
    confine(roots.as_ref(), || {
        assert_eq!(rows(&app), [("Last Closed".to_owned(), true), ("in.vectorcraft".into(), true)]);
        for id in ["file.reopenClosed1", "file.reopenClosed2"] {
            let error = app.run(id, json!({})).unwrap_err();
            assert_eq!(error, "no such closed document", "{id}");
        }
        run(&mut app, LAST, json!({}));
    });
    assert_eq!(titles(&app), ["in.vectorcraft"]);
}

#[test]
fn clear_recent_files_empties_the_list() {
    let mut app = app();
    new_doc(&mut app, "A");
    close(&mut app, 0);
    app.ui.recent_files.clear();
    assert!(menus::enabled(&app, "file.clearRecent"), "there is a closed document to clear");
    run(&mut app, "file.clearRecent", json!({}));
    assert!(listed(&app).is_empty() && !menus::enabled(&app, LAST));
    assert!(!menus::enabled(&app, "file.clearRecent"));
}
