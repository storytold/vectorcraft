//! The Home icon shows the Home screen over open documents; Cmd+N opens the New Document dialog.

use craft::ui::dialog::StandardPrompt;
use serde_json::json;

use crate::tests::panel_harness::Panel;
use crate::{VectorcraftApp, canvas};

include!("../tests/support/tests/home.rs");

/// Home disables commands that need to see the document, including when picked from the palette.
/// File and window commands and plug-in installation stay available. An edit reveals the document.
#[test]
fn home_over_a_document_holds_back_the_commands_that_act_on_it() {
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};

    let mut app = app_with_doc();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("shape.rectangle", json!({"x": 80, "y": 40, "width": 30, "height": 30})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let state = |app: &VectorcraftApp| {
        let d = app.session.active().expect("the document is open");
        (std::sync::Arc::clone(&d.doc), d.history.undo.len())
    };
    let (doc, undo) = state(&app);
    let art = [
        "edit.clear",
        "paint.swap",
        "align.horizontalLeft",
        "ui.recolorDialog",
        "view.zoomIn",
        crate::dialogs::check_spelling::COMMAND,
        "plugin.dialog",
        "transparency.makeOpacityMask",
        "ui.collectForExport",
        "ui.symbolOptions",
        "ui.newLayer",
    ];
    let menu_enabled = |app: &VectorcraftApp, id: &str| crate::menus::shown_state(app, id, &json!({})).map(|(enabled, _)| enabled);
    for id in art {
        assert_eq!(menu_enabled(&app, id), Some(true), "on the document, {id} is on");
    }
    app.run("app.home", json!({})).unwrap();
    for id in art {
        assert_eq!(menu_enabled(&app, id), Some(false), "{id} is off under the Home screen");
    }
    // The menus, the palette and the panels share one availability check, so they agree under the Home screen.
    let mask = "transparency.makeOpacityMask";
    assert!(!crate::menus::enabled(&app, mask), "the Transparency panel's Make Opacity Mask is off under Home");
    assert!(crate::palette::refusal(&app, &CommandRef::new(mask)).is_some(), "the palette holds back Make Opacity Mask");

    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    crate::menus::model::refresh(&mut app, &ctx);
    assert_eq!(app.menus.states.get(&CommandRef::new("edit.clear")).map(|state| state.is_enabled()), Some(false), "the Edit menu's Clear is off");
    let time = ctx.input(|i| i.time);
    let pick = Fired::new(CommandRef::new("edit.clear"), FireSource::Palette, FirePhase::Press, time);
    crate::shortcuts::run_fired(&mut app, &ctx, &pick);
    let (after, after_undo) = state(&app);
    assert!(std::sync::Arc::ptr_eq(&doc, &after) && after_undo == undo, "the palette leaves the covered document alone");
    let key = Fired::new(CommandRef::new("paint.swap"), FireSource::Key, FirePhase::Press, time);
    crate::shortcuts::run_fired(&mut app, &ctx, &key);
    let (after, after_undo) = state(&app);
    assert!(std::sync::Arc::ptr_eq(&doc, &after) && after_undo == undo, "the shortcut leaves the covered document alone");
    let click = Fired::new(CommandRef::new("ui.recolorDialog"), FireSource::Menu, FirePhase::Press, time);
    crate::shortcuts::run_fired(&mut app, &ctx, &click);
    assert!(!app.any_dialog_open(), "the menu leaves Recolor Artwork closed");
    assert!(app.ui.home.is_some(), "the Home screen stays");
    for id in ["file.saveForWeb", "file.close", "document.exportForOffice", "window.newWindow", "ui.installPlugin"] {
        assert_eq!(menu_enabled(&app, id), Some(true), "{id} stays on under the Home screen");
    }
    // A run that changes nothing in the document leaves the Home screen up.
    app.run("tool.select", json!({"tool": "pen"})).unwrap();
    assert!(app.ui.home.is_some(), "choosing a tool keeps the Home screen");
    // The toolbar's proxy runs Swap Fill and Stroke through the app: the document shows with the swap.
    app.run("paint.swap", json!({})).unwrap();
    let (swapped, swapped_undo) = state(&app);
    assert!(!std::sync::Arc::ptr_eq(&doc, &swapped) && swapped_undo == undo + 1, "the swap is one undo step");
    assert!(app.ui.home.is_none() && shows_document(&mut app), "the changed document shows");
    for id in art {
        assert_eq!(menu_enabled(&app, id), Some(true), "back on the document, {id} is on again");
    }
    // A File command that changes the covered document runs, and the document shows with the change.
    app.run("app.home", json!({})).unwrap();
    let (covered, _) = state(&app);
    crate::menus::invoke(&mut app, "file.documentColorMode", json!({"mode": "cmyk"}));
    let (converted, _) = state(&app);
    assert!(!std::sync::Arc::ptr_eq(&covered, &converted), "the document is converted");
    assert!(app.ui.home.is_none(), "the converted document shows");
}

