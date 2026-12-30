use super::*;
use craft::ui::dialog::StackDialog;
use serde_json::Value;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::dialogs::artboard_options::ArtboardOptionsDialog;

include!("../../../../ui-egui/src/tests/support/panels/artboards/tests.rs");

/// #1006: Select › All on Active Artboard selects the art of the artboard made active here,
/// and an explicit artboard still wins.
#[test]
fn all_on_active_artboard_takes_the_active_artboard() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points", "artboards": 2})).unwrap();
    let mut rect = |x| app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let (a, b) = (rect(10), rect(130));
    let picked = |app: &mut VectorcraftApp, params| {
        crate::menus::invoke(app, "select.allOnArtboard", params);
        let ids: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|n| n.0).collect();
        json!(ids)
    };
    select(&mut app, 1);
    assert_eq!(picked(&mut app, json!({})), json!([b]));
    select(&mut app, 0);
    assert_eq!(picked(&mut app, json!({})), json!([a]));
    assert_eq!(picked(&mut app, json!({"artboard": 1})), json!([b]));
}

/// Object › Artboards › Fit to Artwork Bounds and Fit to Selected Art resize the artboard made
/// active here, as the panel menu's Fit to Artwork Bounds does, and leave artboard 1 as it was;
/// an explicit index still wins.
#[test]
fn fit_to_artwork_bounds_and_selected_art_resize_the_active_artboard() {
    for id in ["artboard.fitToArt", "artboard.fitToSelection"] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.session.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points", "artboards": 2})).unwrap();
        // Partly on artboard 1 and partly on artboard 2.
        app.session.execute("shape.rectangle", &json!({"x": 90, "y": 10, "width": 60, "height": 30})).unwrap();
        app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
        let boards = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
        let (first, art) = (boards(&app)[0], craft_geom::Rect::new(90.0, 10.0, 150.0, 40.0));
        select(&mut app, 1);
        crate::menus::invoke(&mut app, id, json!({}));
        assert_eq!(boards(&app), [first, art], "{id} resizes Artboard 2, the active one");
        crate::menus::invoke(&mut app, id, json!({"index": 0}));
        assert_eq!(boards(&app), [art, art], "{id} with an index resizes that artboard");
    }
}

/// With artboards 1 and 3 selected with the Artboard tool, Object › Artboards › Fit to Artwork
/// Bounds fits each of them to the art on it and leaves artboard 2 as it was.
#[test]
fn fit_to_artwork_bounds_fits_each_selected_artboard_to_its_own_art() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points", "artboards": 3})).unwrap();
    for (x, h) in [(10, 30), (130, 20), (250, 40)] {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": h})).unwrap();
    }
    app.session.execute("select.all", &json!({})).unwrap();
    app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let boards = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let was = boards(&app);
    app.select_tool("artboard");
    select(&mut app, 0);
    app.session.set_tool_option("selected", &json!([0, 2]));
    crate::menus::invoke(&mut app, "artboard.fitToArt", json!({}));
    let rect = craft_geom::Rect::new;
    assert_eq!(boards(&app), [rect(10.0, 10.0, 30.0, 40.0), was[1], rect(250.0, 10.0, 270.0, 50.0)]);
}

/// A batch the app runs (as the Actions panel plays an action) with a Fit to Artwork Bounds step
/// fits artboards 1 and 3, selected with the Artboard tool, and leaves artboard 2, the active one,
/// as it was.
#[test]
fn a_batchs_fit_to_artwork_bounds_step_fits_each_selected_artboard() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points", "artboards": 3})).unwrap();
    for (x, h) in [(10, 30), (130, 20), (250, 40)] {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": h})).unwrap();
    }
    app.session.execute("select.all", &json!({})).unwrap();
    app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let boards = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
    let was = boards(&app);
    app.select_tool("artboard");
    select(&mut app, 1);
    app.session.set_tool_option("selected", &json!([0, 2]));
    app.run("command.batch", json!({"commands": [{"command": "artboard.fitToArt", "params": {}}]})).unwrap();
    let rect = craft_geom::Rect::new;
    assert_eq!(boards(&app), [rect(10.0, 10.0, 30.0, 40.0), was[1], rect(250.0, 10.0, 270.0, 50.0)]);
}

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

