//! File › Reopen Closed Document in the app: the documents a person closed come back with their
//! view, edits and undo steps, and the files that changed, went or are open already.

use std::path::Path;

use craft::automation::ControlRequest;
use craft::quit::CloseAnswer;
use craft::ui::dialog::{HostedUnsavedChangesDialog, PromptChoice};
use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_testkit::TempDir;

use crate::closed_docs::{ChangedPrompt, LAST};
use crate::{Services, VectorcraftApp, io, menus};

/// An app that reads and writes real files.
fn app() -> VectorcraftApp {
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    crate::testing::windowed(VectorcraftApp::new(Session::new(), services))
}

fn run(app: &mut VectorcraftApp, id: &str, params: Value) -> Value {
    app.run(id, params).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn new_doc(app: &mut VectorcraftApp, name: &str) {
    run(app, "file.new", json!({"width": 100, "height": 100, "name": name}));
}

fn rect(app: &mut VectorcraftApp) {
    run(app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20}));
}

/// Makes a document with one rectangle, saves it as `name` in `folder` and leaves it open → its path.
fn saved(app: &mut VectorcraftApp, folder: &Path, name: &str) -> String {
    let path = folder.join(name).to_string_lossy().into_owned();
    new_doc(app, name);
    rect(app);
    run(app, "file.saveAs", json!({"path": path}));
    crate::background::wait_all(app);
    path
}

/// Closes the document in tab `index`, with Don't Save when it asks.
fn close(app: &mut VectorcraftApp, index: usize) {
    if run(app, "file.close", json!({"index": index})).get("pending").is_some() {
        dont_save(app);
    }
}

fn dont_save(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        h.get_mut::<HostedUnsavedChangesDialog>().expect("the question is open").set_answer(CloseAnswer::DontSave);
        assert!(h.confirm::<HostedUnsavedChangesDialog>(&ctx));
    });
    crate::dialogs::host::pump(app, &ctx);
}

/// Answers the question about a changed file.
fn answer_changed(app: &mut VectorcraftApp, choice: PromptChoice) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        h.get_mut::<ChangedPrompt>().expect("the question is open").0.set_choice(choice);
        assert!(h.confirm::<ChangedPrompt>(&ctx));
    });
    crate::dialogs::host::pump(app, &ctx);
}

fn titles(app: &VectorcraftApp) -> Vec<String> {
    app.session.documents().iter().map(|d| d.title()).collect()
}

fn listed(app: &VectorcraftApp) -> Vec<String> {
    app.session.closed_documents().iter().map(|c| c.title().to_owned()).collect()
}

fn objects(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().doc.node_count()
}

/// The submenu's rows as `ui.menu.list` gives them: (label, whether it can be chosen).
fn rows(app: &VectorcraftApp) -> Vec<(String, bool)> {
    let of_list = |e: &menus::MenuEntry| e.command.as_deref().is_some_and(|id| id.starts_with(LAST));
    menus::menu_entries(app).into_iter().filter(of_list).map(|e| (e.label, e.enabled)).collect()
}

