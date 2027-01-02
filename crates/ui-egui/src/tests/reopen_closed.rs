//! File › Reopen Closed Document in the app: the documents a person closed come back with their
//! view, edits and undo steps, and the files that changed, went or are open already.

use std::path::Path;

use craft::quit::CloseAnswer;
use craft::ui::dialog::{HostedUnsavedChangesDialog, PromptChoice};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_testkit::TempDir;

use crate::closed_docs::{ChangedPrompt, LAST};
use crate::{Services, VectorcraftApp, io, menus};

include!("../tests/support/tests/reopen_closed.rs");

/// Answers the question about a changed file.
fn answer_changed(app: &mut VectorcraftApp, choice: PromptChoice) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        h.get_mut::<ChangedPrompt>().expect("the question is open").0.set_choice(choice);
        assert!(h.confirm::<ChangedPrompt>(&ctx));
    });
    crate::dialogs::host::pump(app, &ctx);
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
    assert!(crate::dialogs::import_opens::offer(&mut app, "b.pdf", &pages, None, &json!({})).unwrap());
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
    assert!(crate::dialogs::import_opens::offer(&mut app, "b.pdf", &pages, None, &json!({})).unwrap());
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
        let uid = app.session.active().unwrap().uid;
        app.saves.written_beside.insert(uid, vec!["beside.png".into()]);
        let ctx = app.ui_ctx.clone().unwrap();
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
            assert!(app.closed_docs.is_reading(uid));
            app.sync_views();
            crate::closed_memory::release(&mut app, &ctx);
            assert!(app.saves.has_records(uid) && app.closed_memory.keeps_records(), "the read keeps the save records");
            if cancel {
                run(&mut app, "file.cancelOpen", json!({}));
            } else {
                crate::opening::tests::open_ready(&mut app);
            }
        });
        if cancel {
            crate::closed_memory::release(&mut app, &ctx);
            assert!(!app.saves.has_records(uid) && !app.closed_memory.keeps_records(), "canceling the read releases the records");
            io::open_path(&mut app, &path).unwrap();
            assert_eq!(titles(&app), ["B", "a.vectorcraft"]);
            assert!(app.views[1].zoom != 3.0);
        } else {
            assert_eq!((titles(&app), app.views[0].zoom), (vec!["a.vectorcraft".to_owned(), "B".into()], 3.0));
        }
    }
}

/// A closed document whose file changes while it is read, and is asked for by another path to it, still opens in its tab
/// place with its view. The first read opens if the second fails. After Cancel Opening, the file opens as any other.
#[test]
fn a_document_being_read_keeps_its_place_when_its_file_is_read_again_by_another_path() {
    for (cancel, decodes) in [(false, true), (true, true), (false, false)] {
        let folder = TempDir::new("reopen-other-path");
        std::fs::create_dir(folder.join("sub")).unwrap();
        let mut app = app();
        let path = saved(&mut app, &folder, "a.vectorcraft");
        new_doc(&mut app, "B");
        app.sync_views();
        (app.views[0].zoom, app.views[0].fitted) = (3.0, true);
        close(&mut app, 0);
        change_on_disk(&path);
        let other = folder.join("sub").join("..").join("a.vectorcraft").to_string_lossy().into_owned();
        crate::opening::tests::with_threads(|| {
            run(&mut app, LAST, json!({}));
            answer_changed(&mut app, PromptChoice::Alternate);
            if decodes {
                change_on_disk(&path);
            } else {
                std::fs::write(&path, b"not a VectorCraft document").unwrap();
            }
            io::open_file(&mut app, &other, true).unwrap();
            assert_eq!(app.opening.pending.iter().map(|p| &p.path).collect::<Vec<_>>(), [&other]);
            if cancel {
                run(&mut app, "file.cancelOpen", json!({}));
            } else {
                crate::opening::tests::open_ready(&mut app);
                if !decodes {
                    assert_eq!(app.opening.pending.iter().map(|p| &p.path).collect::<Vec<_>>(), [&path]);
                    let message = crate::tests::picks::open_dialogs(&app).pop().expect("the failed open is reported").id;
                    crate::tests::picks::cancel_dialog(&mut app, message);
                    crate::opening::tests::open_ready(&mut app);
                }
            }
        });
        if cancel {
            io::open_path(&mut app, &other).unwrap();
            assert_eq!((titles(&app), listed(&app).len()), (vec!["B".to_owned(), "a.vectorcraft".into()], 1));
        } else {
            assert_eq!((titles(&app), app.views[0].zoom), (vec!["a.vectorcraft".to_owned(), "B".into()], 3.0));
            assert!(listed(&app).is_empty(), "the closed document is open again");
        }
    }
}