/// The Artboards panel over `boards` artboards with the Selection tool in use, and the preference
/// `artboardsPanelSelectsTool` set to `on`.
fn click_panel(boards: usize, on: bool) -> crate::tests::panel_harness::Panel {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 150, "artboards": boards})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "artboardsPanelSelectsTool", "value": on})).unwrap();
    app.select_tool("selection");
    crate::tests::panel_harness::Panel::new(app, show)
}

/// The tool in use and the active artboard's row.
fn tool_and_row(panel: &crate::tests::panel_harness::Panel) -> (&'static str, usize) {
    let app = panel.app();
    let n = app.session.active().unwrap().doc.artboards.len();
    (app.session.tool_id(), selected(&app, n))
}

/// The preference `artboardsPanelSelectsTool` is off by default, and a row click then keeps the tool. With it on, a
/// plain click chooses the Artboard tool on the clicked artboard, the active one included, without an undo step.
#[test]
fn a_row_click_chooses_the_artboard_tool_only_with_the_preference_on() {
    assert!(!vectorcraft_engine::Prefs::default().artboards_panel_selects_tool);
    let mut panel = click_panel(3, false);
    panel.click("Artboard 2");
    assert_eq!(tool_and_row(&panel), ("selection", 1), "off, the click only makes the artboard active");

    let mut panel = click_panel(3, true);
    let steps = undo_steps(&panel.app());
    panel.click("Artboard 2");
    assert_eq!(tool_and_row(&panel), ("artboard", 1));
    assert_eq!(picked(&panel.app(), 3), [1], "the tool starts on the clicked artboard");
    panel.advance(1.0);
    panel.click("Artboard 2");
    assert_eq!((tool_and_row(&panel), picked(&panel.app(), 3)), (("artboard", 1), vec![1]), "a second click changes nothing");
    panel.app().select_tool("selection");
    panel.advance(1.0);
    panel.click("Artboard 2");
    assert_eq!(tool_and_row(&panel), ("artboard", 1), "the active artboard's row chooses the tool too");
    assert_eq!(undo_steps(&panel.app()), steps);

    // The release ends the click, not the press.
    panel.app().select_tool("selection");
    panel.advance(1.0);
    panel.press("Artboard 1");
    assert_eq!(tool_and_row(&panel), ("selection", 0), "the press makes the artboard active");
    panel.release();
    assert_eq!(tool_and_row(&panel), ("artboard", 0), "and the release chooses the tool");

    // A click whose press and release come in one frame counts too.
    panel.app().select_tool("selection");
    panel.advance(1.0);
    let at = panel.rect("Artboard 3").center();
    panel.click_at_next_frame(at);
    panel.frame();
    panel.frame();
    assert_eq!(tool_and_row(&panel), ("artboard", 2));
}

/// With the preference on, the pointer may leave the row in the frame that brings the release: the click counts when the
/// pointer moves on after the button came up, and not when it moved away and back before.
#[test]
fn a_row_click_counts_by_where_the_pointer_went_before_the_release() {
    let moved_to = |at: egui::Pos2| egui::Event::PointerMoved(at + egui::vec2(0.0, 200.0));
    let up = |pos| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE };

    let mut panel = click_panel(2, true);
    let at = panel.rect("Artboard 2").center();
    panel.press("Artboard 2");
    panel.frame_with(vec![up(at), moved_to(at)]);
    assert_eq!(tool_and_row(&panel), ("artboard", 1), "the pointer moved on after the release");

    let mut panel = click_panel(2, true);
    panel.press("Artboard 2");
    panel.frame_with(vec![moved_to(at), egui::Event::PointerMoved(at), up(at)]);
    panel.frame();
    assert_eq!(tool_and_row(&panel), ("selection", 1), "the pointer moved away and back before the release");

    let mut panel = click_panel(2, true);
    let at = panel.rect("Artboard 2").center();
    panel.press("Artboard 2");
    panel.frame_with(vec![up(at), egui::Event::PointerGone]);
    assert_eq!(tool_and_row(&panel), ("artboard", 1), "the touch release came before the pointer left");
}

/// With the preference on, a slow click on a row chooses the Artboard tool as a short one does.
#[test]
fn the_click_preference_takes_a_slow_click() {
    let mut panel = click_panel(3, true);
    panel.press("Artboard 2");
    panel.advance(MAX_CLICK_TIME * 2.0);
    panel.frame();
    panel.release();
    assert_eq!(tool_and_row(&panel), ("artboard", 1));
    assert_eq!(board_names(&panel.app()), ["Artboard 1", "Artboard 2", "Artboard 3"], "the row was not dragged");
}

