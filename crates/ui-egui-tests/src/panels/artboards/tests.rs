use super::*;
use serde_json::Value;
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/panels/artboards/tests.rs");

/// The window does not give a batch with `discard: true` the active artboard, which that batch refuses,
/// so the commands a canceled panel preview dropped replay in the window as they do headless.
#[test]
fn a_discarding_batch_runs_in_the_window() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points", "artboards": 2})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let batch = json!({"discard": true, "preview": {"command": "object.move", "params": {"dx": 5}}, "commands": [{"command": "edit.copy"}]});
    app.run("command.batch", batch).unwrap();
    assert_eq!(app.session.active().unwrap().doc, doc, "the preview is canceled");
}

/// With the Artboard tool selecting several artboards, Paste in Place, in Front and in Back put a
/// copy of the copied object on each, where it was on the artboard it was copied from; with one
/// selected, on the active one.
#[test]
fn in_place_pastes_put_a_copy_on_each_artboard_the_artboard_tool_selects() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 150, "artboards": 3})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect.origin()).collect();
    let r = app.run("shape.rectangle", json!({"x": boards[0].x + 10.0, "y": boards[0].y + 20.0, "width": 5, "height": 5})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [r]})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.select_tool("artboard");
    let offset = craft_geom::Vec2::new(10.0, 20.0);
    let pasted = |app: &mut VectorcraftApp, id: &str| -> Vec<craft_geom::Point> {
        let r = app.run(id, json!({})).unwrap();
        let doc = &app.session.active().unwrap().doc;
        r["ids"].as_array().unwrap().iter().map(|i| doc.bounds_of(&[vectorcraft_doc::NodeId(i.as_u64().unwrap())], false).unwrap().origin()).collect()
    };
    for id in ["edit.pasteInPlace", "edit.pasteInFront", "edit.pasteInBack"] {
        app.run("tool.setOption", json!({"key": "selected", "value": [2, 0]})).unwrap();
        assert_eq!(pasted(&mut app, id), [boards[0] + offset, boards[2] + offset], "{id}");
        app.run("tool.setOption", json!({"key": "selected", "value": [1]})).unwrap();
        assert_eq!(pasted(&mut app, id), [boards[1] + offset], "{id}: the active artboard");
    }
}

/// The Artboard tool's canvas menu lists the public page's entries in the page's order, with
/// nothing for objects or the view; another tool's menu lists none of them.
#[test]
fn the_artboard_tools_menu_lists_the_pages_entries_in_order() {
    let mut app = menu_app(3);
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.session.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(
        menu_labels(&crate::menus::context_items(&app)),
        [
            "Cut",
            "Copy",
            "Paste",
            "Undo",
            "Redo",
            "New Artboard",
            "Duplicate Artboards",
            "Rename",
            "Delete Artboards",
            "Delete Empty Artboards",
            "Select All Artboards",
            "Lock Artboards",
            "Rearrange",
            "Fit to Artwork Bounds",
            "Switch Orientation",
            "Artboard Options",
            "Export",
        ]
    );
    app.select_tool("selection");
    let items = crate::menus::context_items(&app);
    let other = menu_labels(&items);
    for label in
        ["New Artboard", "Duplicate Artboards", "Delete Artboards", "Select All Artboards", "Lock Artboards", "Rearrange", "Switch Orientation"]
    {
        assert!(!other.contains(&label), "{label} in {other:?}");
    }
}

/// An entry whose command can't run is left out: Cut with every artboard selected, or a locked one;
/// Delete Artboards in a document of one; Select All Artboards with all selected; Fit to Artwork
/// Bounds without art; Switch Orientation on a square artboard. Rearrange lays out the one selected
/// artboard.
#[test]
fn the_artboard_tools_menu_leaves_out_what_cannot_run() {
    let shown = |app: &VectorcraftApp, label: &str| menu_labels(&crate::menus::context_items(app)).contains(&label);
    let mut app = menu_app(1);
    for label in ["Cut", "Delete Artboards", "Delete Empty Artboards", "Select All Artboards", "Fit to Artwork Bounds"] {
        assert!(!shown(&app, label), "{label} with one empty artboard");
    }
    assert!(shown(&app, "Copy") && shown(&app, "Switch Orientation") && shown(&app, "Rearrange"));
    app.session.execute("artboard.setProps", &json!({"index": 0, "width": 50})).unwrap();
    assert!(!shown(&app, "Switch Orientation"), "a square artboard");

    let mut app = menu_app(2);
    app.session.set_tool_option("selected", &json!([0, 1]));
    assert!(!shown(&app, "Cut"), "every artboard selected");
    assert!(!shown(&app, "Select All Artboards"));
    app.session.set_tool_option("selected", &json!([1]));
    app.session.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    for label in ["Cut", "Delete Artboards", "Switch Orientation"] {
        assert!(!shown(&app, label), "{label} on a locked artboard");
    }
    assert!(shown(&app, "Rename"), "a locked artboard can be renamed");
}