/// An import that finishes while a closed document is being read opens at the end of the tab strip.
#[test]
fn an_import_of_a_file_being_reopened_leaves_the_closed_tab_for_its_read() {
    for spelling in ["a.ai", "sub/../a.ai"] {
        let folder = TempDir::new("reopen-beside-import");
        std::fs::create_dir(folder.join("sub")).unwrap();
        let mut app = app();
        let path = saved(&mut app, &folder, "a.ai");
        let pdf = folder.join("other.pdf");
        run(&mut app, "document.export", json!({"path": pdf.to_string_lossy(), "format": "pdf", "preserveEditing": false}));
        new_doc(&mut app, "B");
        app.sync_views();
        (app.views[0].zoom, app.views[0].fitted) = (3.0, true);
        close(&mut app, 0);
        std::fs::copy(&pdf, &path).unwrap();
        let import_path = folder.join(spelling);

        crate::opening::tests::with_threads(|| {
            run(&mut app, LAST, json!({}));
            answer_changed(&mut app, PromptChoice::Alternate);
            assert_eq!(app.opening.pending.iter().map(|p| &p.path).collect::<Vec<_>>(), [&path]);
            let imported = io::open_path_with(&mut app, &import_path.to_string_lossy(), &json!({"textAs": "outlines"})).unwrap();
            assert_eq!(imported["index"], 1);
            assert_eq!(app.session.active_index(), Some(1));
            assert_eq!(listed(&app), ["a.ai"]);
            assert_ne!(app.views[1].zoom, 3.0);
            let imported = app.session.active().unwrap().uid;

            crate::opening::tests::open_ready(&mut app);
            assert_eq!((app.session.active_index(), titles(&app).len(), listed(&app).len()), (Some(0), 3, 0));
            assert_eq!(app.views[0].zoom, 3.0);
            assert_eq!(app.session.documents()[2].uid, imported);
        });
    }
}

/// Presses OK in each open dialog, which closes once the app has accepted the answer.
fn confirm_dialogs(app: &mut VectorcraftApp) {
    use crate::tests::picks::{answer_dialog, open_dialogs};

    let asked = open_dialogs(app);
    assert!(!asked.is_empty(), "a dialog asks");
    for dialog in asked {
        answer_dialog(app, dialog.id, &[], true);
        assert!(open_dialogs(app).iter().all(|open| open.id != dialog.id), "{:?} closes: {}", dialog.key, app.ui.status);
    }
}

/// A PDF with two pages, which asks for the pages to open.
fn two_pages() -> Vec<u8> {
    let page = || vectorcraft_testkit::pdf::PdfPage::new(50.0, 50.0, "");
    vectorcraft_testkit::pdf::pdf(&[page(), page()], None)
}

/// Closes a document of `app` that was first in the tab strip, at a zoom of 3, and reopens it from its file, which is now
/// [`two_pages`]. The import options are confirmed, and the file is being read with them → its path.
fn reopening_with_import_options(app: &mut VectorcraftApp, folder: &Path) -> String {
    let path = saved(app, folder, "a.ai");
    new_doc(app, "B");
    app.sync_views();
    (app.views[0].zoom, app.views[0].fitted) = (3.0, true);
    close(app, 0);
    std::fs::write(&path, two_pages()).unwrap();
    crate::opening::tests::with_threads(|| {
        run(app, LAST, json!({}));
        answer_changed(app, PromptChoice::Alternate);
        confirm_dialogs(app);
    });
    assert_eq!(app.opening.pending.iter().map(|p| &p.path).collect::<Vec<_>>(), [&path]);
    path
}