/// With the preference on, what is not a plain click on an unlocked artboard's row keeps the tool: a locked artboard's
/// row, a row's lock and options icons, a right-click, an arrow key, a drag of a row, a click with Alt held and a press
/// that Escape cancels.
#[test]
fn the_click_preference_leaves_other_row_gestures_alone() {
    let mut panel = click_panel(3, true);
    panel.app().session.execute("artboard.setProps", &json!({"index": 2, "locked": true})).unwrap();
    panel.click("Artboard 3");
    assert_eq!(tool_and_row(&panel), ("selection", 2), "a locked artboard becomes active and the tool stays");

    panel.advance(1.0);
    panel.click("Lock Artboard 2");
    assert_eq!(tool_and_row(&panel), ("selection", 1), "the lock click keeps the tool");
    assert!(panel.app().session.active().unwrap().doc.artboards[1].locked, "and locks the artboard");
    panel.advance(1.0);
    panel.click("Unlock Artboard 2");
    assert_eq!(tool_and_row(&panel), ("selection", 1));

    panel.advance(1.0);
    panel.key(egui::Key::ArrowUp, egui::Modifiers::NONE);
    assert_eq!(tool_and_row(&panel), ("selection", 0), "an arrow key moves the active row and keeps the tool");

    panel.advance(1.0);
    panel.click_with("Artboard 2", egui::Modifiers::ALT);
    assert_eq!(tool_and_row(&panel), ("selection", 1), "a click with Alt held is not a plain click");

    let mut panel = click_panel(3, true);
    // The options icon is the first trailing part of a `PageList` row.
    panel.click_part("Artboard 2", TrailingPart::new(0).part(), egui::Modifiers::NONE);
    assert_eq!(tool_and_row(&panel), ("selection", 1), "the options icon of another row makes it active and keeps the tool");

    let mut panel = click_panel(3, true);
    panel.press("Artboard 2");
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    panel.release();
    assert_eq!(tool_and_row(&panel), ("selection", 1), "a press canceled with Escape is no click");

    // Escape, or the window losing focus, in the frame that brings the release.
    let none = egui::Modifiers::NONE;
    let escape = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: none };
    for cancel in [escape, egui::Event::WindowFocused(false), egui::Event::PointerGone] {
        let mut panel = click_panel(3, true);
        let pos = panel.rect("Artboard 2").center();
        panel.press("Artboard 2");
        let up = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: none };
        panel.frame_with(vec![cancel.clone(), up]);
        panel.frame();
        assert_eq!(tool_and_row(&panel), ("selection", 1), "{cancel:?} cancels the press");
    }

    let mut panel = click_panel(3, true);
    panel.secondary_click("Artboard 2");
    assert_eq!(tool_and_row(&panel), ("selection", 1), "a right-click opens the row's menu and keeps the tool");

    let mut panel = click_panel(3, true);
    let last = panel.rect("Artboard 3");
    let lower_half = last.center().lerp(last.center_bottom(), 0.5);
    panel.drag_to("Artboard 1", lower_half, egui::Modifiers::NONE);
    assert_eq!(tool_and_row(&panel).0, "selection", "a drag of a row keeps the tool");
    assert_eq!(board_names(&panel.app()), ["Artboard 2", "Artboard 3", "Artboard 1"], "CONTROL: the drag moved the row");
}

/// Rename opens the name field in the list where the panel's container measures the panel first.
#[test]
fn a_measured_panel_opens_the_name_field() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150, "artboards": 2})).unwrap();
    let mut panel = Panel::measured(app, show);
    run(&mut panel.app(), "ui.artboards.rename", &json!({})).unwrap().unwrap();
    panel.frame();
    panel.frame();
    assert_eq!(panel.value_role("Artboard 1", Role::TEXT_INPUT).as_deref(), Some("Artboard 1"), "the name field is open on the row");
    assert_eq!(panel.app().ui.artboards_ui.rename, None, "the request is taken");
}

/// Where the row of the artboard named `name` paints its name.
fn name_at(panel: &crate::tests::panel_harness::Panel, name: &str) -> egui::Pos2 {
    panel.painted(name).first().expect("the name is painted").center()
}