#[test]
fn home_holds_back_edit_original_for_a_selected_link() {
    use vectorcraft_doc::{ImageObject, LinkInfo, Node, NodeKind};

    let mut app = app_with_doc();
    let files = crate::tests_folder::Folder::new("home-edit-original");
    let path = files.file("linked.png", b"linked image");
    let id = app
        .session
        .edit("Place linked image", |doc, _| {
            let image = ImageObject {
                key: "linked-image".into(),
                width: 1,
                height: 1,
                xf: craft_geom::Affine::scale(1.0),
                link: Some(LinkInfo::new(&path)),
                placement: Default::default(),
                pixels: None,
            };
            let id = doc.alloc_id();
            doc.insert(doc.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(image))))?;
            Ok(id.0)
        })
        .unwrap();
    app.run("select.all", json!({})).unwrap();
    crate::addons::select::link_status::refresh(&mut app, 0.0);

    let params = json!({});
    let menu_enabled = |app: &VectorcraftApp, id: &str| crate::menus::shown_state(app, id, &params).map(|(enabled, _)| enabled);
    let list = json!({"links": [{"id": id, "linked": true, "status": "ok"}]});
    assert_eq!(menu_enabled(&app, "links.editOriginal"), Some(true));
    assert!(crate::panels::links::can_edit_original(&app, &list));
    assert!(crate::panels::links::can_go_to(&app, &list));
    app.run("app.home", json!({})).unwrap();
    assert_eq!(menu_enabled(&app, "links.editOriginal"), Some(false));
    assert!(!crate::panels::links::can_edit_original(&app, &list));
    assert!(!crate::panels::links::can_go_to(&app, &list), "Go To Link would change the covered view");
    assert_eq!(menu_enabled(&app, "links.reveal"), Some(true));

    // A double click on a Links row goes to the link without the footer's check: under Home it leaves the covered
    // selection alone.
    app.ui.home = None;
    app.run("select.none", json!({})).unwrap();
    app.run("app.home", json!({})).unwrap();
    crate::panels::links::go_to(&mut app, id);
    assert!(app.session.active().unwrap().selection.is_empty(), "Go To Link leaves the covered selection alone");
    assert!(app.ui.home.is_some());
}

/// Escape under Home leaves full screen mode and preserves the covered selection, document and loaded Place cursor.
#[test]
fn home_escape_leaves_full_screen_with_the_place_cursor_loaded() {
    let mut app = app_with_doc();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let file = json!({"name": "note.txt", "dataBase64": vectorcraft_format::base64_encode(b"A note")});
    app.run("file.place.queue", json!({"files": [file]})).unwrap();
    assert_eq!(app.session.tool_options()["count"], 1);
    app.run("view.screenMode", json!({"mode": 1})).unwrap();
    app.run("app.home", json!({})).unwrap();
    assert_eq!(app.ui.screen_mode, 1);
    assert!(crate::menus::home_covers_document(&app));
    let covered = app.session.active().unwrap();
    let doc = std::sync::Arc::clone(&covered.doc);
    let selection = covered.selection.clone();
    assert!(!selection.objects.is_empty());

    let ctx = crate::testing::ui_context();
    let event = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    let raw = egui::RawInput { events: vec![event], focused: true, ..Default::default() };
    crate::testing::part_frame(&mut app, &ctx, raw, |app, ui| crate::shortcuts::escape(app, ui.ctx()));

    assert_eq!(app.ui.screen_mode, 0);
    assert!(crate::menus::home_covers_document(&app));
    let covered = app.session.active().unwrap();
    assert_eq!(covered.selection, selection);
    assert!(std::sync::Arc::ptr_eq(&covered.doc, &doc));
    assert_eq!(app.session.tool_options()["count"], 1, "Escape keeps the Place cursor loaded");
}