/// The import that just opened is the last tab, and the closed document still takes its place and view once it is read.
fn assert_import_opened_beside(app: &mut VectorcraftApp) {
    assert_eq!((app.session.active_index(), titles(app).len()), (Some(1), 2));
    assert_eq!(listed(app), ["a.ai"]);
    assert_ne!(app.views[1].zoom, 3.0);
    let imported = app.session.active().unwrap().uid;
    crate::opening::tests::open_ready(app);
    assert_eq!((app.session.active_index(), titles(app).len(), listed(app).len()), (Some(0), 3, 0));
    assert_eq!(app.views[0].zoom, 3.0);
    assert_eq!(app.session.documents()[2].uid, imported);
}

/// An import of a file that a closed document is read from asks for its own import options, at once or after another
/// file's, and then opens at the end of the tab strip.
#[test]
fn an_import_that_asks_for_its_options_leaves_the_closed_tab_for_its_read() {
    for waits in [false, true] {
        let folder = TempDir::new("reopen-beside-options");
        let mut app = app();
        let path = reopening_with_import_options(&mut app, &folder);
        if waits {
            assert!(crate::dialogs::import_opens::offer(&mut app, "b.pdf", &two_pages(), None, &json!({})).unwrap());
        }
        assert_eq!(io::open_path_with(&mut app, &path, &json!({"textAs": "outlines"})).unwrap(), Value::Null);
        assert_eq!(app.import_opens.is_empty(), !waits);
        if waits {
            let other = crate::tests::picks::open_dialogs(&app).pop().expect("the other file asks").id;
            crate::tests::picks::cancel_dialog(&mut app, other);
            let ctx = app.ui_ctx.clone().unwrap();
            crate::dialogs::host::pump(&mut app, &ctx);
            assert!(app.import_opens.is_empty(), "the import asks now");
        }
        confirm_dialogs(&mut app);
        assert_import_opened_beside(&mut app);
    }
}

/// A file that changed while an import of it asks for its options opens as it is now, and counts as unchanged since then.
#[test]
fn a_file_opened_beside_an_import_that_asks_has_its_own_version() {
    let folder = TempDir::new("open-beside-asking");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.ai");
    close(&mut app, 0);
    let document = std::fs::read(&path).unwrap();
    std::fs::write(&path, two_pages()).unwrap();
    io::open_path_with(&mut app, &path, &json!({"textAs": "outlines"})).unwrap();
    assert!(crate::dialogs::import_opens::one_asks(&app), "the import asks for its pages");
    std::fs::write(&path, document).unwrap();
    assert_eq!(io::open_path(&mut app, &path).unwrap()["index"], 0);
    let uid = app.session.active().unwrap().uid;
    assert!(!app.saves.changed_on_disk(uid, Path::new(&path)));
}

/// An import that is dropped while it waits for its options leaves the closed document its place, and the file is being read
/// for that document alone.
#[test]
fn a_dropped_import_leaves_the_closed_tab_for_its_read() {
    let folder = TempDir::new("reopen-beside-dropped");
    let mut app = app();
    let path = reopening_with_import_options(&mut app, &folder);
    assert!(crate::dialogs::import_opens::offer(&mut app, "b.pdf", &two_pages(), None, &json!({})).unwrap());
    io::open_path_with(&mut app, &path, &json!({"textAs": "outlines"})).unwrap();
    assert_eq!(app.import_opens.len(), 1, "the import waits");
    assert_eq!(crate::opening::cancel_unanswered(&mut app), 1);
    let other = crate::tests::picks::open_dialogs(&app).pop().expect("the other file asks").id;
    crate::tests::picks::cancel_dialog(&mut app, other);
    crate::opening::tests::open_ready(&mut app);
    assert_eq!((app.session.active_index(), titles(&app).len(), listed(&app).len()), (Some(0), 2, 0));
    assert_eq!(app.views[0].zoom, 3.0);
}