/// A panel of four artboards, the first three selected with a click and a Shift-click on their rows.
fn three_of_four_selected() -> crate::tests::panel_harness::Panel {
    let mut panel = click_panel(4, false);
    panel.advance(1.0);
    panel.click("Artboard 1");
    panel.advance(1.0);
    panel.click_with("Artboard 3", egui::Modifiers::SHIFT);
    panel.advance(1.0);
    panel.frame();
    assert_eq!(picked(&panel.app(), 4), [0, 1, 2], "CONTROL: three artboards are selected");
    panel
}

/// With several artboards selected, a double-click on a name, F2 and the panel menu's Rename open an empty name field,
/// and the name typed there goes to all of them, numbered in panel order, in one undo step. A name ended by a click on
/// another row goes to them as well.
#[test]
fn a_name_typed_in_a_row_goes_to_every_selected_artboard() {
    use crate::tests::panel_harness::Panel;
    /// A gesture in the panel, by name.
    type Gesture = (&'static str, fn(&mut Panel));
    let ways: [Gesture; 3] = [
        ("a double-click", |panel| panel.double_click_at(name_at(panel, "Artboard 2"))),
        ("F2", |panel| panel.key(egui::Key::F2, egui::Modifiers::NONE)),
        ("the panel menu", |panel| {
            run(&mut panel.app(), "ui.artboards.rename", &json!({})).unwrap().unwrap();
        }),
    ];
    let ends: [Gesture; 2] = [
        ("Enter", |panel| panel.key(egui::Key::Enter, egui::Modifiers::NONE)),
        ("a click on another row", |panel| {
            panel.advance(1.0);
            panel.click("Artboard 4");
        }),
    ];
    for (way, open) in ways {
        for (end, finish) in ends {
            let mut panel = three_of_four_selected();
            let steps = undo_steps(&panel.app());
            open(&mut panel);
            panel.frame();
            panel.frame();
            assert_eq!(picked(&panel.app(), 4), [0, 1, 2], "{way}: the artboards stay selected");
            panel.type_text("abc");
            finish(&mut panel);
            panel.frame();
            assert_eq!(board_names(&panel.app()), ["abc-1", "abc-2", "abc-3", "Artboard 4"], "{way}, {end}");
            assert_eq!(undo_steps(&panel.app()), steps + 1, "{way}, {end}: one undo step");
        }
    }
}

/// Escape in the name field several artboards share renames none of them and keeps them selected.
#[test]
fn escape_in_the_shared_name_field_renames_no_artboard() {
    let mut panel = three_of_four_selected();
    let steps = undo_steps(&panel.app());
    panel.double_click_at(name_at(&panel, "Artboard 2"));
    panel.frame();
    panel.type_text("abc");
    assert!(panel.shows_value("abc"), "CONTROL: the field takes the name");
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    panel.frame();
    assert!(!panel.shows_value("abc"), "the field closes");
    assert_eq!(board_names(&panel.app()), ["Artboard 1", "Artboard 2", "Artboard 3", "Artboard 4"]);
    assert_eq!(undo_steps(&panel.app()), steps);
    assert_eq!(picked(&panel.app(), 4), [0, 1, 2]);
}

/// A right-click on a selected row, whose menu's Rename acts on the selection, and a click on its lock icon keep the
/// selection. A single click selects that row's artboard alone.
#[test]
fn a_right_click_and_the_lock_keep_the_selected_artboards_and_a_click_selects_one() {
    let mut panel = three_of_four_selected();
    panel.secondary_click("Artboard 2");
    assert_eq!(picked(&panel.app(), 4), [0, 1, 2]);
    assert_eq!(tool_and_row(&panel), ("artboard", 1), "the row's artboard is the active one");

    let mut panel = three_of_four_selected();
    panel.click("Lock Artboard 2");
    assert_eq!(picked(&panel.app(), 4), [0, 1, 2]);
    let locked: Vec<bool> = panel.app().session.active().unwrap().doc.artboards.iter().map(|a| a.locked).collect();
    assert_eq!(locked, [false, true, false, false]);

    let mut panel = three_of_four_selected();
    panel.click("Artboard 2");
    panel.frame();
    assert_eq!(picked(&panel.app(), 4), [1]);
}

/// With the Artboard tool, Paste and Paste in Place make the pasted artboard the active one
/// (the navigator's and the panel's), and Cut makes the artboard before the cut one active, the
/// one the tool then has active.
#[test]
fn paste_and_cut_with_the_artboard_tool_make_its_artboard_active() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 150, "artboards": 3})).unwrap();
    app.select_tool("artboard");
    select(&mut app, 1);
    let active = |app: &VectorcraftApp| (app.view().unwrap().artboard, app.session.tool_options()["active"].clone());
    app.run("edit.copy", json!({})).unwrap();
    app.run("edit.paste", json!({})).unwrap();
    assert_eq!(active(&app), (3, json!(3)), "Paste: the pasted Artboard 4");
    app.run("edit.pasteInPlace", json!({})).unwrap();
    assert_eq!(active(&app), (4, json!(4)), "Paste in Place: the pasted Artboard 5");
    select(&mut app, 2);
    app.run("edit.cut", json!({})).unwrap();
    assert_eq!(active(&app), (1, json!(1)), "Cut Artboard 3: Artboard 2");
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

