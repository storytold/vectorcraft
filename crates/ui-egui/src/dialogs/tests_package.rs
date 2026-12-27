//! File → Package…: the dialog, saving first, the folder or the downloaded zip, Show Package.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use craft::ui::dialog::{DialogId, HeldOk, dialog_id};
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;
use crate::i18n::LangExt as _;
use crate::tests_background::{Files, Gate, written};
use crate::{VectorcraftApp, background};

include!("../tests/support/dialogs/tests_package.rs");

#[test]
fn an_unsaved_document_is_offered_save_as_first() {
    let mut app = windowed();
    assert!(!crate::menus::enabled(&app, "ui.packageDialog"), "no document");
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("ui.packageDialog", json!({})).unwrap();
    let (_, _, command) = confirm::open_question(&app).unwrap();
    assert_eq!(command, "file.saveAs");
    assert!(with_package(&app, |_| ()).is_none(), "no Package dialog for a document never saved");
}

#[test]
fn package_writes_the_folder_then_offers_to_show_it() {
    let dir = Folder::new("folder");
    let mut app = saved(&dir);
    app.run("ui.packageDialog", json!({})).unwrap();
    let (name, copy_fonts, folder) = with_package(&app, |d| {
        (d.fields().text("name").map(str::to_string), d.fields().bool("copyFonts"), d.fields().text("folder").map(str::to_string))
    })
    .unwrap();
    assert_eq!((name.as_deref(), copy_fonts), (Some("card Folder"), Some(true)));
    assert_eq!(folder.as_deref().map(std::path::Path::new), Some(dir.0.as_path()), "next to the document");
    let out = dir.path("out");
    std::fs::create_dir_all(&out).unwrap();
    set(&app, "folder", json!(out)).unwrap();
    // Unsaved changes are saved first.
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    assert!(press_ok(&mut app), "the accepted OK closes the dialog");
    assert!(!app.session.active().unwrap().is_dirty());
    let root = std::path::Path::new(&out).join("card Folder");
    assert!(root.join("card.vectorcraft").is_file() && root.join("Links/pic.png").is_file());
    // The offer to show the folder stays open after the Package dialog closes.
    let (_, detail, command) = confirm::open_question(&app).unwrap();
    assert_eq!(command, "file.showPackage");
    assert!(detail.contains(root.to_string_lossy().as_ref()), "{detail}");
    assert!(with_package(&app, |_| ()).is_none());
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let o = opened.clone();
    app.services.open_file = Some(Box::new(move |p: &str| {
        o.borrow_mut().push(p.to_string());
        Ok(())
    }));
    answer_question(&mut app);
    assert_eq!(opened.borrow().first().map(std::path::PathBuf::from), Some(root));
}