/// A reopen in a profile question keeps its tab and view while another import of the path opens, and a reopen that is read
/// keeps them when an import opens after its own profile question.
#[test]
fn a_reopen_waiting_for_its_profile_keeps_its_tab_and_view() {
    use craft::color_ui::ui::ProfileMismatchDialog;

    const CHILD: &str = "VECTORCRAFT_TEST_REOPEN_PROFILE";
    if std::env::var_os(CHILD).is_none() {
        // Color settings apply to the whole process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::reopen_closed::a_reopen_waiting_for_its_profile_keeps_its_tab_and_view", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed; 0 failed"), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        return;
    }

    let folder = TempDir::new("reopen-profile");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    new_doc(&mut app, "B");
    app.sync_views();
    (app.views[0].zoom, app.views[0].fitted) = (3.0, true);
    close(&mut app, 0);

    let mut tagged = Session::new();
    tagged.execute("file.new", &json!({"width": 80, "height": 60})).unwrap();
    tagged.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    tagged.execute("edit.assignProfile", &json!({"rgb": vectorcraft_color::cms::WIDE_GAMUT_RGB})).unwrap();
    let tagged = vectorcraft_format::save_file(&tagged.doc().unwrap().doc);
    std::fs::write(&path, &tagged).unwrap();
    run(&mut app, "edit.colorSettings", json!({"askMismatchOpen": true, "askMissingOpen": false, "rgbPolicy": "convert"}));

    assert_eq!(run(&mut app, LAST, json!({})), json!({"pending": "reopenClosed"}));
    answer_changed(&mut app, PromptChoice::Alternate);
    assert!(app.pending_profile_open.is_some());
    assert!(!crate::opening::reading_to_open(&app, &path));
    assert_eq!(titles(&app), ["B"]);

    std::fs::write(&path, crate::testing::clipboard::blue_png()).unwrap();
    let imported = io::open_path_with(&mut app, &path, &json!({"textAs": "outlines"})).unwrap();
    assert_eq!(imported["index"], 1);
    assert_eq!(app.session.active_index(), Some(1));
    assert_eq!(listed(&app), ["a.vectorcraft"]);
    assert_ne!(app.views[1].zoom, 3.0);
    let imported = app.session.active().unwrap().uid;

    let ctx = app.ui_ctx.clone().unwrap();
    assert!(app.dialogs().unwrap().with(|h| h.confirm::<ProfileMismatchDialog>(&ctx)));
    crate::dialogs::host::pump(&mut app, &ctx);
    assert_eq!((app.session.active_index(), titles(&app).len(), listed(&app).len()), (Some(0), 3, 0));
    assert_eq!(app.views[0].zoom, 3.0);
    assert_eq!(app.session.documents()[2].uid, imported);

    let folder = TempDir::new("reopen-beside-profile");
    let mut app = self::app();
    let path = reopening_with_import_options(&mut app, &folder);
    std::fs::write(&path, &tagged).unwrap();
    io::open_path_with(&mut app, &path, &json!({"textAs": "outlines"})).unwrap();
    assert!(app.pending_profile_open.is_some(), "the import asks: {}", app.ui.status);
    confirm_dialogs(&mut app);
    assert_import_opened_beside(&mut app);
}

/// The records of a closed document's saves stay while it can be reopened, and go once it can't.
#[test]
fn save_records_go_when_the_closed_document_can_no_longer_reopen() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().unwrap();
    new_doc(&mut app, "A");
    rect(&mut app);
    let uid = app.session.active().unwrap().uid;
    app.tick(&ctx);
    app.saves.written_beside.insert(uid, vec!["beside.png".into()]);
    close(&mut app, 0);
    app.tick(&ctx);
    assert_eq!(listed(&app).len(), 1);
    assert!(app.saves.has_records(uid) && app.closed_memory.keeps_records());

    run(&mut app, LAST, json!({}));
    app.tick(&ctx);
    assert!(app.saves.has_records(uid) && !app.closed_memory.keeps_records(), "the reopened document has them again");

    close(&mut app, 0);
    app.tick(&ctx);
    app.session.clear_closed(&[]);
    app.tick(&ctx);
    assert!(!app.saves.has_records(uid) && !app.closed_memory.keeps_records());
}