/// `tool.setOption` with the Artboard tool's `selected` or `active` makes the artboard the tool
/// then has active the active one.
#[test]
fn the_artboard_tools_options_make_its_artboard_active() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 150, "artboards": 3})).unwrap();
    app.select_tool("artboard");
    app.run("tool.setOption", json!({"key": "selected", "value": [2, 0]})).unwrap();
    assert_eq!((app.view().unwrap().artboard, picked(&app, 3)), (2, vec![0, 2]));
    app.run("tool.setOption", json!({"tool": "artboard", "values": {"active": 1}})).unwrap();
    assert_eq!((app.view().unwrap().artboard, picked(&app, 3)), (1, vec![1]));
}

/// With the Artboard tool, a `command.batch` that stays in the document makes the artboard the
/// tool then has active the active one, as its steps do on their own: a batch that leaves the
/// tool's artboards keeps the active artboard, and Copy and Paste make the pasted one active.
#[test]
fn a_batch_in_one_document_makes_the_artboard_tools_artboard_active() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 150, "artboards": 3})).unwrap();
    app.select_tool("artboard");
    select(&mut app, 1);
    let active = |app: &VectorcraftApp| (app.view().unwrap().artboard, app.session.tool_options()["active"].clone());
    app.run("command.batch", json!({"commands": [{"command": "object.unlockAll", "params": {}}]})).unwrap();
    assert_eq!(active(&app), (1, json!(1)));
    let steps = [json!({"command": "edit.copy", "params": {}}), json!({"command": "edit.paste", "params": {}})];
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(active(&app), (3, json!(3)), "the pasted Artboard 4");
}

/// With the Artboard tool, `document.activate` makes the active artboard of the document it
/// switches to the tool's, as choosing the document's tab does.
#[test]
fn switching_documents_with_the_artboard_tool_keeps_the_active_artboard() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 150, "artboards": 3})).unwrap();
    app.select_tool("artboard");
    select(&mut app, 2);
    app.run("file.new", json!({"width": 200, "height": 150, "artboards": 2})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!((app.view().unwrap().artboard, app.session.tool_options()["selected"].clone()), (2, json!([2])));
}

/// With the Artboard tool, a `command.batch` that switches to another document and back keeps
/// the active artboard, and the tool starts on it. When a later step of the batch pastes an
/// artboard, the pasted one becomes active, as Paste on its own makes it. A later Cut of the
/// tool's artboard 1 makes the new first artboard active, as Cut on its own makes it.
#[test]
fn a_batch_that_switches_documents_and_back_keeps_the_active_artboard() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 150, "artboards": 3})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 150, "artboards": 2})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.select_tool("artboard");
    select(&mut app, 2);
    let step = |command: &str, params: Value| json!({"command": command, "params": params});
    let back = [step("document.activate", json!({"index": 1})), step("document.activate", json!({"index": 0}))];
    app.run("command.batch", json!({"commands": back})).unwrap();
    assert_eq!((app.view().unwrap().artboard, app.session.tool_options()["selected"].clone()), (2, json!([2])));
    app.run("edit.copy", json!({})).unwrap();
    let mut steps = back.to_vec();
    steps.push(step("edit.paste", json!({})));
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!((app.view().unwrap().artboard, app.session.tool_options()["selected"].clone()), (3, json!([3])), "the pasted Artboard 4");
    let mut steps = back.to_vec();
    steps.push(step("edit.cut", json!({})));
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc.artboards.len(), 3, "Artboard 1 cut");
    assert_eq!((app.view().unwrap().artboard, app.session.tool_options()["selected"].clone()), (0, json!([0])), "the new first artboard");
}