/// Cut and Copy from the menu take the selected artboards, in one undo step for the cut.
#[test]
fn the_artboard_tools_menu_cuts_and_copies_the_selected_artboards() {
    let mut app = menu_app(4);
    app.session.set_tool_option("selected", &json!([1, 2]));
    app.view_mut().unwrap().artboard = 1;
    choose(&mut app, "Copy");
    assert_eq!(board_names(&app).len(), 4);
    assert_eq!(app.session.clipboard.artboards.len(), 2);
    let steps = undo_steps(&app);
    choose(&mut app, "Cut");
    assert_eq!(board_names(&app), ["Artboard 1", "Artboard 4"]);
    assert_eq!(undo_steps(&app), steps + 1, "one undo step");
}

/// The menu's Cut and Copy record which artboards they took, so a replay in a new session, where
/// the Artboard tool isn't chosen, acts on the same artboards.
#[test]
fn the_artboard_tools_menu_replays_its_cut_and_copy_in_a_new_session() {
    let mut app = menu_app(4);
    app.session.set_tool_option("selected", &json!([1, 2]));
    app.view_mut().unwrap().artboard = 1;
    choose(&mut app, "Copy");
    let (cmd, p) = app.session.journal.last().unwrap().clone();
    assert_eq!((cmd.as_str(), &p["selectedArtboards"]), ("artboard.copy", &json!([1, 2])));
    choose(&mut app, "Cut");
    let (cmd, p) = app.session.journal.last().unwrap().clone();
    assert_eq!((cmd.as_str(), &p["selectedArtboards"]), ("artboard.cut", &json!([1, 2])));
    let mut replay = Session::new();
    for (id, p) in &app.session.journal {
        replay.execute(id, p).unwrap();
    }
    let names: Vec<String> = replay.active().unwrap().doc.artboards.iter().map(|a| a.name.clone()).collect();
    assert_eq!(names, ["Artboard 1", "Artboard 4"]);
    assert_eq!(replay.clipboard.artboards.len(), 2);
}

/// Fit to Artwork Bounds fits the selected artboards only, in one undo step, and Undo from the menu
/// takes the step back.
#[test]
fn the_artboard_tools_menu_fits_the_selected_artboards_and_undoes() {
    let mut app = menu_app(2);
    let rects = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let before = rects(&app);
    let on = |r: craft_geom::Rect| json!({"x": r.x0 + 10.0, "y": r.y0 + 10.0, "width": 20, "height": 20});
    app.session.execute("shape.rectangle", &on(before[0])).unwrap();
    app.session.execute("shape.rectangle", &on(before[1])).unwrap();
    app.session.set_tool_option("selected", &json!([1]));
    app.view_mut().unwrap().artboard = 1;
    let steps = undo_steps(&app);
    choose(&mut app, "Fit to Artwork Bounds");
    let fitted = rects(&app);
    assert_eq!(fitted[0], before[0], "the artboard that isn't selected stays");
    assert_eq!((fitted[1].width(), fitted[1].height()), (21.0, 21.0), "the rectangle with its 1 pt stroke");
    assert_eq!(undo_steps(&app), steps + 1, "one undo step");
    choose(&mut app, "Undo");
    assert_eq!(rects(&app), before);
}

/// A lock entry lists only the artboards it changes and is left out when it has none, so it never
/// records an undo step that changes nothing.
#[test]
fn the_artboard_tools_lock_entries_have_something_to_change() {
    let mut app = menu_app(2);
    app.session.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let items = crate::menus::context_items(&app);
    let subs = |menu: &str| match items.iter().find(|i| label_of(i) == menu && !children_of(i).is_empty()) {
        Some(sub) => menu_labels(children_of(sub)),
        None => vec![],
    };
    assert_eq!(subs("Lock Artboards"), ["Lock All Except Selected"], "only the unselected artboard can be locked");
    assert_eq!(subs("Unlock Artboards"), ["Unlock Selected"], "only the selected artboard can be unlocked");
}