/// Save records stay while the closed document still has a save flow and go once the flow ends.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_flow_keeps_the_closed_documents_records() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().unwrap();
    let picker = crate::tests::picks::scripted(&mut app);
    new_doc(&mut app, "A");
    rect(&mut app);
    let uid = app.session.active().unwrap().uid;
    app.sync_views();
    app.saves.written_beside.insert(uid, vec!["beside.png".into()]);
    run(&mut app, "file.saveAs", json!({}));
    assert_eq!(picker.requests().len(), 1, "the save waits for a file name");

    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    app.session.clear_closed(&[]);
    app.sync_views();
    crate::closed_memory::release(&mut app, &ctx);
    assert!(app.saves.written_beside.contains_key(&uid) && app.closed_memory.keeps_records());

    io::save::pump(&mut app, &ctx);
    crate::closed_memory::release(&mut app, &ctx);
    assert!(!app.saves.has_records(uid) && !app.closed_memory.keeps_records());
}

/// A background write keeps the closed document's save records until its result is applied.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_background_write_keeps_the_closed_documents_save_records() {
    let mut app = app();
    let (started, writing) = std::sync::mpsc::channel();
    let (resume, waiting) = std::sync::mpsc::channel();
    let waiting = std::sync::Mutex::new(waiting);
    app.services.write_shared = Some(std::sync::Arc::new(move |path, bytes| {
        started.send(()).map_err(|e| e.to_string())?;
        waiting.lock().unwrap().recv().map_err(|e| e.to_string())?;
        std::fs::write(path, bytes).map_err(|e| e.to_string())
    }));
    crate::testing::background::threaded(&mut app);
    app.session.prefs.background_save = true;
    let ctx = app.ui_ctx.clone().unwrap();
    let folder = TempDir::new("closed-background-save");
    let path = folder.join("a.vectorcraft");
    new_doc(&mut app, "A");
    rect(&mut app);
    app.sync_views();
    let uid = app.session.active().unwrap().uid;
    app.saves.written_beside.insert(uid, vec!["beside.png".into()]);
    assert_eq!(run(&mut app, "file.saveAs", json!({"path": path.to_string_lossy()}))["background"], true);
    writing.recv().unwrap();

    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    app.session.clear_closed(&[]);
    app.sync_views();
    crate::closed_memory::release(&mut app, &ctx);
    assert!(app.saves.written_beside.contains_key(&uid) && app.closed_memory.keeps_records());

    resume.send(()).unwrap();
    crate::background::wait_all(&mut app);
    assert!(app.saves.written_beside[&uid].is_empty(), "the write recorded the files it saved beside the document");
    crate::closed_memory::release(&mut app, &ctx);
    assert!(!app.saves.has_records(uid) && !app.closed_memory.keeps_records());
}

/// Closing a document drops its asset thumbnails and keeps those of the open document.
#[test]
fn closing_a_document_drops_its_asset_thumbnails() {
    use vectorcraft_ui_dialogs::panels::asset_export::{paint_thumb, testing::thumb_count};

    let mut app = app();
    app.now_override = Some(0.0);
    let ctx = app.ui_ctx.clone().unwrap();
    let draw = |app: &VectorcraftApp| {
        let state = app.session.active().unwrap();
        let asset = &state.doc.assets[0];
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let raw = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            let painter = ui.ctx().layer_painter(egui::LayerId::background());
            let rect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(40.0, 40.0));
            paint_thumb(&painter, (state.uid, state.revision), &state.doc, asset, rect);
        });
        assert!(
            out.shapes
                .iter()
                .any(|shape| matches!(&shape.shape, egui::Shape::Mesh(mesh) if out.textures_delta.set.iter().any(|(id, _)| *id == mesh.texture_id)))
        );
        out.textures_delta.clear();
    };
    for name in ["A", "B"] {
        new_doc(&mut app, name);
        let id = run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20}))["id"].clone();
        run(&mut app, "assets.add", json!({"ids": [id], "name": name}));
        app.tick(&ctx);
        draw(&app);
    }
    assert_eq!(thumb_count(), 2);

    close(&mut app, 1);
    app.tick(&ctx);
    assert_eq!(titles(&app), ["A"]);
    assert_eq!(thumb_count(), 1);
    close(&mut app, 0);
    app.tick(&ctx);
    assert_eq!(thumb_count(), 0);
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