/// With two artboards selected with the Artboard tool, the panel menu's Duplicate Artboards
/// copies both, with their art, in one undo step, and the tool then selects the copies, the
/// active artboard's copy active.
#[test]
fn the_panel_menus_duplicate_artboards_copies_every_selected_artboard() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    for x in [400, 800] {
        app.session.execute("artboard.new", &json!({"x": x, "y": 0, "width": 200, "height": 150})).unwrap();
    }
    for x in [10, 410] {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
    }
    app.select_tool("artboard");
    select(&mut app, 1);
    app.session.set_tool_option("selected", &json!([1, 0]));
    run(&mut app, "ui.artboards.duplicate", &json!({})).unwrap().unwrap();
    let d = &app.session.active().unwrap().doc;
    let names: Vec<&str> = d.artboards.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Artboard 1", "Artboard 2", "Artboard 3", "Artboard 1 copy", "Artboard 2 copy"]);
    assert_eq!(d.layers[0].children().unwrap().len(), 4, "the squares and their copies");
    assert_eq!((app.view().unwrap().artboard, app.session.tool_options()["selected"].clone()), (4, json!([4, 3])), "Artboard 2's copy is active");
    app.run("edit.undo", json!({})).unwrap();
    let d = &app.session.active().unwrap().doc;
    assert_eq!((d.artboards.len(), d.layers[0].children().unwrap().len()), (3, 2), "one undo step");
}

/// The panel menu's New Artboard adds one artboard in one undo step and makes it the active one, as
/// the panel's button does, with any tool. With the Artboard tool, the new artboard is then the only
/// one selected.
#[test]
fn the_panel_menus_new_artboard_makes_the_new_artboard_active() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150, "artboards": 2})).unwrap();
    app.view_mut().unwrap().artboard = 0;
    run(&mut app, "ui.artboards.new", &json!({})).unwrap().unwrap();
    assert_eq!(boards(&app).2.len(), 3);
    assert_eq!(selected(&app, 3), 2, "the new artboard is active with the Selection tool");
    let undo_steps = app.session.active().unwrap().history.undo.len();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(boards(&app).2.len(), 2, "one undo step removes the new artboard");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo_steps - 1);

    app.select_tool("artboard");
    select(&mut app, 1);
    app.session.set_tool_option("selected", &json!([1, 0]));
    run(&mut app, "ui.artboards.new", &json!({})).unwrap().unwrap();
    assert_eq!(boards(&app).2.len(), 3);
    assert_eq!(app.view().unwrap().artboard, 2, "the new artboard is active with the Artboard tool");
    assert_eq!(app.session.tool_options()["active"], json!(2));
    assert_eq!(app.session.tool_options()["selected"], json!([2]), "and is the only one selected");
}

/// The artboards' rectangles, the undo steps and the artboards' names.
fn boards(app: &VectorcraftApp) -> (Vec<craft_geom::Rect>, usize, Vec<String>) {
    let st = app.session.active().unwrap();
    (st.doc.artboards.iter().map(|a| a.rect).collect(), st.history.undo.len(), st.doc.artboards.iter().map(|a| a.name.clone()).collect())
}

/// The Control bar's size fields resize the active artboard about the reference point in one undo
/// step: about its center, and from its top-left corner once the top-left point is chosen.
#[test]
fn the_control_bar_resizes_the_active_artboard_about_the_reference_point() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 100, "units": "Points", "artboards": 2})).unwrap();
    app.select_tool("artboard");
    select(&mut app, 1);
    let (before, undo, _) = boards(&app);
    let b = before[1];
    // PLAN: assumed `transform_panel.reference_point` is the 9-point locator's index (4 the center, 0 the top-left).
    app.ui.transform_panel.reference_point = 4;
    let refi = app.ui.transform_panel.reference_point;
    crate::panels::transform::set_artboard(&mut app, 1, refi, [None, None, Some(300.0), None], false);
    let mut want = before.clone();
    want[1] = craft_geom::Rect::new(b.x0 - 50.0, b.y0, b.x1 + 50.0, b.y1);
    assert_eq!(boards(&app).0, want, "Artboard 2 widens about its center");
    assert_eq!(boards(&app).1, undo + 1, "one undo step");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(boards(&app).0, before);
    app.ui.transform_panel.reference_point = 0;
    let refi = app.ui.transform_panel.reference_point;
    crate::panels::transform::set_artboard(&mut app, 1, refi, [None, None, Some(300.0), None], false);
    want[1] = craft_geom::Rect::new(b.x0, b.y0, b.x0 + 300.0, b.y1);
    assert_eq!(boards(&app).0, want, "Artboard 2 widens from its left edge");
}

