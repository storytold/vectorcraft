//! The Home icon shows the Home screen over open documents; Cmd+N opens the New Document dialog.

use craft::ui::dialog::StandardPrompt;
use serde_json::json;

use crate::tests::panel_harness::Panel;
use crate::{VectorcraftApp, canvas};

fn app_with_doc() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app
}

/// Draw one canvas frame; whether it drew the document (else the Home screen).
fn shows_document(app: &mut VectorcraftApp) -> bool {
    // Only a view this frame lays out counts.
    if let Some(view) = app.view_mut() {
        view.rect = egui::Rect::NOTHING;
    }
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| canvas::show(app, ui));
    out.textures_delta.clear();
    app.canvas_view().is_some()
}

/// Gives the app a context and its window's dialog host, as its first frame does; whether a dialog is open on it.
fn dialogs_open(app: &mut VectorcraftApp, ctx: &egui::Context) -> bool {
    app.ui_ctx = Some(ctx.clone());
    app.dialogs().is_some_and(|host| host.with(|h| !h.open_dialogs().is_empty()))
}

#[test]
fn home_shows_over_open_documents_until_a_document_is_chosen() {
    let mut app = app_with_doc();
    assert!(shows_document(&mut app));
    app.run("app.home", json!({})).unwrap();
    assert!(!shows_document(&mut app), "Home replaces the canvas");
    assert_eq!(app.session.documents().len(), 1, "the document stays open");
    let ctx = crate::testing::ui_context();
    assert!(!dialogs_open(&mut app, &ctx), "Home is not the New Document dialog");
    // Choosing the document's tab returns to it.
    app.ui.home = None;
    assert!(shows_document(&mut app));
    // A new document (from Home's presets, New… or Open) replaces Home too.
    app.run("app.home", json!({})).unwrap();
    app.run("file.new", json!({})).unwrap();
    assert!(shows_document(&mut app));
    assert!(app.ui.home.is_none());
}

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