/// Writes the file at `path` again with one rectangle more, as another app would.
fn change_on_disk(path: &str) {
    let mut other = app();
    io::open_path(&mut other, path).unwrap();
    rect(&mut other);
    run(&mut other, "file.save", json!({}));
    crate::background::wait_all(&mut other);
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

#[test]
fn a_file_changed_since_the_close_asks_which_version_to_open() {
    let folder = TempDir::new("reopen-changed");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    let mine = objects(&app);
    close(&mut app, 0);
    change_on_disk(&path);

    assert_eq!(run(&mut app, LAST, json!({})), json!({"pending": "reopenClosed"}));
    answer_changed(&mut app, PromptChoice::Cancel);
    assert!(titles(&app).is_empty());
    assert_eq!(listed(&app), ["a.vectorcraft"], "Cancel keeps it on the list");

    run(&mut app, LAST, json!({}));
    answer_changed(&mut app, PromptChoice::Proceed);
    assert_eq!((objects(&app), listed(&app).len()), (mine, 0), "the closed version");

    close(&mut app, 0);
    run(&mut app, LAST, json!({}));
    answer_changed(&mut app, PromptChoice::Alternate);
    assert_eq!((objects(&app), listed(&app).len()), (mine + 1, 0), "the file as it is now");
    assert!(!app.session.active().unwrap().is_dirty());
}

/// Open File gives the document its old place, also when the file is now one that Save can't write back to.
#[test]
fn a_file_another_app_replaced_opens_in_the_closed_documents_place() {
    let folder = TempDir::new("reopen-replaced");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.ai");
    let other = folder.join("other.pdf");
    run(&mut app, "document.export", json!({"path": (other.to_string_lossy()), "format": "pdf", "preserveEditing": false}));
    new_doc(&mut app, "B");
    app.sync_views();
    (app.views[0].zoom, app.views[0].fitted) = (3.0, true);
    close(&mut app, 0);
    // A .ai file that another app wrote is a PDF without the document's own data.
    std::fs::copy(&other, &path).unwrap();

    assert_eq!(run(&mut app, LAST, json!({})), json!({"pending": "reopenClosed"}));
    answer_changed(&mut app, PromptChoice::Alternate);
    let opened = app.session.active().unwrap();
    assert_eq!((opened.path.as_deref(), opened.links_from.as_deref()), (None, Some(path.as_str())));
    assert_eq!((app.session.active_index(), titles(&app).len(), listed(&app).len()), (Some(0), 2, 0));
    assert_eq!(app.views[0].zoom, 3.0);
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

/// A document that reopens with a font that isn't available asks about it, as one that opens does.
#[test]
fn a_reopened_document_asks_about_its_missing_fonts() {
    use crate::dialogs::missing_fonts::MissingFontsDialog;

    for (font, asks) in [("Source Sans 3", false), ("No Such Sans", true)] {
        let mut app = app();
        new_doc(&mut app, "Type");
        run(&mut app, "text.create", json!({"x": 10, "y": 40, "text": "Type", "font": font}));
        close(&mut app, 0);
        run(&mut app, LAST, json!({}));
        let ctx = app.ui_ctx.clone().unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.dialogs().unwrap().with(|h| h.is_open::<MissingFontsDialog>()), asks, "{font}");
    }
}

/// Open File, canceled while the file is read, leaves the closed version on the list, also once
/// the file is opened another way right after.
#[test]
fn a_canceled_read_leaves_the_closed_version_listed() {
    let folder = TempDir::new("reopen-canceled");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    rect(&mut app);
    close(&mut app, 0);
    change_on_disk(&path);
    crate::opening::tests::with_threads(|| {
        run(&mut app, LAST, json!({}));
        answer_changed(&mut app, PromptChoice::Alternate);
        assert_eq!(app.opening.pending.len(), 1);
        // Asked for again while it is read, nothing opens beside it.
        run(&mut app, LAST, json!({}));
        assert!(titles(&app).is_empty() && app.ui.status.contains("is being opened"), "{}", app.ui.status);
        run(&mut app, "file.cancelOpen", json!({}));
    });
    io::open_path(&mut app, &path).unwrap();
    assert_eq!(listed(&app), ["a.vectorcraft"]);
}

/// Cancel Opening drops a file that waits to ask for its import options, and the closed version of it stays listed when
/// the file is opened again while the other file's question is still open.
#[test]
fn a_canceled_wait_for_import_options_leaves_the_closed_version_listed() {
    let folder = TempDir::new("reopen-waits");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.ai");
    let page = || vectorcraft_testkit::pdf::PdfPage::new(50.0, 50.0, "");
    let pages = vectorcraft_testkit::pdf::pdf(&[page(), page()], None);
    close(&mut app, 0);
    std::fs::write(&path, &pages).unwrap();
    assert_eq!(run(&mut app, LAST, json!({})), json!({"pending": "reopenClosed"}));
    // Another file asks for its pages before the answer.
    assert!(crate::dialogs::import_opens::offer(&mut app, "b.pdf", &pages, None, &json!({})));
    answer_changed(&mut app, PromptChoice::Alternate);
    assert!(!app.import_opens.is_empty(), "the file waits for the other one's question: {}", app.ui.status);
    run(&mut app, "file.cancelOpen", json!({}));
    assert!(app.import_opens.is_empty());

    // With one page there is nothing to ask about it.
    std::fs::write(&path, vectorcraft_testkit::pdf::pdf(&[page()], None)).unwrap();
    io::open_path_with(&mut app, &path, &json!({})).unwrap();
    assert_eq!(titles(&app).len(), 1);
    assert_eq!(listed(&app), ["a.ai"]);
}

/// So does Cancel in the file's own import options, while another file asks for its own next.
#[test]
fn canceled_import_options_leave_the_closed_version_listed() {
    let folder = TempDir::new("reopen-asks");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.ai");
    let page = || vectorcraft_testkit::pdf::PdfPage::new(50.0, 50.0, "");
    let pages = vectorcraft_testkit::pdf::pdf(&[page(), page()], None);
    close(&mut app, 0);
    std::fs::write(&path, &pages).unwrap();
    run(&mut app, LAST, json!({}));
    answer_changed(&mut app, PromptChoice::Alternate);
    assert!(io::being_opened(&app, &path), "the file asks for its pages: {}", app.ui.status);
    assert!(crate::dialogs::import_opens::offer(&mut app, "b.pdf", &pages, None, &json!({})));
    assert!(!app.import_opens.is_empty(), "the other file waits");
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        for d in h.open_dialogs() {
            h.cancel_by_id(&ctx, d.id);
        }
    });
    crate::dialogs::host::pump(&mut app, &ctx);
    assert!(app.import_opens.is_empty() && app.asking_dialog_open(), "the other file asks");

    // With one page there is nothing to ask about it.
    std::fs::write(&path, vectorcraft_testkit::pdf::pdf(&[page()], None)).unwrap();
    io::open_path_with(&mut app, &path, &json!({})).unwrap();
    assert_eq!(titles(&app).len(), 1);
    assert_eq!(listed(&app), ["a.ai"]);
}