/// Choosing the Artboard tool starts it on the active artboard, the one the panel highlights:
/// Artboard Options shows that artboard, the pointer moving over another artboard leaves it
/// active, and Delete removes it. Shift+O while the tool is in use keeps the artboards it has
/// selected.
#[test]
fn choosing_the_artboard_tool_starts_it_on_the_active_artboard() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    for x in [400, 800] {
        app.session.execute("artboard.new", &json!({"x": x, "y": 0, "width": 200, "height": 150})).unwrap();
    }
    select(&mut app, 1);
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    assert_eq!(app.session.tool_options()["active"], json!(1));
    assert_eq!(app.ui.artboards_ui.rename, None);
    app.run("tool.options", json!({"tool": "artboard"})).unwrap();
    assert_eq!(dialog_fields(&app)["index"].as_f64(), Some(1.0), "Artboard Options shows the active artboard");
    let ctx = app.ui_ctx().clone().expect("a window");
    cancel_open(&mut app, &ctx);
    let view = app.view_info();
    crate::canvas::dispatch(&mut app, &vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Move, 100.0, 75.0), view);
    assert_eq!(selected(&app, 3), 1, "the pointer over Artboard 1 leaves Artboard 2 active");
    let r = app.session.tool_key(vectorcraft_tools::ToolKey::Delete, Default::default(), view);
    crate::canvas::apply_requests(&mut app, r);
    assert_eq!(board_names(&app), ["Artboard 1", "Artboard 3"], "Delete removes Artboard 2");
    // Shift+O while the tool is in use keeps the artboards it has selected.
    app.session.set_tool_option("selected", &json!([0, 1]));
    let shift_o = vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT), egui::Event::Text("O".into())];
    // PLAN: assumed `tests::synthetic::key_frame(app, ctx, events)` (kb.C26, shortcuts-w10).
    crate::tests::synthetic::key_frame(&mut app, &ctx, shift_o);
    assert_eq!((app.session.tool_id(), picked(&app, 2)), ("artboard", vec![0, 1]));
}

/// `ui.newArtboard` opens Artboard Options and fails without a document. A name left empty gives the new
/// artboard its default name, and with the Artboard tool in use the tool moves to the new artboard.
#[test]
fn new_artboard_options_with_an_empty_name_add_the_default_name() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx().clone().expect("a window");
    assert!(app.run("ui.newArtboard", json!({})).is_err(), "no document");
    app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
    app.select_tool("artboard");
    app.run("ui.newArtboard", json!({})).unwrap();
    assert!(is_open::<ArtboardOptionsDialog>(&app));
    confirm_open(&mut app, &ctx, &[("name", json!(" "))]);
    assert_eq!(board_names(&app), ["Artboard 1", "Artboard 2"]);
    assert_eq!((selected(&app, 2), app.session.tool_options()["active"].clone()), (1, json!(1)));
}

/// With the Artboard tool, the canvas context menu locks and unlocks artboards: Lock Selected
/// locks the selected one (the others stay free), Unlock All frees every artboard.
#[test]
fn the_artboard_tools_context_menu_locks_and_unlocks_artboards() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 100, "height": 100, "units": "Points", "artboards": 3})).unwrap();
    let locked = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.locked).collect::<Vec<_>>();
    let run = |app: &mut VectorcraftApp, menu: &str, label: &str| {
        let items = crate::menus::context_items(app);
        let Some(sub) = items.iter().find(|i| label_of(i) == menu && !children_of(i).is_empty()) else { panic!("no {menu}") };
        let Some((id, p)) = children_of(sub).iter().find(|i| label_of(i) == label).and_then(command_of) else { panic!("no {label}") };
        crate::menus::invoke(app, id, p.clone());
    };
    // Without the Artboard tool the menu has no such submenu.
    assert!(!menu_labels(&crate::menus::context_items(&app)).contains(&"Lock Artboards"));
    app.select_tool("artboard");
    select(&mut app, 1);
    run(&mut app, "Lock Artboards", "Lock Selected");
    assert_eq!(locked(&app), [false, true, false]);
    run(&mut app, "Lock Artboards", "Lock All Except Selected");
    assert_eq!(locked(&app), [true, true, true], "the others lock, the locked one stays");
    run(&mut app, "Unlock Artboards", "Unlock Selected");
    assert_eq!(locked(&app), [true, false, true]);
    run(&mut app, "Unlock Artboards", "Unlock All");
    assert_eq!(locked(&app), [false, false, false]);
}