/// Under the Home screen, Escape with Escape Deselects on keeps the covered document's selection, and Show Guides is
/// off; with the document shown Escape deselects, and with no document open Show Guides is on.
#[test]
fn home_keeps_the_covered_selection_when_escape_deselects_is_on() {
    let mut app = app_with_doc();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.select_tool("selection");
    app.run("prefs.set", json!({"key": "escapeDeselects", "value": true})).unwrap();
    let selection = app.session.active().unwrap().selection.clone();
    assert!(!selection.objects.is_empty());
    app.run("app.home", json!({})).unwrap();
    assert_eq!(crate::menus::shown_state(&app, "view.guides", &json!({})).map(|(enabled, _)| enabled), Some(false));

    let escape = |app: &mut VectorcraftApp| {
        let ctx = crate::testing::ui_context();
        let event = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let raw = egui::RawInput { events: vec![event], focused: true, ..Default::default() };
        crate::testing::part_frame(app, &ctx, raw, |app, ui| crate::shortcuts::escape(app, ui.ctx()));
    };
    escape(&mut app);
    assert_eq!(app.session.active().unwrap().selection, selection, "Escape keeps the covered selection");
    app.ui.home = None;
    escape(&mut app);
    assert!(app.session.active().unwrap().selection.is_empty(), "Escape deselects when the document is shown");

    let empty = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert_eq!(crate::menus::shown_state(&empty, "view.guides", &json!({})).map(|(enabled, _)| enabled), Some(true));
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

/// A Pathfinder panel action makes a compound shape and reveals the document Home covered.
#[test]
fn a_panel_action_reveals_the_changed_document() {
    let mut app = app_with_doc();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("shape.rectangle", json!({"x": 30, "y": 30, "width": 50, "height": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("app.home", json!({})).unwrap();
    assert!(app.ui.home.is_some(), "Home covers the document before the panel action");

    crate::menus::invoke(&mut app, "object.compoundShape.make", json!({"mode": "add"}));

    let d = app.session.active().expect("the document is open");
    assert!(
        d.selection.objects.iter().any(|id| d.doc.node(*id).is_some_and(|node| node.is_compound_shape())),
        "the panel action makes a compound shape"
    );
    assert!(app.ui.home.is_none(), "the changed document is revealed");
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

/// A script that runs while the Home screen covers a document, a slice at a time, shows the document once a slice
/// changes it; a script that changes nothing leaves the Home screen up.
#[test]
fn a_script_that_edits_the_covered_document_shows_it() {
    let mut app = app_with_doc();
    let run = |app: &mut VectorcraftApp, source: &str| {
        app.session.script_frames = true;
        app.run("script.run", json!({"source": source, "name": "c.js"})).unwrap();
        let mut slices = 0;
        while app.session.script_running() {
            assert!(slices < 10_000, "the script ends");
            crate::script_runs::poll(app);
            slices += 1;
        }
    };
    let doc = std::sync::Arc::clone(&app.session.active().expect("the document is open").doc);
    app.run("app.home", json!({})).unwrap();
    run(&mut app, "$.writeln('nothing to change')");
    assert!(app.ui.home.is_some(), "a script that changes nothing leaves the Home screen up");
    assert!(app.session.active().is_some_and(|d| std::sync::Arc::ptr_eq(&d.doc, &doc)));
    run(&mut app, "app.activeDocument.pathItems.rectangle(10, 10, 20, 20);");
    assert!(app.session.active().is_some_and(|d| !std::sync::Arc::ptr_eq(&d.doc, &doc)), "the script drew a rectangle");
    assert!(app.ui.home.is_none() && shows_document(&mut app), "the changed document shows");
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

/// Cmd+Alt+N, pressed through the shortcut handler, makes a document with the settings New
/// Document opens on (the Print category's first preset while Recent is empty, then the first
/// Recent entry), named as the dialog names it, and does not open the dialog.
#[test]
fn cmd_alt_n_makes_a_document_without_the_new_document_dialog() {
    use vectorcraft_doc::ColorMode;
    use vectorcraft_engine::cmd::newdoc;
    let ctx = crate::testing::ui_context();
    let press = |app: &mut VectorcraftApp| {
        // The first frame of a context builds the keymap the key stage reads.
        crate::tests_synthetic::key_frame(app, &ctx, vec![]);
        let modifiers = egui::Modifiers::COMMAND | egui::Modifiers::ALT;
        let ev = |pressed| egui::Event::Key { key: egui::Key::N, physical_key: None, pressed, repeat: false, modifiers };
        // A keyboard's tap: a second press with no release between is a repeat.
        crate::tests_synthetic::key_frame(app, &ctx, vec![ev(true), ev(false)]);
    };
    let made = |app: &VectorcraftApp| {
        let d = &app.session.active().expect("a document").doc;
        let r = d.artboards[0].rect;
        (d.title.clone(), r.width(), r.height(), d.color_mode, d.raster_effects_ppi)
    };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert!(app.session.active().is_none());
    let first = newdoc::category(&app.session, "Print").and_then(|presets| presets.into_iter().next()).expect("a Print preset");
    let name = app.session.peek_untitled();
    press(&mut app);
    assert_eq!(app.session.documents().len(), 1);
    assert!(!dialogs_open(&mut app, &ctx), "the New Document dialog does not open");
    assert_eq!(made(&app), (name, first.width, first.height, ColorMode::Cmyk, 300.0), "the Print category's first preset, as New Document opens on");
    // Then the first Recent entry, the 400 × 300 pt document's settings.
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let name = app.session.peek_untitled();
    press(&mut app);
    assert_eq!(app.session.documents().len(), 3);
    assert!(!dialogs_open(&mut app, &ctx));
    assert_eq!(made(&app), (name, 400.0, 300.0, ColorMode::Rgb, 72.0));
    // Run as a command while a dialog is open, it leaves that dialog open.
    app.run("file.newDialog", json!({})).unwrap();
    assert!(dialogs_open(&mut app, &ctx), "file.newDialog puts its dialog on the host");
    app.run("file.newWithoutDialog", json!({})).unwrap();
    assert_eq!(app.session.documents().len(), 4);
    assert!(dialogs_open(&mut app, &ctx));
}

/// The Home screen of `app` in a window tall enough for its Learn section.
fn home_screen(app: VectorcraftApp) -> Panel {
    let mut home = Panel::new(app, canvas::show);
    home.room(egui::vec2(1000.0, 2400.0));
    home.frame();
    home
}

fn home_with_a_saved_a4() -> (Panel, vectorcraft_engine::cmd::newdoc::DocSettings, vectorcraft_engine::cmd::newdoc::DocSettings) {
    use vectorcraft_engine::cmd::newdoc;

    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let builtin = newdoc::category(&app.session, "Print")
        .and_then(|presets| presets.into_iter().find(|preset| preset.name == "A4"))
        .expect("Print has the built-in A4 preset");
    app.run("file.newPresets.save", json!({"name": "A4", "width": 111, "height": 73})).unwrap();
    let saved = newdoc::find(&app.session, "A4").expect("the saved preset is addressable by name");
    assert_eq!((saved.width, saved.height), (111.0, 73.0));
    assert_ne!((saved.width, saved.height), (builtin.width, builtin.height));
    (home_screen(app), builtin, saved)
}

#[test]
fn home_builtin_template_details_survive_a_saved_name_collision() {
    let (home, builtin, saved) = home_with_a_saved_a4();
    let caption = format!("{}, {}", builtin.name, builtin.size_label());
    assert!(home.shows(&caption), "Home describes the built-in A4 settings, not the saved preset");
    assert!(home.in_view(&caption), "the built-in card is visible");
    assert!(home.shows(&format!("{} (Saved), {}", saved.name, saved.size_label())), "the saved preset has its own card");
}

#[test]
fn home_builtin_template_activation_survives_a_saved_name_collision() {
    let (mut home, builtin, saved) = home_with_a_saved_a4();
    // Activate the real card with either caption, so a wrong description does not hide a wrong action.
    let caption = [format!("{}, {}", builtin.name, builtin.size_label()), format!("{}, {}", saved.name, saved.size_label())]
        .into_iter()
        .find(|caption| home.shows(caption))
        .expect("Home shows an A4 card");
    home.click(&caption);
    let mut app = home.app();
    assert_eq!(app.session.documents().len(), 1, "the card creates one document");
    let doc = &app.session.active().expect("the created document is current").doc;
    let page = doc.artboards[0].rect;
    assert_eq!(
        (page.width(), page.height(), doc.units, doc.color_mode),
        (builtin.width, builtin.height, builtin.units, builtin.color_mode),
        "the Home card creates the built-in A4 document"
    );

    app.run("file.new", json!({"preset": "A4"})).unwrap();
    let doc = &app.session.active().expect("the named preset creates another document").doc;
    let page = doc.artboards[0].rect;
    assert_eq!((page.width(), page.height()), (saved.width, saved.height), "ordinary preset-name lookup still prefers the saved preset");
}

#[test]
fn home_saved_template_activation_uses_the_saved_category() {
    let (mut home, _, saved) = home_with_a_saved_a4();
    let caption = format!("{} (Saved), {}", saved.name, saved.size_label());
    home.click(&caption);
    let app = home.app();
    assert_eq!(app.session.documents().len(), 1);
    let doc = &app.session.active().expect("the saved card makes a document").doc;
    let page = doc.artboards[0].rect;
    assert_eq!((page.width(), page.height(), doc.units, doc.color_mode), (saved.width, saved.height, saved.units, saved.color_mode));
    let (_, params) = app.session.journal.iter().rev().find(|(command, _)| command == "file.new").expect("the saved card journals file.new");
    assert_eq!(params["presetCategory"], "Saved");
    assert_eq!(params["preset"], saved.name);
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

/// The Home screen lists the first recent files (#663); opening one that can't be opened says so.
#[test]
fn home_lists_recent_files_and_a_click_opens_one() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let dir = std::env::temp_dir().join("vectorcraft-home-recent");
    let missing = dir.join("Gone.svg").to_string_lossy().into_owned();
    app.ui.recent_files = (0..9).map(|i| dir.join(format!("Drawing {i}.svg")).to_string_lossy().into_owned()).collect();
    app.ui.recent_files.insert(0, missing);
    // Each row reads its name and then its folder.
    let row = |name: &str| format!("{name}, {}", dir.display());
    let mut home = home_screen(app);
    assert!(home.shows(&row("Gone.svg")) && home.shows(&row("Drawing 4.svg")), "the first recent files are listed");
    assert!(!home.shows(&row("Drawing 5.svg")), "the first six only");
    home.double_click(&row("Gone.svg"));
    let app = home.app();
    assert!(app.session.documents().is_empty());
    assert!(!app.ui.status.is_empty(), "a file that can't be opened says so");
}

/// Removing a recent file on the Home screen removes its resolved path too.
#[test]
fn home_remove_recent_drops_the_resolved_path() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Drawing.svg").to_string_lossy().into_owned();
    std::fs::write(&path, "<svg/>").unwrap();
    crate::io::note_recent(&mut app, &path);
    assert!(app.ui.recent_keys.contains_key(&path));

    let mut home = home_screen(app);
    home.hover(&format!("Drawing.svg, {}", dir.path().display()));
    home.click("Remove Drawing.svg from Recent");
    let app = home.app();
    assert!(!app.ui.recent_files.contains(&path));
    assert!(!app.ui.recent_keys.contains_key(&path));
}

/// The Home screen heads its recent files "Recent Files", in the interface language where the catalog translates it.
#[test]
fn home_heads_the_recent_files_recent_files() {
    use crate::i18n::LangExt as _;
    let shown = |lang: &str| {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        app.session.prefs.interface_language = lang.into();
        app.ui.recent_files = vec![std::env::temp_dir().join("vectorcraft-home-heading").join("Drawing.svg").to_string_lossy().into_owned()];
        home_screen(app)
    };
    let home = shown("en");
    assert!(home.shows("Recent Files"), "the recent files are headed Recent Files");
    assert!(!home.shows("Recent"), "not Recent alone");
    let home = shown("de");
    let de = crate::i18n::Lang::from_code("de").expect("German is registered");
    let german = crate::i18n::tr(de, "Recent Files");
    // Without a German row for Recent Files, the framework's heading stays.
    let heading = if german == "Recent Files" { crate::i18n::tr_id(de, "startScreen.recent", "Recent") } else { german };
    assert!(home.shows(heading), "German shows {heading}");
}

/// The accessible name of the More Settings card: its name, then the line under it.
const MORE_SETTINGS: &str = "More Settings, Custom size and units";

/// Sets the open dialog's `fields` and presses its OK through the control channel, as automation does, then lets the
/// app run the dialog's answer.
fn set_and_confirm(app: &mut VectorcraftApp, ctx: &egui::Context, fields: serde_json::Value) {
    use craft::automation::{ControlRequest, Reply};
    let (req, _) = ControlRequest::new("ui.dialog.set", json!({ "fields": fields }));
    let Reply::Done(r) = crate::control::handle(app, ctx, &req) else { panic!("ui.dialog.set answers at once") };
    assert_eq!(r["ok"], true, "{r}");
    // The confirm answers once the app has run the dialog's answer, in the frames that follow.
    let (req, _) = ControlRequest::new("ui.dialog.confirm", json!({}));
    let _ = crate::control::handle(app, ctx, &req);
    crate::dialogs::host::pump(app, ctx);
    for _ in 0..2 {
        crate::testing::app_frame(app, ctx, egui::RawInput::default());
    }
}

/// "Quickly start a new file" ends with More Settings, after the last preset: it opens the New Document dialog
/// without making a document, and a custom size in inches set there makes that document.
#[test]
fn home_quick_start_ends_with_more_settings_which_opens_new_document() {
    let mut home = home_screen(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    let (last, more) = (home.rect("Social Square Post 1080×1080, 1080 × 1080 px"), home.rect(MORE_SETTINGS));
    let same_row = (more.center().y - last.center().y).abs() < last.height() / 2.0;
    assert!(more.top() >= last.bottom() || (same_row && more.left() >= last.right()), "More Settings follows the last preset: {last:?} {more:?}");
    home.click(MORE_SETTINGS);
    let ctx = home.ctx().clone();
    let mut app = home.app();
    assert!(app.session.documents().is_empty(), "the card makes no document by itself");
    assert!(dialogs_open(&mut app, &ctx), "More Settings opens the New Document dialog");
    set_and_confirm(
        &mut app,
        &ctx,
        json!([{"field": "units", "value": "Inches"}, {"field": "width", "value": 360}, {"field": "height", "value": 504}]),
    );
    let doc = &app.session.active().expect("Create makes the document").doc;
    let r = doc.artboards[0].rect;
    assert_eq!((doc.units, r.width(), r.height()), (vectorcraft_doc::Unit::Inches, 360.0, 504.0), "5 by 7 in");
}

/// More Settings shows an upright page like the Letter preset's, not a landscape box.
#[test]
fn home_more_settings_shows_an_upright_page() {
    let mut home = home_screen(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    let (shapes, _) = home.paint_at(1.0);
    for name in ["Letter, 612 × 792 pt", MORE_SETTINGS] {
        let card = home.rect(name);
        // The page stands inside the card, so it is narrower than the card's own background.
        let upright = shapes.iter().any(|shape| match shape {
            egui::Shape::Rect(r) => {
                card.contains_rect(r.rect) && r.rect.width() < 0.9 * card.width() && r.rect.width() > 20.0 && r.rect.height() > r.rect.width()
            }
            _ => false,
        });
        assert!(upright, "{name} shows an upright page in its card {card:?}");
    }
}

/// More Settings is a card like the presets: focused and opened with Enter, it opens the New Document dialog.
#[test]
fn home_more_settings_opens_new_document_from_the_keyboard() {
    let mut home = home_screen(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    home.focus(MORE_SETTINGS);
    home.key(egui::Key::Enter, egui::Modifiers::NONE);
    let ctx = home.ctx().clone();
    let mut app = home.app();
    assert!(app.session.documents().is_empty());
    assert!(dialogs_open(&mut app, &ctx), "Enter on More Settings opens the New Document dialog");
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

/// A file that is already open is not opened again, however it is asked for: Home › Recent Files,
/// File › Open Recent, File › Open, the Finder and a drop all focus its tab, unsaved edits and all
/// (#3455).
#[test]
fn reopening_an_open_file_focuses_its_tab() {
    let services = crate::Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    let d = std::env::temp_dir().join(format!("vc-home-reopen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("doc.vectorcraft").to_string_lossy().to_string();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 1, "y": 2, "width": 10, "height": 10})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    // An edit not saved yet.
    app.run("shape.rectangle", json!({"x": 20, "y": 2, "width": 10, "height": 10})).unwrap();
    let back = |app: &mut VectorcraftApp| {
        app.run("file.new", json!({})).unwrap();
        assert_eq!(app.session.documents().len(), 2);
    };
    let focused = |app: &VectorcraftApp, how: &str| {
        assert_eq!(app.session.documents().len(), 2, "{how}: no second copy");
        assert_eq!(app.session.active_index(), Some(0), "{how}");
        assert_eq!(app.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 2, "{how}: the unsaved edit is kept");
        app.session.doc().unwrap().uid
    };
    back(&mut app);
    // Home › Recent Files, File › Open Recent, File › Open… and the Finder.
    let r = crate::io::open_reporting(&mut app, &path).unwrap();
    assert_eq!(r["activated"], true);
    let uid = focused(&app, "open_reporting");
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("file.close", json!({})).unwrap();
    back(&mut app);
    // File › Open with a path (an open dialog's answer, `app.open`), and a path spelled differently.
    let other = d.join(".").join("doc.vectorcraft").to_string_lossy().to_string();
    assert_eq!(app.run("file.open", json!({"path": other})).unwrap()["activated"], true);
    assert_eq!(focused(&app, "file.open"), uid);
    app.run("document.activate", json!({"index": 1})).unwrap();
    app.run("file.close", json!({})).unwrap();
    back(&mut app);
    // A drop.
    crate::place::drop_files(&mut app, vec![(crate::place::DropTarget::Open, ("doc.vectorcraft".into(), Some(path.clone()), vec![]))]);
    assert_eq!(focused(&app, "drop"), uid);
    let _ = std::fs::remove_dir_all(d);
}

/// An app with `doc.vectorcraft` saved in a fresh folder `name`, open in the first tab, and an
/// untitled document active in the second → (app, folder, document path).
fn saved_and_another(name: &str) -> (VectorcraftApp, std::path::PathBuf, String) {
    let services = crate::Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    let d = std::env::temp_dir().join(format!("vc-reopen-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("doc.vectorcraft").to_string_lossy().to_string();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    app.run("file.new", json!({})).unwrap();
    assert_eq!((app.session.documents().len(), app.session.active_index()), (2, Some(1)));
    (app, d, path)
}

/// Asking again for a file that is already open moves it to the top of Open Recent, as opening it
/// did, under the spelling asked for, and lists it once.
#[test]
fn reopening_an_open_file_moves_it_to_the_top_of_open_recent() {
    let (mut app, d, path) = saved_and_another("recent");
    let elsewhere = d.join("elsewhere.svg").to_string_lossy().to_string();
    crate::io::note_recent(&mut app, &elsewhere);
    assert_eq!(app.ui.recent_files.first(), Some(&elsewhere));
    assert_eq!(crate::io::open_reporting(&mut app, &path).unwrap()["activated"], true);
    assert_eq!(app.ui.recent_files, [path.clone(), elsewhere.clone()], "the open file comes first");
    crate::io::note_recent(&mut app, &elsewhere);
    let other = d.join(".").join("doc.vectorcraft").to_string_lossy().to_string();
    assert_eq!(app.run("file.open", json!({"path": other})).unwrap()["activated"], true);
    assert_eq!(app.ui.recent_files, [other, elsewhere], "listed once, as asked for");
    let _ = std::fs::remove_dir_all(d);
}

/// With two documents open from one file, asking for the file again stays on the one in front.
#[test]
fn reopening_a_file_open_twice_stays_on_the_copy_in_front() {
    let (mut app, d, path) = saved_and_another("twice");
    app.run("document.open", json!({"path": path})).unwrap();
    assert_eq!((app.session.documents().len(), app.session.active_index()), (3, Some(2)));
    assert_eq!(app.run("file.open", json!({"path": path})).unwrap()["activated"], true);
    assert_eq!((app.session.documents().len(), app.session.active_index()), (3, Some(2)));
    let _ = std::fs::remove_dir_all(d);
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
        answer_dialog(&mut app, options, &[], true);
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

/// Automation confined to a folder can't reach an open document saved outside it (#5369).
#[test]
fn a_confined_open_does_not_reach_an_open_document_outside_its_roots() {
    use vectorcraft_engine::file_access;
    let (mut app, d, path) = saved_and_another("roots");
    let inside = d.join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    let roots = file_access::AutomationRoots::new(&[inside.as_path()], &[]).unwrap();
    assert!(file_access::confine(roots.as_ref(), || app.run("file.open", json!({"path": path}))).is_err());
    assert_eq!((app.session.documents().len(), app.session.active_index()), (2, Some(1)));
    let _ = std::fs::remove_dir_all(d);
}

/// Opens a prompt on the app's window host in a frame, standing in for a dialog that acts on the active document.
fn open_prompt(app: &mut VectorcraftApp, ctx: &egui::Context) {
    app.ui_ctx = Some(ctx.clone());
    let host = app.dialogs().expect("the window's dialog host");
    host.with(|h| h.open(StandardPrompt::custom("A dialog")));
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| host.with(|h| h.run(ui)));
    out.textures_delta.clear();
}

/// Closes the prompt [`open_prompt`] opened, as Cancel would.
fn close_prompt(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let host = app.dialogs().expect("the window's dialog host");
    host.with(|h| h.cancel::<StandardPrompt>(ctx));
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| host.with(|h| h.run(ui)));
    out.textures_delta.clear();
}

/// While a dialog acts on the active document, an open document asked for again comes to the
/// front only once the dialog closes, so the dialog's OK acts on its own document (#5369).
#[test]
fn reopening_while_a_dialog_is_open_waits_for_it_to_close() {
    let (mut app, d, path) = saved_and_another("dialog");
    let ctx = crate::testing::ui_context();
    open_prompt(&mut app, &ctx);
    assert_eq!(crate::io::open_reporting(&mut app, &path).unwrap(), serde_json::Value::Null);
    crate::opening::poll(&mut app);
    assert_eq!((app.session.documents().len(), app.session.active_index()), (2, Some(1)), "still the dialog's document");
    close_prompt(&mut app, &ctx);
    crate::opening::poll(&mut app);
    assert_eq!((app.session.documents().len(), app.session.active_index()), (2, Some(0)));
    let _ = std::fs::remove_dir_all(d);
}

/// Open files asked for while a dialog is open come forward in the order they were last asked
/// for once it closes: one asked for again waits once, under the spelling asked for last, so it
/// ends up active and at the top of Open Recent.
#[test]
fn a_file_asked_for_again_while_a_dialog_is_open_comes_forward_last() {
    let (mut app, d, path) = saved_and_another("queued-recent");
    let other = d.join("other.vectorcraft").to_string_lossy().to_string();
    app.run("file.saveAs", json!({"path": other})).unwrap();
    app.run("file.new", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    open_prompt(&mut app, &ctx);
    let again = d.join(".").join("doc.vectorcraft").to_string_lossy().to_string();
    for asked in [&path, &other, &again] {
        assert_eq!(crate::io::open_reporting(&mut app, asked).unwrap(), serde_json::Value::Null);
    }
    let queued: Vec<&str> = app.opening.activate.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(queued, [other.as_str(), again.as_str()], "the file asked for again waits once, last");
    close_prompt(&mut app, &ctx);
    crate::opening::poll(&mut app);
    assert_eq!((app.session.documents().len(), app.session.active_index()), (3, Some(0)), "the file asked for last is active");
    assert_eq!(app.ui.recent_files, [again, other], "and tops Open Recent, listed once");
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

/// A request replayed from the queue does not drop a newer one: a link asked for first and moved
/// to the file asked for last before the dialog closes still leaves the file asked for last active.
#[cfg(unix)]
#[test]
fn a_replayed_request_keeps_the_newer_ones() {
    let (mut app, d, path) = saved_and_another("replay-keeps-newer");
    let other = d.join("other.vectorcraft").to_string_lossy().to_string();
    let last = d.join("last.vectorcraft").to_string_lossy().to_string();
    app.run("file.saveAs", json!({"path": other})).unwrap();
    app.run("file.new", json!({})).unwrap();
    app.run("file.saveAs", json!({"path": last})).unwrap();
    app.run("file.new", json!({})).unwrap();
    let link = d.join("link.vectorcraft");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let link = link.to_string_lossy().to_string();
    let ctx = crate::testing::ui_context();
    open_prompt(&mut app, &ctx);
    for asked in [&link, &other, &last] {
        assert_eq!(crate::io::open_reporting(&mut app, asked).unwrap(), serde_json::Value::Null);
    }
    assert_eq!(app.opening.activate.len(), 3);
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&last, &link).unwrap();
    close_prompt(&mut app, &ctx);
    crate::opening::poll(&mut app);
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some(last.as_str()), "the file asked for last is active");
    assert_eq!(app.ui.recent_files.first(), Some(&last), "the newest request's spelling tops Open Recent");
    let _ = std::fs::remove_dir_all(d);
}

/// A document asked for under automation roots while a dialog is open comes to the front, or
/// opens again, in those roots once the dialog closes, not in the scope of the frame that runs it
/// (#5369): closed meanwhile and now a link to a file outside the roots, it is not read.
#[cfg(unix)]
#[test]
fn a_queued_reopen_keeps_the_roots_it_was_asked_in() {
    use vectorcraft_engine::file_access;
    let (mut app, d, _) = saved_and_another("queued-roots");
    let (inside, outside) = (d.join("inside"), d.join("outside"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let path = inside.join("doc.vectorcraft").to_string_lossy().to_string();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    let ctx = crate::testing::ui_context();
    open_prompt(&mut app, &ctx);
    let roots = file_access::AutomationRoots::new(&[inside.as_path()], &[]).unwrap();
    assert_eq!(file_access::confine(roots.as_ref(), || crate::io::open_reporting(&mut app, &path)).unwrap(), serde_json::Value::Null);
    // Closed, and its file swapped for a link to one outside the roots.
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    let away = outside.join("doc.vectorcraft");
    std::fs::rename(&path, &away).unwrap();
    std::os::unix::fs::symlink(&away, &path).unwrap();
    close_prompt(&mut app, &ctx);
    crate::opening::poll(&mut app);
    assert_eq!(app.session.documents().len(), 1, "the file outside the roots is not opened");
    let _ = std::fs::remove_dir_all(d);
}

/// A document asked for again while a dialog is open comes to the front in the roots it was asked
/// for in last: asked for first without roots and then confined to a folder, and closed meanwhile
/// and swapped for a link to a file outside that folder, it is not read.
#[cfg(unix)]
#[test]
fn a_queued_reopen_asked_for_again_takes_the_later_roots() {
    use vectorcraft_engine::file_access;
    let (mut app, d, _) = saved_and_another("requeued-roots");
    let (inside, outside) = (d.join("inside"), d.join("outside"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let path = inside.join("doc.vectorcraft").to_string_lossy().to_string();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    let ctx = crate::testing::ui_context();
    open_prompt(&mut app, &ctx);
    assert_eq!(crate::io::open_reporting(&mut app, &path).unwrap(), serde_json::Value::Null);
    let roots = file_access::AutomationRoots::new(&[inside.as_path()], &[]).unwrap();
    assert_eq!(file_access::confine(roots.as_ref(), || crate::io::open_reporting(&mut app, &path)).unwrap(), serde_json::Value::Null);
    assert_eq!(app.opening.activate.len(), 1, "asked for once more, it waits once");
    app.session.execute("file.close", &json!({"index": 0})).unwrap();
    let away = outside.join("doc.vectorcraft");
    std::fs::rename(&path, &away).unwrap();
    std::os::unix::fs::symlink(&away, &path).unwrap();
    close_prompt(&mut app, &ctx);
    crate::opening::poll(&mut app);
    assert_eq!(app.session.documents().len(), 1, "the later request's roots apply, so the file outside them is not opened");
    let _ = std::fs::remove_dir_all(d);
}