/// A program that controls the window reopens a closed document of which only the file is left while the notice about an
/// update is open: the file is read again, and the document opens behind the notice. An edit in progress refuses the
/// request.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_program_has_a_closed_document_read_again_behind_the_update_notice() {
    let folder = TempDir::new("reopen-behind-the-notice");
    let mut app = app();
    saved(&mut app, &folder, "a.vectorcraft");
    new_doc(&mut app, "B");
    close(&mut app, 0);
    app.session.history_budget = 0;
    rect(&mut app);
    assert!(app.session.closed_documents().first().is_some_and(|closed| !closed.is_kept()), "only its file is left");
    crate::updates_ui::show_prompt_for_test(&app);
    let reopen = |app: &mut VectorcraftApp| {
        let params = json!({"command": LAST, "params": {}});
        app.with_request_origin(|app| crate::testing::control_reply(app, "engine.execute", params)).unwrap()
    };
    crate::opening::tests::with_threads(|| {
        app.session.begin_interaction("Move").unwrap();
        let refused = reopen(&mut app);
        assert!(refused["error"].as_str().is_some_and(|e| e.contains("Answer the open question first")), "{refused}");
        app.session.cancel_interaction().unwrap();
        let reply = reopen(&mut app);
        assert_eq!(reply["result"]["background"], true, "{reply}");
        crate::opening::tests::open_ready(&mut app);
        assert_eq!(titles(&app), ["a.vectorcraft", "B"]);
    });
}

/// Reopening a closed document in an existing tab clears the waiting request for that file.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reopening_an_open_file_clears_only_its_waiting_activation() {
    let folder = TempDir::new("reopen-queued-activation");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    close(&mut app, 0);
    io::open_path(&mut app, &path).unwrap();
    let other = saved(&mut app, &folder, "b.vectorcraft");
    crate::updates_ui::show_prompt_for_test(&app);
    for waiting in [&path, &other] {
        assert_eq!(io::open_reporting(&mut app, waiting).unwrap(), Value::Null);
    }
    assert_eq!(app.opening.activate.len(), 2);

    let params = json!({"command": LAST, "params": {}});
    let reply = app.with_request_origin(|app| crate::testing::control_reply(app, "engine.execute", params)).unwrap();
    assert_eq!(reply["result"]["activated"], true, "{reply}");
    assert_eq!(app.session.active_index(), Some(0));
    let queued: Vec<&str> = app.opening.activate.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(queued, [other.as_str()]);
}

/// When the read that a program asked for fails while the notice about an update is open, the closed document stays listed.
/// The same file opened afterwards, with the notice still open, is another document.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_failed_reopen_behind_the_update_notice_leaves_the_closed_document_listed() {
    let folder = TempDir::new("reopen-fails-behind-the-notice");
    let mut app = app();
    let path = saved(&mut app, &folder, "a.vectorcraft");
    new_doc(&mut app, "B");
    close(&mut app, 0);
    app.session.history_budget = 0;
    rect(&mut app);
    crate::updates_ui::show_prompt_for_test(&app);
    crate::opening::tests::with_threads(|| {
        let params = json!({"command": LAST, "params": {}});
        let reply = app.with_request_origin(|app| crate::testing::control_reply(app, "engine.execute", params)).unwrap();
        assert_eq!(reply["result"]["background"], true, "{reply}");
        crate::opening::tests::fail_reads(&mut app, "read failed");
        crate::opening::poll(&mut app);
    });
    assert!(app.ui.status.contains("read failed"), "{}", app.ui.status);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::dialogs::host::pump(&mut app, &ctx);

    io::open_path(&mut app, &path).unwrap();
    assert_eq!(titles(&app), ["B", "a.vectorcraft"]);
    assert_eq!(listed(&app), ["a.vectorcraft"]);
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