/// A change made to the covered document outside the app's commands (here straight through the session) shows the
/// document at the next frame; a frame with no change leaves the Home screen up.
#[test]
fn a_frame_reveals_a_document_edited_through_the_session() {
    let mut app = app_with_doc();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("app.home", json!({})).unwrap();
    let ctx = egui::Context::default();
    app.tick(&ctx);
    assert!(app.ui.home.is_some() && !shows_document(&mut app), "an unchanged document stays covered");
    app.session.execute("paint.swap", &json!({})).unwrap();
    app.tick(&ctx);
    assert!(app.ui.home.is_none() && shows_document(&mut app), "the next frame shows the changed document");
    assert!(app.ui.home_document.is_none(), "the covered copy is dropped once the Home screen closes");
}

/// Entering opacity mask editing under the Home screen shows the document, though it leaves nothing to save, and so
/// does leaving it.
#[test]
fn entering_and_leaving_mask_editing_reveal_the_document() {
    let mut app = app_with_doc();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("shape.ellipse", json!({"x": 20, "y": 20, "width": 20, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let mask = json!({"id": app.run("transparency.makeOpacityMask", json!({})).unwrap()["id"]});
    for (command, params) in [("transparency.editOpacityMask", mask), ("transparency.stopEditingOpacityMask", json!({}))] {
        app.run("app.home", json!({})).unwrap();
        assert!(app.ui.home.is_some());
        app.run(command, params).unwrap();
        assert!(app.ui.home.is_none() && shows_document(&mut app), "{command} shows the document");
    }
}

/// General › Show The Home Screen When No Documents Are Open (#394): off, an app with no document
/// shows an empty window instead of the Home screen, and the Home button still opens it.
#[test]
fn home_screen_without_documents_follows_its_preference() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert!(app.session.active().is_none());
    assert!(crate::menus::home_showing(&app), "Home with no document open (the default)");
    assert!(!shows_document(&mut app));
    app.session.execute("prefs.set", &json!({"key": "showHomeScreen", "value": false})).unwrap();
    assert!(!crate::menus::home_showing(&app), "off: an empty window, the Home button isn't lit");
    assert!(!shows_document(&mut app));
    app.run("app.home", json!({})).unwrap();
    assert!(crate::menus::home_showing(&app), "the Home button still shows the Home screen");
    app.run("file.new", json!({})).unwrap();
    assert!(shows_document(&mut app));
    assert!(app.ui.home.is_none());
    app.run("file.close", json!({})).unwrap();
    assert!(app.session.active().is_none());
    assert!(!crate::menus::home_showing(&app), "closing the last document leaves the window empty");
    app.session.execute("prefs.set", &json!({"key": "showHomeScreen", "value": true})).unwrap();
    assert!(crate::menus::home_showing(&app), "on again: Home");
}

/// Where one frame of the whole window `size` big painted Home's title, after `events`.
fn home_title_after(app: &mut VectorcraftApp, ctx: &egui::Context, size: egui::Vec2, events: Vec<egui::Event>) -> egui::Rect {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), events, ..Default::default() };
    let out = crate::testing::app_frame(app, ctx, raw);
    let titles: Vec<egui::Rect> = crate::tests_labels::painted_shapes(&out.shapes)
        .into_iter()
        .filter_map(|(shape, transform, _)| match shape {
            egui::Shape::Text(t) if t.galley.text() == "Welcome to VectorCraft" => Some(transform * t.visual_bounding_rect()),
            _ => None,
        })
        .collect();
    assert_eq!(titles.len(), 1, "Home paints its title once: {titles:?}");
    titles[0]
}