/// Clear Recent Files while the file of a closed document is read empties the list, and the document still opens in its
/// tab place with its view. After Cancel Opening, the file opens as any other.
#[test]
fn a_document_being_read_keeps_its_place_when_the_list_is_cleared() {
    for cancel in [false, true] {
        let folder = TempDir::new("reopen-cleared");
        let mut app = app();
        let path = saved(&mut app, &folder, "a.vectorcraft");
        new_doc(&mut app, "B");
        app.sync_views();
        (app.views[0].zoom, app.views[0].fitted) = (3.0, true);
        close(&mut app, 0);
        change_on_disk(&path);
        crate::opening::tests::with_threads(|| {
            run(&mut app, LAST, json!({}));
            answer_changed(&mut app, PromptChoice::Alternate);
            assert_eq!(app.opening.pending.len(), 1);
            run(&mut app, "file.clearRecent", json!({}));
            assert!(listed(&app).is_empty() && !menus::enabled(&app, LAST));
            if cancel {
                run(&mut app, "file.cancelOpen", json!({}));
            } else {
                crate::opening::tests::open_ready(&mut app);
            }
        });
        if cancel {
            io::open_path(&mut app, &path).unwrap();
            assert_eq!(titles(&app), ["B", "a.vectorcraft"]);
            assert!(app.views[1].zoom != 3.0);
        } else {
            assert_eq!((titles(&app), app.views[0].zoom), (vec!["a.vectorcraft".to_owned(), "B".into()], 3.0));
        }
    }
}

/// A document made from the file as a template while the closed one's file is read is a new one: the closed document
/// stays on the list for the file still being read.
#[test]
fn a_template_made_from_the_file_being_read_is_not_the_closed_document() {
    let folder = TempDir::new("reopen-template");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    close(&mut app, 0);
    change_on_disk(&path);
    crate::opening::tests::with_threads(|| {
        run(&mut app, LAST, json!({}));
        answer_changed(&mut app, PromptChoice::Alternate);
        assert_eq!(app.opening.pending.len(), 1);
        run(&mut app, "file.newFromTemplate", json!({"path": path}));
        assert_eq!(app.session.active().unwrap().path, None);
        assert_eq!((titles(&app).len(), listed(&app)), (1, vec!["a.vectorcraft".to_owned()]));
        run(&mut app, "file.cancelOpen", json!({}));
    });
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
    let ctx = app.ui_ctx.clone().unwrap();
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

/// A confined client that answers the question about a changed file it may not read brings back
/// neither version.
#[test]
fn a_confined_clients_answer_reaches_only_the_files_it_may_read() {
    let (inside, outside) = (TempDir::new("reopen-answer-inside"), TempDir::new("reopen-answer-outside"));
    let roots = AutomationRoots::new(&[inside.as_path()], &[]).unwrap();
    for choice in [PromptChoice::Proceed, PromptChoice::Alternate] {
        let mut app = app();
        let path = saved(&mut app, &outside, "out.vectorcraft");
        close(&mut app, 0);
        change_on_disk(&path);
        assert_eq!(run(&mut app, LAST, json!({})), json!({"pending": "reopenClosed"}));
        confine(roots.as_ref(), || answer_changed(&mut app, choice));
        assert_eq!(app.ui.status, "no such closed document");
        assert!(titles(&app).is_empty());
        assert_eq!(listed(&app), ["out.vectorcraft"]);
    }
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