/// `artboard.selectAll` chooses the Artboard tool first when another tool is in use, and fails
/// without a document.
#[test]
fn select_all_artboards_chooses_the_tool_and_needs_a_document() {
    let mut app = menu_app(2);
    app.select_tool("selection");
    assert_eq!(app.run("artboard.selectAll", json!({})).unwrap()["selected"], json!([0, 1]));
    assert_eq!(app.session.tool_id(), "artboard");
    let mut empty = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    assert_eq!(empty.run("artboard.selectAll", json!({})).unwrap_err(), "no document");
}

thread_local! {
    /// The row and section gaps the last frame's interface resolved.
    static GAPS: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
}

/// Artboard Options shows its groups (the preset, the size and position, the colors, the marks and Global) a
/// section gap apart, and the rows inside a group a row gap apart.
#[test]
fn artboard_options_groups_are_a_section_gap_apart() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
        let gap = craft::ui::runtime::env::Env::of(ui).tokens.space.gap;
        GAPS.with(|c| c.set((gap.row, gap.section)));
        crate::tests::picks::dialogs(app, ui);
    });
    panel.room(egui::vec2(800.0, 1200.0));
    panel.app().run("tool.options", json!({"tool": "artboard"})).unwrap();
    panel.frame();
    panel.frame();
    let (row, section) = GAPS.with(std::cell::Cell::get);
    assert!(row > 0.0 && section > row, "the interface resolved its gaps: row {row}, section {section}");
    let between = |upper: &str, lower: &str| panel.rect(lower).min.y - panel.rect(upper).max.y;
    let groups =
        [("Preset:", "Name:"), ("Y:", "Background Color:"), ("Guide Label:", "Show Center Mark"), ("Video Ruler Pixel Aspect Ratio:", "Global")];
    for (upper, lower) in groups {
        let gap = between(upper, lower);
        assert!((gap - section).abs() < 0.01, "{upper} to {lower}: {gap} apart, the section gap is {section}");
    }
    let rows = [
        ("Name:", "Width:"),
        ("Background Color:", "Guide Label:"),
        ("Show Center Mark", "Show Cross Hairs"),
        ("Global", "Fade Region Outside Artboard"),
    ];
    for (upper, lower) in rows {
        let gap = between(upper, lower);
        assert!((gap - row).abs() < 0.01, "{upper} to {lower}: {gap} apart, the row gap is {row}");
    }
}

/// The list fills the panel above its footer, so the footer's buttons sit at the bottom of the panel and follow its
/// height, as the Layers panel's do, and a list longer than the panel scrolls above them (#6085).
#[test]
fn the_list_fills_the_panel_and_the_bottom_bar_follows_its_height() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 150, "artboards": 36})).unwrap();
    let mut panel = Panel::new(app, show);
    // The bottom of the footer's New Artboard button in a panel `h` points tall.
    let bar_bottom = |panel: &mut Panel, h: f32| {
        panel.room(egui::vec2(300.0, h));
        panel.frame();
        panel.frame();
        panel.rect("New Artboard").bottom()
    };
    let short = bar_bottom(&mut panel, 300.0);
    assert!(short <= 300.0, "the buttons end inside a 300 pt panel, not below it: {short}");
    assert!(short > 300.0 - 40.0, "the buttons sit at the bottom of a 300 pt panel: {short}");
    // The 36th row lies at or below the footer: the rows overflow the panel and scroll above it.
    let footer_top = panel.rect("New Artboard").top();
    let hidden = !panel.shows("Artboard 36") || panel.rect("Artboard 36").top() >= footer_top;
    assert!(hidden, "the 36 rows overflow a 300 pt panel and scroll above the buttons at {footer_top}");
    let tall = bar_bottom(&mut panel, 700.0);
    assert!(tall <= 700.0, "the buttons end inside a 700 pt panel: {tall}");
    assert!(tall - short > 350.0, "the buttons follow the panel's height: {short} -> {tall}");
}