/// How far a wheel turned to the end over Home's title moves the title, with no recent files in a window `size` big.
fn home_title_moved_by_a_wheel(size: egui::Vec2) -> f32 {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        home_title_after(&mut app, &ctx, size, vec![]);
    }
    assert!(crate::menus::home_showing(&app), "Home with no document open");
    let before = home_title_after(&mut app, &ctx, size, vec![]);
    home_title_after(&mut app, &ctx, size, vec![egui::Event::PointerMoved(before.center())]);
    home_title_after(&mut app, &ctx, size, vec![craft::ui::testing::pointer::wheel(-2000.0)]);
    let mut after = before;
    for _ in 0..3 {
        after = home_title_after(&mut app, &ctx, size, vec![]);
    }
    after.top() - before.top()
}

/// At the app's default window size, Home's column fits the canvas view, so the page has no room to scroll and shows no
/// scroll bar beside the docks: a wheel leaves the title where it is. In a smaller window, where the Learn cards stand
/// two by two and the column is taller than the view, the page scrolls.
#[test]
fn home_scrolls_only_when_its_column_is_taller_than_the_window() {
    let moved = home_title_moved_by_a_wheel(egui::vec2(1440.0, 900.0));
    assert!(moved.abs() < 0.5, "at 1440 by 900 the column fits, so the page does not scroll: moved {moved}");
    let moved = home_title_moved_by_a_wheel(egui::vec2(1280.0, 800.0));
    assert!(moved < -1.0, "at 1280 by 800 the column is taller than the view, so the page scrolls: moved {moved}");
}

/// Home's Open while a file dialog is still open (a window the system may have placed out of sight)
/// says so in the status bar and asks for no second picker; once the first answers, Open asks again
/// (#6160).
#[test]
fn home_open_while_a_file_dialog_is_open_says_so() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let picker = crate::tests::picks::scripted(&mut app);
    let mut home = home_screen(app);
    home.click("Open");
    assert_eq!(picker.requests().len(), 1);
    assert!(home.app().ui.status.is_empty());
    home.click("Open");
    assert_eq!(picker.requests().len(), 1, "no second picker waits behind the first");
    assert_eq!(home.app().ui.status, crate::file_asks::busy());
    picker.cancel();
    crate::file_asks::poll(&mut home.app());
    home.click("Open");
    assert_eq!(picker.requests().len(), 2, "Open asks again once the first dialog answered");
}