#[test]
fn package_is_written_in_the_background_as_it_is_at_once() {
    let dir = Folder::new("background");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let out = dir.path("out");
    let root = std::path::Path::new(&out).join("card Folder");
    // With Background Export off, the package is written at once through the UI thread's writer.
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": false}})).unwrap();
    package_dialog(&mut app, &out);
    let at_once = reply(&mut app).unwrap();
    let want: Vec<(String, Vec<u8>)> = at_once["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| root.join(f.as_str().unwrap()))
        .map(|p| (p.to_string_lossy().into_owned(), std::fs::read(&p).unwrap()))
        .collect();
    assert_eq!(want.len(), 3, "the document, its linked file and the report: {at_once}");
    let (status, detail) = (app.ui.status.clone(), confirm::open_question(&app).unwrap().1);
    std::fs::remove_dir_all(&root).unwrap();
    close_all(&app);
    // With Background Export on, the dialog closes at once, and the same files are written later.
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": true}})).unwrap();
    package_dialog(&mut app, &out);
    assert!(press_ok(&mut app), "closed");
    assert!(with_package(&app, |_| ()).is_none());
    assert!(app.background.jobs.last().is_some_and(|job| job.label.starts_with("Packaging card Folder")), "the job is named for the folder");
    assert!(written(&files).is_empty(), "nothing written yet");
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(*files.lock().unwrap(), want);
    assert_eq!(app.ui.status, status);
    let (_, later_detail, command) = confirm::open_question(&app).unwrap();
    assert_eq!((command.as_str(), later_detail), ("file.showPackage", detail));
}

/// A long list of fonts left out is cut short in the desktop's status line, so the status bar can
/// still translate the line. The dialog names every font.
#[test]
fn a_long_list_of_fonts_left_out_is_cut_short_in_the_status() {
    let fonts = (0..200).map(|i| format!("Family {i} Regular")).collect::<Vec<_>>().join(", ");
    assert_eq!(package::status_fonts("Mono, Sans"), "Mono, Sans", "a short list is kept whole");
    let cut = package::status_fonts(&fonts);
    assert!(cut.ends_with(", …") && cut.len() <= package::STATUS_FONTS + ", …".len() && cut.len() < fonts.len(), "{cut}");
    let note = package::package_status_note(0, &cut);
    assert!(note.starts_with("(fonts not copied: Family 0 Regular, ") && note.ends_with(", …)"), "{note}");
    assert!(package::package_dialog_note(0, &fonts).contains("Family 199 Regular"));
}

/// A package written in the background while a panel shows in its icon column's flyout offers to show its folder: the
/// flyout is not a dialog, and the question asks over it.
#[test]
fn a_background_package_asks_while_a_panel_shows_in_its_flyout() {
    let dir = Folder::new("flyout");
    let gate = Gate::default();
    let (mut app, _files) = saved_with_worker(&dir, &gate);
    package_dialog(&mut app, &dir.path("out"));
    assert!(press_ok(&mut app));
    let (mut app, _frame) = crate::opening::tests::panel_in_flyout(app);
    gate.open();
    background::wait_all(&mut app);
    let (_, _, command) = confirm::open_question(&app).expect("the package asks");
    assert_eq!(command, "file.showPackage");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
}

/// A package status written in English, for one file or several, with or without a folder and a
/// note, is translated by every catalog when the status bar shows it after a language switch, in
/// the form the language's plural rule picks for the count, and a folder whose name has a space or
/// parentheses keeps its whole name, next to one note or two.
#[test]
fn an_english_package_status_is_translated_after_a_language_switch() {
    use crate::i18n::{Lang, message};
    let folders = [None, Some("/out/card Folder"), Some("/out/card (draft) v2")];
    let notes = ["", "(fonts not copied: Mono)", "(1 linked file not found) (fonts not copied: Mono)"];
    let mut statuses = vec![];
    for n in [1, 3] {
        for folder in folders {
            for note in notes {
                statuses.push((package::package_status(n, folder, note), folder, note));
            }
        }
    }
    let english: Vec<&str> = statuses.iter().map(|(s, ..)| s.as_str()).collect();
    assert!(english.contains(&"Packaged 1 file in /out/card Folder"), "{english:?}");
    assert!(english.contains(&"Packaged 1 file (fonts not copied: Mono) in /out/card (draft) v2"), "{english:?}");
    assert!(english.contains(&"Packaged 3 files"), "{english:?}");
    for lang in Lang::all().filter(|l| l.code() != "en") {
        for (s, folder, note) in &statuses {
            let shown = message(lang, s);
            assert!(!shown.starts_with("Packaged"), "{}: {shown}", lang.code());
            // The folder stays whole in the translated line, and the note's font is still named.
            assert!(folder.is_none_or(|f| shown.contains(f)), "{}: {shown}", lang.code());
            assert_eq!(note.contains("Mono"), shown.contains("Mono"), "{}: {shown}", lang.code());
            // The notes are translated too.
            assert!(!shown.contains("linked file") && !shown.contains("not copied"), "{}: {shown}", lang.code());
        }
    }
}

#[test]
fn swedish_package_status_keeps_a_folder_name_ending_in_an_error_phrase() {
    let lang = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    let font = "Cannot edit page item Regular";
    let status = package::package_status(1, None, &format!("(fonts not copied: {font})"));
    let shown = crate::i18n::message(lang, &status);
    let expected = crate::i18n::message(lang, "fonts not copied: Mono").replace("Mono", font);
    assert!(shown.contains(&format!("({expected})")), "{shown}");

    for folder in ["/out/card not found", "/out/card is not available", "/out/sample file(s) in draft"] {
        let status = package::package_status(1, Some(folder), "");
        let shown = crate::i18n::message(lang, &status);
        assert_ne!(shown, status);
        assert!(shown.contains(folder), "{shown}");

        let export_status = format!("Exported 1 file to {folder}");
        let shown = crate::i18n::message(lang, &export_status);
        assert_ne!(shown, export_status);
        assert!(shown.contains(folder), "{shown}");

        let export_status = format!("Exported {folder}");
        let shown = crate::i18n::message(lang, &export_status);
        assert_ne!(shown, export_status);
        assert!(shown.contains(folder), "{shown}");
    }
}