/// A menu node's submenu rows.
fn children_of(node: &crate::menus::Node) -> &[crate::menus::Node] {
    match node {
        crate::menus::Node::Submenu { children, .. } => children,
        _ => &[],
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

/// With no selection of its own the tool has its active artboard selected, and the menu acts on it.
#[test]
fn the_artboard_tools_menu_acts_on_the_active_artboard_without_a_selection() {
    let mut app = menu_app(3);
    select(&mut app, 1);
    choose(&mut app, "Switch Orientation");
    let doc = &app.session.active().unwrap().doc;
    assert_eq!((doc.artboards[1].rect.width(), doc.artboards[1].rect.height()), (50.0, 100.0));
    assert_eq!(doc.artboards[0].rect.width(), 100.0);
}

/// Each entry runs its command on the selected artboards, in one undo step, and the view follows.
#[test]
fn the_artboard_tools_menu_entries_run_on_the_selected_artboards() {
    let mut app = menu_app(4);
    app.session.set_tool_option("selected", &json!([2, 1]));
    app.view_mut().unwrap().artboard = 2;

    let steps = undo_steps(&app);
    choose(&mut app, "Switch Orientation");
    let sizes = |app: &VectorcraftApp| app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect.width()).collect::<Vec<_>>();
    assert_eq!(sizes(&app), [100.0, 50.0, 50.0, 100.0]);
    assert_eq!(undo_steps(&app), steps + 1, "one undo step");

    choose(&mut app, "Duplicate Artboards");
    assert_eq!(board_names(&app).len(), 6);
    assert_eq!(undo_steps(&app), steps + 2, "one undo step");
    assert_eq!(app.session.tool_options()["selected"], json!([5, 4]), "the copies are selected, artboard 3's copy active");
    assert_eq!(app.view().unwrap().artboard, 5);

    choose(&mut app, "Delete Artboards");
    assert_eq!(board_names(&app).len(), 4);
    assert_eq!(undo_steps(&app), steps + 3, "one undo step");
    assert_eq!(selected(&app, 4), 3, "the artboard before the first one deleted is active");
    assert_eq!(app.session.tool_options()["selected"], json!([3]), "and the only one selected");

    choose(&mut app, "New Artboard");
    assert_eq!(board_names(&app).len(), 5);
    assert_eq!(selected(&app, 5), 4, "the new artboard is active");
    assert_eq!(app.session.tool_options()["selected"], json!([4]), "and the only one selected");

    choose(&mut app, "Select All Artboards");
    assert_eq!(app.session.tool_options()["selected"], json!([4, 0, 1, 2, 3]));
    assert_eq!(undo_steps(&app), steps + 4, "selecting records no undo step");
    assert_eq!(selected(&app, 5), 4, "the active artboard stays active");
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

/// The menu's Cut and Copy publish the copied art to the system clipboard, as Edit › Cut and Copy do.
#[test]
fn the_artboard_tools_menu_publishes_its_cut_and_copy() {
    let mut app = menu_app_with(2, crate::tests::sysclip::fake_clipboard_services());
    let on = app.session.active().unwrap().doc.artboards[1].rect;
    app.session.execute("shape.rectangle", &json!({"x": on.x0 + 10.0, "y": on.y0 + 10.0, "width": 20, "height": 20})).unwrap();
    app.session.set_tool_option("selected", &json!([1]));
    app.view_mut().unwrap().artboard = 1;
    for label in ["Copy", "Cut"] {
        assert_eq!(app.clipboard.write_text("").unwrap(), craft::platform::clipboard::Written::Written, "{label}: the clipboard is cleared");
        choose(&mut app, label);
        assert!(app.written_clipboard_text().is_some_and(|svg| svg.contains("<svg")), "{label}");
    }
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