/// The Home screen has a Learn section: every tutorial of the Learn panel under its skill. A
/// tutorial shows the Learn panel at its steps and no document is opened; the Quick skill guide
/// shows its list of skills.
#[test]
fn home_has_a_learn_section_that_opens_the_learn_panel() {
    use crate::panels::learn::{self, Tab, View, catalog};
    let mut home = home_screen(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    assert!(home.shows("Learn"));
    for skill in catalog::SKILLS {
        assert!(home.shows(skill.title), "{} is shown", skill.title);
        for tutorial in skill.tutorials {
            assert!(home.shows(tutorial.title), "{} is shown", tutorial.title);
        }
    }
    assert!(!learn::visible(&home.app()), "the panel is not shown before a choice");
    home.click("Draw paths with the Pen");
    let app = home.app();
    assert!(learn::visible(&app), "a tutorial shows the Learn panel");
    assert_eq!(app.ui.learn, View { tab: Tab::Skills, skill: Some("draw"), tutorial: Some("pen-paths") });
    assert!(app.session.documents().is_empty(), "no document is opened");
    assert!(crate::menus::home_showing(&app), "Home stays");
    drop(app);
    home.click("Quick skill guide");
    assert_eq!(home.app().ui.learn, View { tab: Tab::Skills, skill: None, tutorial: None }, "the guide shows the list of skills");
}

/// Home shown over open documents has the Learn section too; a tutorial chosen there leaves the
/// documents and the active one as they are.
#[test]
fn home_learn_section_over_open_documents_leaves_them_as_they_are() {
    use crate::panels::learn::{self, Tab, View};
    let mut app = app_with_doc();
    app.run("file.new", json!({})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("app.home", json!({})).unwrap();
    let mut home = home_screen(app);
    home.click("Add a gradient");
    let app = home.app();
    assert!(learn::visible(&app));
    assert_eq!(app.ui.learn, View { tab: Tab::Skills, skill: Some("color"), tutorial: Some("gradient") });
    assert_eq!((app.session.documents().len(), app.session.active_index()), (2, Some(0)), "the documents stay as they are");
    assert!(crate::menus::home_showing(&app), "Home stays over the documents");
}

/// A file converted into an untitled document is not converted again either: Home › Recent Files,
/// File › Open Recent, File › Open, the Finder and a drop bring that document to the front, unsaved
/// edits and all, and wait for an open dialog as for any other open file.
#[test]
fn reopening_a_converted_file_focuses_its_tab() {
    let (mut app, d, _) = saved_and_another("converted");
    let path = d.join("photo.png").to_string_lossy().to_string();
    std::fs::write(&path, crate::placing::tests::wide_gamut_png()).unwrap();
    crate::io::open_path(&mut app, &path).unwrap();
    assert_eq!((app.session.documents().len(), app.session.active_index()), (3, Some(2)));
    assert_eq!(app.session.doc().unwrap().path, None, "Save asks for a name");
    app.run("shape.rectangle", json!({"x": 1, "y": 2, "width": 5, "height": 5})).unwrap();
    let edited = app.session.doc().unwrap().doc.clone();
    let focused = |app: &mut VectorcraftApp, how: &str| {
        assert_eq!((app.session.documents().len(), app.session.active_index()), (3, Some(2)), "{how}: no second copy");
        assert!(app.session.doc().unwrap().doc == edited, "{how}: the unsaved edit is kept");
        app.run("document.activate", json!({"index": 0})).unwrap();
    };
    focused(&mut app, "opened");
    assert_eq!(crate::io::open_reporting(&mut app, &path).unwrap()["activated"], true);
    focused(&mut app, "open_reporting");
    assert_eq!(app.run("file.open", json!({"path": path})).unwrap()["activated"], true);
    focused(&mut app, "file.open");
    crate::place::drop_files(&mut app, vec![(crate::place::DropTarget::Open, ("photo.png".into(), Some(path.clone()), vec![]))]);
    focused(&mut app, "drop");
    let ctx = crate::testing::ui_context();
    open_prompt(&mut app, &ctx);
    assert_eq!(crate::io::open_reporting(&mut app, &path).unwrap(), serde_json::Value::Null);
    crate::opening::poll(&mut app);
    assert_eq!((app.session.documents().len(), app.session.active_index()), (3, Some(0)), "still the dialog's document");
    close_prompt(&mut app, &ctx);
    crate::opening::poll(&mut app);
    focused(&mut app, "after the dialog");
    let _ = std::fs::remove_dir_all(d);
}

/// Writes `bytes` to `path` with a modification time `minutes` after a fixed one in 2023.
fn write_dated(path: &str, bytes: &[u8], minutes: u64) {
    std::fs::write(path, bytes).unwrap();
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + 60 * minutes);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}

/// A file replaced by one of the same size between the read of its bytes and their decoding is read
/// again when it is asked for again: the document shows what it held before. At once, on the job that
/// decodes it, and for a program that answers no question.
#[test]
fn reopening_a_converted_file_replaced_as_it_was_read_reads_it_again() {
    type Open = fn(&mut VectorcraftApp, &str);
    let at_once: Open = |app, path| {
        crate::io::open_file(app, path, false).unwrap();
    };
    let on_a_job: Open = |app, path| {
        crate::opening::tests::with_threads(|| {
            crate::io::open_file(app, path, true).unwrap();
            crate::opening::tests::open_ready(app);
        });
    };
    let unasked: Open = |app, path| {
        crate::io::open_unasked(app, path).unwrap();
    };
    for (how, open) in [("at-once", at_once), ("job", on_a_job), ("unasked", unasked)] {
        for replaced in [false, true] {
            let (mut app, d, _) = saved_and_another(&format!("replaced-{how}-{replaced}"));
            let path = d.join("photo.png").to_string_lossy().to_string();
            write_dated(&path, &crate::placing::tests::wide_gamut_png(), 1);
            app.services.read = Some(Box::new(move |p: &str| {
                let read = std::fs::read(p).map_err(|e| e.to_string())?;
                if replaced {
                    write_dated(p, &read, 2);
                }
                Ok(read)
            }));
            open(&mut app, &path);
            assert_eq!(app.session.documents().len(), 3, "{how}, replaced: {replaced}");
            open(&mut app, &path);
            assert_eq!(app.session.documents().len(), if replaced { 4 } else { 3 }, "{how}, replaced: {replaced}");
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

/// A `.ai` replaced while Import PDF asks about its pages is read again when it is asked for again.
#[test]
fn reopening_a_converted_file_replaced_while_its_options_were_asked_reads_it_again() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let pages = pdf(&[PdfPage::new(300.0, 50.0, ""), PdfPage::new(400.0, 50.0, "")], None);
    for replaced in [false, true] {
        let (app, d, _) = saved_and_another(&format!("replaced-asked-{replaced}"));
        let mut app = crate::testing::windowed(app);
        let ctx = app.ui_ctx.clone().unwrap();
        // The dialog then gives the Text As preference, which is no import option of this file.
        app.run("prefs.set", json!({"key": "pdfTextAsForAi", "value": true})).unwrap();
        let path = d.join("two.ai").to_string_lossy().to_string();
        write_dated(&path, &pages, 1);
        crate::io::open_file(&mut app, &path, false).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        let options = open_dialogs(&app).pop().expect("Import PDF is asked").id;
        if replaced {
            write_dated(&path, &pages, 2);
        }
        // All checks Import PDF Pages as Links, an import option; without it OK gives none.
        answer_dialog(&mut app, options, &[("linkPages", json!(false))], true);
        assert_eq!(app.session.documents().len(), 3);
        crate::io::open_file(&mut app, &path, false).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(open_dialogs(&app).len(), usize::from(replaced), "asked again, replaced: {replaced}");
        let _ = std::fs::remove_dir_all(d);
    }
}

/// A file that asks for import options asks again while a document opened with them is open: other
/// options give another document.
#[test]
fn a_file_opened_with_import_options_asks_for_them_again() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let (app, d, _) = saved_and_another("options");
    let mut app = crate::testing::windowed(app);
    let ctx = app.ui_ctx.clone().unwrap();
    let path = d.join("notes.txt").to_string_lossy().to_string();
    std::fs::write(&path, "one two").unwrap();
    for opened in 3..=4 {
        crate::io::open_file(&mut app, &path, false).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        let options = open_dialogs(&app).pop().expect("Text Import Options is asked").id;
        answer_dialog(&mut app, options, &[], true);
        assert_eq!(app.session.documents().len(), opened);
    }
    let _ = std::fs::remove_dir_all(d);
}

/// A document opened at once, by path or dropped with its bytes, goes on Open Recent with one note
/// of its path, not one from the open and another from its caller.
#[test]
fn a_document_opened_at_once_is_noted_once() {
    let d = std::env::temp_dir().join(format!("vc-noted-once-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("drawing.svg").to_string_lossy().to_string();
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>";
    std::fs::write(&path, svg).unwrap();
    let services = crate::Services { read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))), ..Default::default() };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    crate::io::RECENT_NOTES.set(0);
    let r = crate::io::open_file(&mut app, &path, false).unwrap();
    assert!(r["index"].is_u64(), "the document opened at once: {r}");
    assert_eq!((crate::io::RECENT_NOTES.get(), app.ui.recent_files.as_slice()), (1, std::slice::from_ref(&path)), "File › Open");
    // A drop with no file reader opens the bytes it brings.
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    crate::io::RECENT_NOTES.set(0);
    crate::place::drop_files(&mut app, vec![(crate::place::DropTarget::Open, ("drawing.svg".into(), Some(path.clone()), svg.to_vec()))]);
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!((crate::io::RECENT_NOTES.get(), app.ui.recent_files.as_slice()), (1, std::slice::from_ref(&path)), "a drop");
    // A dropped file that opens as no document is noted by the drop.
    let script = d.join("check.jsx").to_string_lossy().to_string();
    std::fs::write(&script, "alert('hi');\n").unwrap();
    crate::io::RECENT_NOTES.set(0);
    crate::place::drop_files(
        &mut app,
        vec![(crate::place::DropTarget::Open, ("check.jsx".into(), Some(script.clone()), b"alert('hi');\n".to_vec()))],
    );
    assert_eq!((crate::io::RECENT_NOTES.get(), app.ui.recent_files.first()), (1, Some(&script)), "a dropped script");
    let _ = std::fs::remove_dir_all(d);
}

/// With or without background opening, a file with import options goes on Open Recent once
/// when its options are confirmed and it opens. Canceling leaves Open Recent empty.
#[test]
fn a_file_asking_import_options_is_noted_once_it_opens() {
    use crate::tests::picks::{answer_dialog, cancel_dialog, open_dialogs};
    let d = std::env::temp_dir().join(format!("vc-noted-options-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("notes.txt").to_string_lossy().to_string();
    std::fs::write(&path, "one two").unwrap();
    for (background, confirm) in [(false, false), (false, true), (true, false), (true, true)] {
        let services = crate::Services { read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))), ..Default::default() };
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
        let ctx = app.ui_ctx.clone().unwrap();
        crate::io::RECENT_NOTES.set(0);
        crate::io::open_file(&mut app, &path, background).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        let options = open_dialogs(&app).pop().expect("Text Import Options is asked").id;
        assert_eq!((crate::io::RECENT_NOTES.get(), app.ui.recent_files.len()), (0, 0), "not noted while its options are asked");
        if confirm {
            answer_dialog(&mut app, options, &[], true);
            assert_eq!(app.session.documents().len(), 1);
            assert_eq!((crate::io::RECENT_NOTES.get(), app.ui.recent_files.as_slice()), (1, std::slice::from_ref(&path)), "confirmed");
        } else {
            cancel_dialog(&mut app, options);
            assert_eq!(app.session.documents().len(), 0);
            assert_eq!((crate::io::RECENT_NOTES.get(), app.ui.recent_files.len()), (0, 0), "canceled");
        }
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Home shown over the document asked for gives way to it, as it does to any other tab (#5369).
#[test]
fn reopening_the_active_document_closes_home() {
    let (mut app, d, path) = saved_and_another("home");
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("app.home", json!({})).unwrap();
    assert!(crate::menus::home_showing(&app));
    assert_eq!(crate::io::open_reporting(&mut app, &path).unwrap()["activated"], true);
    assert!(!crate::menus::home_showing(&app));
    let _ = std::fs::remove_dir_all(d);
}

/// A file asked for again after a dialog closes brings the earlier files forward first, then
/// becomes active and tops Open Recent under its latest spelling before the request returns.
#[test]
fn a_file_asked_for_again_after_a_dialog_closes_comes_forward_last() {
    let (mut app, d, path) = saved_and_another("queued-after-dialog");
    let other = d.join("other.vectorcraft").to_string_lossy().to_string();
    app.run("file.saveAs", json!({"path": other})).unwrap();
    app.run("file.new", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    open_prompt(&mut app, &ctx);
    for asked in [&other, &path] {
        assert_eq!(crate::io::open_reporting(&mut app, asked).unwrap(), serde_json::Value::Null);
    }
    close_prompt(&mut app, &ctx);
    let again = d.join(".").join("doc.vectorcraft").to_string_lossy().to_string();
    crate::io::RECENT_NOTES.set(0);
    let result = app.run("file.open", json!({"path": again})).unwrap();
    assert_eq!(result["activated"], true);
    assert_eq!(result["index"], 0);
    assert!(app.opening.activate.is_empty());
    assert_eq!((app.session.documents().len(), app.session.active_index()), (3, Some(0)), "the file asked for last is active");
    let recent = [again, other];
    assert_eq!(app.ui.recent_files, recent, "the other file came forward first");
    assert_eq!(crate::io::RECENT_NOTES.get(), 2, "each file came forward once");
    crate::opening::poll(&mut app);
    assert!(app.opening.activate.is_empty());
    assert_eq!(app.session.active_index(), Some(0));
    assert_eq!(app.ui.recent_files, recent);
    assert_eq!(crate::io::RECENT_NOTES.get(), 2);
    let _ = std::fs::remove_dir_all(d);
}

/// While only the notice about an update is open, a program that controls the window brings an open file to the front and
/// reopens a closed document. The same requests of a person wait for the notice or are refused.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_program_shows_an_open_file_and_reopens_a_closed_one_behind_the_update_notice() {
    let (mut app, d, path) = saved_and_another("behind-the-update-notice");
    let other = d.join("other.vectorcraft").to_string_lossy().to_string();
    app.run("file.saveAs", json!({"path": other})).unwrap();
    app.run("file.close", json!({})).unwrap();
    app.run("file.new", json!({})).unwrap();
    let waiting = d.join("waiting.vectorcraft").to_string_lossy().to_string();
    app.run("file.saveAs", json!({"path": waiting})).unwrap();
    let mut app = crate::testing::windowed(app);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::updates_ui::show_prompt_for_test(&app);
    crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());

    for asked in [&path, &waiting] {
        assert_eq!(crate::io::open_reporting(&mut app, asked).unwrap(), serde_json::Value::Null);
    }
    assert_eq!(app.opening.activate.len(), 2);
    assert!(app.run("file.reopenClosed", json!({})).is_err_and(|e| e.contains("Answer the open question first")));
    assert_eq!((app.session.documents().len(), app.session.active_index()), (2, Some(1)));

    let by_program = |app: &mut VectorcraftApp, method: &str, params: serde_json::Value| {
        app.with_request_origin(|app| crate::testing::control_reply(app, method, params)).unwrap()["result"].take()
    };
    let shown = by_program(&mut app, "app.open", json!({"path": path}));
    assert_eq!((&shown["activated"], &shown["index"]), (&json!(true), &json!(0)), "{shown}");
    assert_eq!(app.session.active_index(), Some(0));
    let queued: Vec<&str> = app.opening.activate.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(queued, [waiting.as_str()]);

    let reopened = by_program(&mut app, "engine.execute", json!({"command": "file.reopenClosed", "params": {}}));
    let front = app.session.active().unwrap();
    assert_eq!((app.session.documents().len(), front.path.as_deref()), (3, Some(other.as_str())), "{reopened}");
    assert_eq!(crate::tests::picks::open_dialogs(&app).len(), 1, "the notice stays");
    let _ = std::fs::remove_dir_all(d);
}

/// Reopening a document during a script returns the activation error and keeps the queued request.
#[test]
fn reopening_while_a_script_runs_returns_busy_and_preserves_the_queue() {
    let (mut app, d, path) = saved_and_another("queued-during-script");
    let other = d.join("other.vectorcraft").to_string_lossy().to_string();
    app.run("file.saveAs", json!({"path": other})).unwrap();
    app.run("file.new", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    open_prompt(&mut app, &ctx);
    assert_eq!(crate::io::open_reporting(&mut app, &other).unwrap(), serde_json::Value::Null);
    close_prompt(&mut app, &ctx);

    app.session.script_frames = true;
    app.run("script.run", json!({"source": "$.writeln('running')", "name": "queued-open.js"})).unwrap();
    assert!(app.session.script_running());
    assert!(crate::opening::may_switch(&mut app));

    for asked in [&path, &other] {
        assert_eq!(app.run("file.open", json!({"path": asked})).unwrap_err(), vectorcraft_engine::SCRIPT_BUSY);
        let queued: Vec<&str> = app.opening.activate.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(queued, [other.as_str()]);
    }
    let _ = std::fs::remove_dir_all(d);
}
