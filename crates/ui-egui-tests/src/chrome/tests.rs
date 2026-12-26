use std::sync::Arc;

use craft::ui::runtime::access::Role;
use serde_json::json;
use vectorcraft_engine::Session;

include!("../../../ui-egui/src/tests/support/chrome/tests.rs");

/// The translators' list leaves out what no language translates: keys of one character and a modifier on its own.
#[test]
fn hint_strings_leave_out_keys_that_stay_as_they_are() {
    let strings = super::hint_strings();
    for key in ["C", "E", "5", "Alt", "Cmd"] {
        assert!(!strings.contains(&key), "{key}");
    }
    for text in ["Drag", "Double-click the tool", " to turn the view  |  "] {
        assert!(strings.contains(&text), "{text}");
    }
}

/// storytold/vectorcraft#2719: status-bar 100% matches Actual Size when Display Print Size is on.
#[test]
fn set_zoom_100_matches_actual_size_with_display_print_size() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
    app.run("view.setZoom", json!({"zoom": 100})).unwrap();
    assert!((app.view().unwrap().zoom - 96.0 / 72.0).abs() < 1e-12);
}

/// At UI Scaling 150% the zoom field shows the zoom `view.setZoom` set, and a zoom typed into it is the zoom the view
/// gets, as at 100%: 200% gives the view the zoom `view.setZoom` gives for 200%.
#[test]
fn the_zoom_field_sets_the_typed_zoom_at_any_ui_scaling() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.session.prefs.ui_scaling = 1.5;
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(460.0, 260.0));
    app.run("view.setZoom", json!({"zoom": 200})).unwrap();
    let wanted = app.view().unwrap().zoom;
    app.run("view.setZoom", json!({"zoom": 100})).unwrap();
    let mut bar = crate::tests::panel_harness::Panel::new(app, super::status_bar);
    assert!((bar.ctx().zoom_factor() - 1.5).abs() < 1e-6, "the interface is zoomed by UI Scaling");
    let shown = |bar: &crate::tests::panel_harness::Panel| bar.value("Zoom").unwrap_or_default();
    assert!(shown(&bar).starts_with("100"), "the field shows the zoom view.setZoom set: {}", shown(&bar));
    bar.type_into("Zoom", "200");
    let zoom = bar.app().view().unwrap().zoom;
    assert!((zoom - wanted).abs() < 1e-9, "typing 200% gives the zoom of view.setZoom 200%: {zoom}, not {wanted}");
    assert!(shown(&bar).starts_with("200"), "the field shows the typed zoom: {}", shown(&bar));
}

/// #4819: with Direct Selection, a selected blend shows the Control bar's and the Properties
/// panel's Convert buttons, as a path selected whole does; with the Selection tool it doesn't.
#[test]
fn a_blend_selected_with_direct_selection_shows_the_convert_buttons() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 10.0), rect(&mut app, 200.0));
    let blend = app.run("object.blend.make", json!({"ids": [a, b], "steps": 1})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [blend]})).unwrap();
    assert!(super::anchor_controls(&app) == super::AnchorControls::None, "the Selection tool");
    app.select_tool("directSelection");
    assert!(super::anchor_controls(&app) == super::AnchorControls::Convert);
}

/// With no document the window's title names the app.
#[test]
fn window_title_with_no_document_is_the_app_name() {
    let app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let title = super::window_title(&app);
    assert!(title.contains("VectorCraft"), "{title}");
}

/// The window's title names the active file and the app, and unsaved changes mark it.
#[test]
fn window_title_follows_the_active_file() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100, "name": "foo.svg"})).unwrap();
    let saved = super::window_title(&app);
    assert!(saved.contains("foo.svg") && saved.contains("VectorCraft"), "{saved}");
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    let modified = super::window_title(&app);
    assert!(
        modified != saved && modified.contains("foo.svg") && modified.contains("VectorCraft"),
        "an edit marks the title: {saved} then {modified}"
    );
}

/// Cmd+F6 makes the next open document in tab order the current one, and Cmd+Shift+F6 makes the
/// previous one the current one. After the last document comes the first, and before the first document comes the
/// last. From the Home screen the keys go to the first and the last document and close the screen.
/// With no document open the commands are disabled and fail with "no document open".
#[test]
fn cmd_f6_goes_to_the_next_document_and_cmd_shift_f6_to_the_previous_one() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    assert!(!crate::menus::enabled(&app, "window.nextDocument") && !crate::menus::enabled(&app, "window.previousDocument"));
    assert_eq!(app.run("window.nextDocument", json!({})).unwrap_err(), "no document open");
    assert_eq!(app.run("window.previousDocument", json!({})).unwrap_err(), "no document open");
    for name in ["A", "B", "C"] {
        app.run("file.new", json!({"width": 100, "height": 100, "name": name})).unwrap();
    }
    assert!(crate::menus::enabled(&app, "window.nextDocument") && crate::menus::enabled(&app, "window.previousDocument"));
    assert_eq!(app.session.active_index(), Some(2));
    let mut seen = vec![];
    for modifiers in [egui::Modifiers::COMMAND; 4] {
        press_f6(&mut app, modifiers);
        seen.push(app.session.active_index());
    }
    assert_eq!(seen, [Some(0), Some(1), Some(2), Some(0)], "Cmd+F6 goes right and wraps from the last to the first");
    seen.clear();
    for modifiers in [egui::Modifiers::COMMAND | egui::Modifiers::SHIFT; 4] {
        press_f6(&mut app, modifiers);
        seen.push(app.session.active_index());
    }
    assert_eq!(seen, [Some(2), Some(1), Some(0), Some(2)], "Cmd+Shift+F6 goes left and wraps from the first to the last");
    assert_eq!(app.run("window.nextDocument", json!({})).unwrap(), json!({"index": 0}));
    assert_eq!(app.run("window.previousDocument", json!({})).unwrap(), json!({"index": 2}));
    app.session.set_active(1);
    app.run("app.home", json!({})).unwrap();
    press_f6(&mut app, egui::Modifiers::COMMAND);
    assert_eq!((app.session.active_index(), app.ui.home), (Some(0), None), "from the Home screen Cmd+F6 shows the first");
    app.session.set_active(1);
    app.run("app.home", json!({})).unwrap();
    press_f6(&mut app, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT);
    assert_eq!((app.session.active_index(), app.ui.home), (Some(2), None), "and Cmd+Shift+F6 the last");
    // One document: the keys keep it current.
    let mut one = crate::VectorcraftApp::new(Session::new(), Default::default());
    one.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    press_f6(&mut one, egui::Modifiers::COMMAND);
    press_f6(&mut one, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT);
    assert_eq!(one.session.active_index(), Some(0));
}

/// While the Home screen covers a document, the keys of the commands that act on its art do nothing: Select All and
/// Delete, Default Fill and Stroke (D), Swap Fill and Stroke (Shift+X) and Drawing Mode (Shift+D) leave the document,
/// its selection and its history as they were, and the Home screen stays. Back on the document, the same keys reach
/// the art.
#[test]
fn keys_do_not_edit_a_document_the_home_screen_covers() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("paint.setFill", json!({"color": "#cc3300"})).unwrap();
    app.run("paint.setStroke", json!({"color": "#0044cc"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("app.home", json!({})).unwrap();
    key_through_the_app(&mut app, egui::Key::A, egui::Modifiers::COMMAND);
    assert!(app.session.active().unwrap().selection.is_empty(), "Select All selected nothing");

    app.ui.home = None;
    key_through_the_app(&mut app, egui::Key::A, egui::Modifiers::COMMAND);
    let selection = app.session.active().unwrap().selection.clone();
    assert!(!selection.is_empty(), "Select All works with the document shown");
    let state = |app: &crate::VectorcraftApp| {
        let d = app.session.active().expect("the document is open");
        (Arc::clone(&d.doc), d.history.undo.len(), app.session.draw_mode, app.session.proxy_paints())
    };
    let (doc, undo, mode, paints) = state(&app);
    app.run("app.home", json!({})).unwrap();
    for (name, key, modifiers) in [
        ("Delete", egui::Key::Delete, egui::Modifiers::NONE),
        ("D", egui::Key::D, egui::Modifiers::NONE),
        ("Shift+X", egui::Key::X, egui::Modifiers::SHIFT),
        ("Shift+D", egui::Key::D, egui::Modifiers::SHIFT),
    ] {
        assert_eq!(app.session.active().unwrap().selection, selection, "{name} starts with selected art");
        key_through_the_app(&mut app, key, modifiers);
        let (after, after_undo, after_mode, after_paints) = state(&app);
        assert!(Arc::ptr_eq(&doc, &after), "{name} leaves the covered document unchanged");
        assert_eq!((after_undo, after_mode), (undo, mode), "{name} leaves history and drawing mode unchanged");
        assert_eq!(after_paints, paints, "{name} leaves fill and stroke unchanged");
        assert_eq!(app.session.active().unwrap().selection, selection, "{name} leaves the selection unchanged");
        assert!(app.ui.home.is_some(), "{name} leaves Home up");
    }
    app.ui.home = None;
    key_through_the_app(&mut app, egui::Key::X, egui::Modifiers::SHIFT);
    let swapped = app.session.proxy_paints();
    assert_ne!(swapped, paints, "Shift+X changes the paint with the document shown");
    key_through_the_app(&mut app, egui::Key::D, egui::Modifiers::NONE);
    assert_ne!(app.session.proxy_paints(), swapped, "D changes the paint with the document shown");
    let (before_delete, before_delete_undo, _, _) = state(&app);
    key_through_the_app(&mut app, egui::Key::Delete, egui::Modifiers::NONE);
    let (shown, shown_undo, _, _) = state(&app);
    assert!(!Arc::ptr_eq(&before_delete, &shown) && shown_undo > before_delete_undo, "Delete works with the document shown");
}

/// The screen mode the app keeps (not saved, #472) maps to the shell's: Normal Screen Mode (0) to Standard, Full
/// Screen Mode with Menu Bar (1) to FullScreenWithMenuBar, Full Screen Mode (2) and Presentation Mode (3) to
/// FullScreen (#4365). Entering and leaving the OS's full screen is the shell's.
#[test]
fn full_screen_modes_fill_the_screen_and_normal_mode_restores_the_window() {
    use craft::ui::shell::ScreenMode;
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    for (kept, mode) in [(0, ScreenMode::Standard), (1, ScreenMode::FullScreenWithMenuBar), (2, ScreenMode::FullScreen), (3, ScreenMode::FullScreen)]
    {
        app.ui.screen_mode = kept;
        assert_eq!(app.ui.screen_mode(), mode, "screen mode {kept}");
    }
    // PLAN: hub-w1 passes `allow_reveal` inline in `ui_frame` (its decision 41), so this table cannot assert that only Presentation Mode (3) turns the reveal off; that needs one reader of the rule, `UiState::allow_reveal(&self) -> bool` (hub-w1).
}

/// `window.control.dock {edge}` docks the Control bar to the top or the bottom of the window, or floats it, and the
/// panel menu checks the edge in use; another edge, or none, is an error and changes nothing. A floating bar keeps
/// the edge it docked to last, and floats again where it last floated after docking in between.
/// `window.control.options {group, visible?}` turns a group of the bar's options on or off, or toggles it, and the
/// panel menu's item shows it; an unknown or missing group, or a `visible` that is not true or false, is an error
/// and changes nothing.
#[test]
fn control_bar_commands_set_its_place_and_groups() {
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    let edge = |app: &crate::VectorcraftApp, edge: &str| crate::menus::checked(app, "window.control.dock", &json!({ "edge": edge }));
    assert_eq!(app.run("window.control.dock", json!({"edge": "bottom"})).unwrap(), json!({"edge": "bottom"}));
    assert!(app.ui.control_bar_bottom);
    assert_eq!((edge(&app, "bottom"), edge(&app, "top")), (Some(true), Some(false)));
    for p in [json!({"edge": "left"}), json!({"edge": "Bottom"}), json!({"edge": "Float"}), json!({"edge": 1}), json!({})] {
        let err = app.run("window.control.dock", p.clone()).unwrap_err();
        assert!(err.starts_with("`edge` must be one of"), "{p}: {err}");
        assert!(app.ui.control_bar_bottom && !app.ui.control_bar_floating, "{p} leaves the bar at the bottom");
    }
    assert_eq!(app.run("window.control.dock", json!({"edge": "float"})).unwrap(), json!({"edge": "float"}));
    assert!(app.ui.control_bar_floating && app.ui.control_bar_bottom, "floating, it keeps the edge it docked to last");
    assert_eq!((edge(&app, "top"), edge(&app, "bottom"), edge(&app, "float")), (Some(false), Some(false), Some(true)));
    assert!(app.run("window.control.dock", json!({"edge": "side"})).is_err());
    assert!(app.ui.control_bar_floating, "an error leaves the bar floating");
    app.ui.control_bar_float_pos = Some([240.0, 160.0]);
    assert_eq!(app.run("window.control.dock", json!({"edge": "top"})).unwrap(), json!({"edge": "top"}));
    assert!(!app.ui.control_bar_bottom && !app.ui.control_bar_floating);
    app.run("window.control.dock", json!({"edge": "float"})).unwrap();
    assert_eq!(app.ui.control_bar_float_pos, Some([240.0, 160.0]), "it floats where it last floated");

    let checked = |app: &crate::VectorcraftApp, group: &str| crate::menus::checked(app, "window.control.options", &json!({ "group": group }));
    for group in crate::chrome::CONTROL_BAR_GROUPS {
        assert_eq!(checked(&app, group), Some(true), "{group} starts on");
    }
    let run = |app: &mut crate::VectorcraftApp, p: serde_json::Value| app.run("window.control.options", p);
    assert_eq!(run(&mut app, json!({"group": "opacity", "visible": false})).unwrap(), json!({"group": "opacity", "visible": false}));
    assert_eq!(checked(&app, "opacity"), Some(false));
    assert_eq!(run(&mut app, json!({"group": "opacity", "visible": false})).unwrap(), json!({"group": "opacity", "visible": false}), "off stays off");
    assert_eq!(run(&mut app, json!({"group": "opacity"})).unwrap(), json!({"group": "opacity", "visible": true}), "toggled on");
    assert_eq!(run(&mut app, json!({"group": "transform"})).unwrap(), json!({"group": "transform", "visible": false}), "toggled off");
    assert_eq!(run(&mut app, json!({"group": "transform", "visible": null})).unwrap(), json!({"group": "transform", "visible": true}));
    assert_eq!(run(&mut app, json!({"group": "paragraph", "visible": false})).unwrap()["visible"], json!(false));
    let before = app.ui.control_bar_hidden_groups.clone();
    for (p, err) in [
        (json!({"group": "stroke"}), "`group` must be one of"),
        (json!({"group": "Opacity"}), "`group` must be one of"),
        (json!({"group": 1}), "`group` must be one of"),
        (json!({}), "`group` must be one of"),
        (json!({"group": "paragraph", "visible": "true"}), "`visible` must be true or false"),
        (json!({"group": "opacity", "visible": 0}), "`visible` must be true or false"),
    ] {
        let e = run(&mut app, p.clone()).unwrap_err();
        assert!(e.starts_with(err), "{p}: {e}");
        assert_eq!(app.ui.control_bar_hidden_groups, before, "{p} changes nothing");
    }
    assert_eq!(checked(&app, "paragraph"), Some(false));
    assert_eq!(checked(&app, "stroke"), Some(false), "an unknown group is never checked");
}

/// The Anchor Points group holds Convert and Anchors for direct-selected anchors; off, the bar keeps
/// its Anchor Point label.
#[test]
fn the_anchor_points_group_holds_convert_and_anchors() {
    use crate::tests_removeanchors::{control_frame, has};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0]]})).unwrap();
    let ctx = crate::testing::ui_context();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(has(&bar, "Convert:") && has(&bar, "Anchors:"), "{bar:?}");
    app.run("window.control.options", json!({"group": "anchors", "visible": false})).unwrap();
    let bar = control_frame(&mut app, &ctx, vec![]);
    assert!(!has(&bar, "Convert:") && !has(&bar, "Anchors:"), "{bar:?}");
    assert!(has(&bar, "Anchor Point") && has(&bar, "Stroke:"), "{bar:?}");
}

/// With three corners of a path Direct-Selected, the Control bar's Corners link opens the Corners
/// pop-up; a kind picked there sets those three corners and leaves the fourth, in one undo step.
#[test]
fn the_control_bar_corners_link_opens_the_pop_up_for_the_picked_corners() {
    use craft_geom::shapes::CornerKind;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("object.expandShape", json!({})).unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
    let mut bar = crate::tests::panel_harness::Panel::new(app, crate::chrome::control_bar);
    bar.room(egui::vec2(2400.0, 400.0)).frame();
    assert!(bar.shows("Corners") && !bar.shows("Chamfer"), "the pop-up starts closed");
    bar.click("Corners");
    for name in ["Round", "Inverted Round", "Chamfer", "Radius", "Relative", "Absolute"] {
        assert!(bar.shows(name), "the pop-up has {name}");
    }
    let depth = bar.app().session.doc().unwrap().history.undo.len();
    bar.click("Chamfer");
    assert_eq!(bar.app().session.doc().unwrap().history.undo.len(), depth + 1, "one undo step");
    let n = bar.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().clone();
    let lc = vectorcraft_doc::LiveCorners::of(&n).unwrap();
    assert_eq!((0..4).map(|k| lc.kind(k)).collect::<Vec<_>>(), [CornerKind::Chamfer, CornerKind::Chamfer, CornerKind::Chamfer, CornerKind::Round]);
}

/// An unfinished Opacity expression in the Control bar belongs to the object it was typed for: after another object
/// with the same opacity is selected, the field shows that object's value, and further typing starts a new value
/// instead of finishing the old expression.
#[test]
fn the_control_bar_opacity_drops_an_unfinished_value_when_the_selection_changes() {
    use egui::{Key, Modifiers};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 50, "width": 40, "height": 40})).unwrap()["id"].clone()
    };
    let (a, b) = (rect(&mut app, 20.0), rect(&mut app, 200.0));
    app.run("transparency.set", json!({"ids": [a, b], "opacity": 50})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let opacity = |bar: &crate::tests::panel_harness::Panel, id: &serde_json::Value| {
        bar.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().opacity
    };
    let mut bar = crate::tests::panel_harness::Panel::new(app, crate::chrome::control_bar);
    bar.room(egui::vec2(2400.0, 300.0)).frame();
    bar.click_role("Opacity:", Role::SPIN_BUTTON);
    bar.key(Key::A, Modifiers::COMMAND);
    bar.type_text("20+");
    bar.app().run("select.set", json!({"ids": [b]})).unwrap();
    bar.frame();
    assert_eq!(bar.value_role("Opacity:", Role::SPIN_BUTTON).as_deref(), Some("50%"), "the field shows the other object's value");
    bar.type_text("1");
    bar.key(Key::Enter, Modifiers::NONE);
    assert_eq!((opacity(&bar, &a), opacity(&bar, &b)), (0.5, 0.01), "the typing gives the other object 1%, not 20+1");
}

/// With a part of a dynamic symbol instance selected, the Control bar's Opacity shows and edits the part's opacity, as
/// the Transparency panel does, and the instance's own opacity shows again once the whole instance is selected.
#[test]
fn the_control_bar_opacity_shows_and_edits_a_selected_symbol_part() {
    use egui::{Key, Modifiers};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let rect = |app: &mut crate::VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 50, "width": 40, "height": 40})).unwrap()["id"].clone()
    };
    let (left, right) = (rect(&mut app, 20.0), rect(&mut app, 200.0));
    let instance = app.run("symbol.new", json!({"name": "Pair", "ids": [left, right], "type": "dynamic"})).unwrap()["id"].clone();
    app.run("transparency.set", json!({"id": instance, "opacity": 75})).unwrap();
    app.run("symbol.instance.setAppearance", json!({"id": instance, "path": [0], "opacity": 50})).unwrap();
    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    let mut bar = crate::tests::panel_harness::Panel::new(app, crate::chrome::control_bar);
    bar.room(egui::vec2(2400.0, 300.0)).frame();
    assert_eq!(bar.value_role("Opacity:", Role::SPIN_BUTTON).as_deref(), Some("50%"), "the field shows the part's opacity");

    bar.click_role("Opacity:", Role::SPIN_BUTTON);
    bar.key(Key::A, Modifiers::COMMAND);
    bar.type_text("30");
    bar.key(Key::Enter, Modifiers::NONE);
    bar.frame();
    assert_eq!(bar.app().session.transparency_info().opacity.map(f64::round), Some(30.0), "the part takes the typed value");
    let node = vectorcraft_doc::NodeId(instance.as_u64().unwrap());
    assert_eq!(bar.app().session.active().unwrap().doc.node(node).unwrap().opacity, 0.75, "the instance keeps its opacity");
    assert_eq!(bar.value_role("Opacity:", Role::SPIN_BUTTON).as_deref(), Some("30%"));

    bar.app().run("select.set", json!({"ids": [instance]})).unwrap();
    bar.frame();
    assert_eq!(bar.value_role("Opacity:", Role::SPIN_BUTTON).as_deref(), Some("75%"), "the whole instance shows its own opacity");
}

/// The arrow keys step the Control bar's Opacity by one percent at every press: 51% reads back from its f32 as
/// 50.999999%, and the next Up still goes to 52%, as 99% going Down goes to 98%.
#[test]
fn the_control_bar_opacity_steps_at_every_arrow_press() {
    use egui::{Key, Modifiers};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 20, "y": 50, "width": 40, "height": 40})).unwrap()["id"].clone();
    let node = vectorcraft_doc::NodeId(id.as_u64().unwrap());
    let mut bar = crate::tests::panel_harness::Panel::new(app, crate::chrome::control_bar);
    bar.room(egui::vec2(2400.0, 300.0)).frame();
    for (start, key, steps) in [(50, Key::ArrowUp, [51.0, 52.0, 53.0]), (100, Key::ArrowDown, [99.0, 98.0, 97.0])] {
        bar.app().run("transparency.set", json!({"ids": [id], "opacity": start})).unwrap();
        bar.frame();
        bar.click_role("Opacity:", Role::SPIN_BUTTON);
        for percent in steps {
            bar.key(key, Modifiers::NONE);
            let opacity = bar.app().session.active().unwrap().doc.node(node).unwrap().opacity;
            assert_eq!(opacity, (percent / 100.0) as f32, "{key:?} from {start}% reaches {percent}%");
        }
    }
}

/// The Control bar over a document with two squares at 50% and 80% opacity, the first selected, with the squares' ids.
fn opacity_bar() -> (crate::tests::panel_harness::Panel, [vectorcraft_doc::NodeId; 2]) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let ids = [(20, 50), (200, 80)].map(|(x, opacity)| {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 50, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.run("transparency.set", json!({"ids": [id], "opacity": opacity})).unwrap();
        vectorcraft_doc::NodeId(id)
    });
    app.run("select.set", json!({"ids": [ids[0].0]})).unwrap();
    let mut bar = crate::tests::panel_harness::Panel::new(app, crate::chrome::control_bar);
    bar.room(egui::vec2(2400.0, 300.0)).frame();
    (bar, ids)
}

/// The opacity of each of `ids` in whole percent, and how many undo steps the document has.
fn opacities(bar: &crate::tests::panel_harness::Panel, ids: [vectorcraft_doc::NodeId; 2]) -> ([i32; 2], usize) {
    let app = bar.app();
    let st = app.session.active().unwrap();
    (ids.map(|id| (st.doc.node(id).unwrap().opacity * 100.0).round() as i32), st.history.undo.len())
}

/// The art follows a wheel run over the Control bar's Opacity before the run ends, and the run is one undo step. Frames
/// with a still pointer preview nothing again, and a run back to the opacity it began with adds no undo step.
#[test]
fn a_wheel_run_on_the_control_bar_opacity_shows_on_the_art_as_it_turns() {
    let (mut bar, ids) = opacity_bar();
    let depth = opacities(&bar, ids).1;
    bar.wheel_field("Opacity:", 1);
    assert_eq!(opacities(&bar, ids), ([51, 80], depth), "the first notch shows");
    bar.wheel_on("Opacity:", 2);
    assert_eq!(opacities(&bar, ids), ([53, 80], depth), "each notch shows before the run ends");
    let revision = |bar: &crate::tests::panel_harness::Panel| bar.app().session.active().unwrap().revision;
    let before = revision(&bar);
    bar.frame();
    bar.frame();
    assert_eq!(revision(&bar), before, "a still pointer changes nothing");
    bar.end_wheel();
    assert_eq!(opacities(&bar, ids), ([53, 80], depth + 1), "the run is one undo step");
    bar.app().run("edit.undo", json!({})).unwrap();
    bar.frame();
    assert_eq!(opacities(&bar, ids), ([50, 80], depth));

    bar.wheel_field("Opacity:", 2);
    bar.wheel_on("Opacity:", -2);
    bar.end_wheel();
    assert_eq!(opacities(&bar, ids), ([50, 80], depth), "back at 50%, nothing to undo");
}

/// The art follows a drag on the Control bar's Opacity: link, whose release is one undo step and whose Escape puts the
/// old value back.
#[test]
fn a_drag_on_the_control_bar_opacity_label_shows_on_the_art() {
    use egui::{Key, Modifiers};
    let (mut bar, ids) = opacity_bar();
    let depth = opacities(&bar, ids).1;
    let link = |bar: &crate::tests::panel_harness::Panel| {
        let field = bar.rect_role("Opacity:", Role::SPIN_BUTTON);
        bar.painted("Opacity:").into_iter().find(|r| r.right() <= field.left()).expect("the Opacity: link").center()
    };
    let from = link(&bar);
    bar.drag_hold_between(from, from + egui::vec2(20.0, 0.0));
    let (dragged, steps) = opacities(&bar, ids);
    assert!(dragged[0] > 50 && dragged[1] == 80, "the art follows the drag: {dragged:?}");
    assert_eq!(steps, depth, "the drag is not over");
    bar.release();
    assert_eq!(opacities(&bar, ids), (dragged, depth + 1), "the release keeps the value as one undo step");

    bar.app().run("edit.undo", json!({})).unwrap();
    bar.frame();
    let from = link(&bar);
    bar.drag_hold_between(from, from + egui::vec2(20.0, 0.0));
    assert!(opacities(&bar, ids).0[0] > 50);
    bar.key(Key::Escape, Modifiers::NONE);
    assert_eq!(opacities(&bar, ids), ([50, 80], depth), "Escape puts the old value back");
    bar.release();
    assert_eq!(opacities(&bar, ids), ([50, 80], depth), "the release after Escape changes nothing");
}

/// A wheel run over the Control bar's Opacity stays with the object it began on when another is selected before it
/// ends, and one over two objects whose opacities differ sets both.
#[test]
fn a_wheel_run_on_the_control_bar_opacity_keeps_its_objects() {
    let (mut bar, ids) = opacity_bar();
    let depth = opacities(&bar, ids).1;
    bar.wheel_field("Opacity:", 2);
    bar.app().run("select.set", json!({"ids": [ids[1].0]})).unwrap();
    bar.frame();
    bar.wheel_on("Opacity:", 2);
    bar.end_wheel();
    assert_eq!(opacities(&bar, ids), ([52, 80], depth + 1), "the first object keeps 52%, the second takes no notch");

    bar.app().run("select.set", json!({"ids": [ids[0].0, ids[1].0]})).unwrap();
    bar.frame();
    bar.wheel_field("Opacity:", 1);
    assert_eq!(opacities(&bar, ids), ([53, 53], depth + 1), "both objects show the value");
    bar.end_wheel();
    assert_eq!(opacities(&bar, ids), ([53, 53], depth + 2));
    bar.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(opacities(&bar, ids), ([52, 80], depth + 1), "one Undo gives each its own back");
}

/// The art follows a value as it is typed into the Control bar's Opacity: Escape puts the old value back, and Enter keeps
/// the typed one as one undo step.
#[test]
fn typing_in_the_control_bar_opacity_shows_on_the_art() {
    use egui::{Key, Modifiers};
    let (mut bar, ids) = opacity_bar();
    let depth = opacities(&bar, ids).1;
    for (end, want) in [(Key::Escape, ([50, 80], depth)), (Key::Enter, ([25, 80], depth + 1))] {
        bar.click_role("Opacity:", Role::SPIN_BUTTON);
        bar.key(Key::A, Modifiers::COMMAND);
        bar.type_text("2");
        bar.type_text("5");
        assert_eq!(opacities(&bar, ids), ([25, 80], depth), "the typed value shows");
        bar.key(end, Modifiers::NONE);
        assert_eq!(opacities(&bar, ids), want, "{end:?}");
    }

    // A field emptied after a value showed enters nothing and leaves no preview open.
    bar.click_role("Opacity:", Role::SPIN_BUTTON);
    bar.key(Key::A, Modifiers::COMMAND);
    bar.type_text("7");
    assert_eq!(opacities(&bar, ids).0, [7, 80]);
    bar.key(Key::A, Modifiers::COMMAND);
    bar.key(Key::Backspace, Modifiers::NONE);
    bar.key(Key::Enter, Modifiers::NONE);
    assert!(!bar.app().session.in_interaction(), "no preview is open: {:?}", opacities(&bar, ids));
    assert_eq!(opacities(&bar, ids), ([25, 80], depth + 1));
}

/// A wheel run over the Control bar's Opacity that another document interrupts stays with its own document.
#[test]
fn a_wheel_run_on_the_control_bar_opacity_stays_in_its_document() {
    let (mut bar, ids) = opacity_bar();
    bar.wheel_field("Opacity:", 2);
    bar.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    bar.frame();
    bar.end_wheel();
    bar.app().run("window.previousDocument", json!({})).unwrap();
    bar.frame();
    assert_eq!(opacities(&bar, ids).0, [52, 80]);
}

/// An Opacity edit ends when the Control bar stops showing the field or nothing stays selected: the art keeps the value
/// it showed, as one undo step, and no preview stays open.
#[test]
fn a_control_bar_opacity_edit_ends_when_its_field_or_its_objects_go() {
    use egui::{Key, Modifiers};
    for (typed, hides) in [(false, true), (true, true), (false, false), (true, false)] {
        let (mut bar, ids) = opacity_bar();
        if !hides {
            // With the other groups off, the field stays the same control when nothing is selected.
            let others = crate::chrome::CONTROL_BAR_GROUPS.iter().filter(|g| **g != "opacity").map(|g| g.to_string()).collect();
            bar.app().ui.control_bar_hidden_groups = others;
            bar.frame();
        }
        let depth = opacities(&bar, ids).1;
        if typed {
            bar.click_role("Opacity:", Role::SPIN_BUTTON);
            bar.key(Key::A, Modifiers::COMMAND);
            bar.type_text("52");
        } else {
            bar.wheel_field("Opacity:", 2);
        }
        let case = format!("typed {typed}, hides {hides}");
        assert_eq!(opacities(&bar, ids), ([52, 80], depth), "{case}: the value shows");
        if hides {
            bar.app().ui.control_bar_hidden_groups.insert("opacity".into());
        } else {
            bar.app().run("select.none", json!({})).unwrap();
        }
        bar.frame();
        bar.end_wheel();
        assert!(!bar.app().session.in_interaction(), "{case}: no preview is open");
        assert_eq!(opacities(&bar, ids), ([52, 80], depth + 1), "{case}: the value stays as one undo step");
        assert_eq!(bar.app().session.active().unwrap().selection.objects.is_empty(), !hides, "{case}: the selection stays as it was set");
        bar.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(opacities(&bar, ids).0, [50, 80], "{case}");
    }
}

/// The art follows a wheel run over the Control bar's Corner Radius before the run ends, and the run is one undo step
/// that rounds the Direct-Selected corner alone.
#[test]
fn a_wheel_run_on_the_control_bar_corner_radius_shows_on_the_art_as_it_turns() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("object.expandShape", json!({})).unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let mut bar = crate::tests::panel_harness::Panel::new(app, crate::chrome::control_bar);
    bar.room(egui::vec2(2400.0, 400.0)).frame();
    let radii = |bar: &crate::tests::panel_harness::Panel| {
        let n = bar.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        let corners = vectorcraft_doc::LiveCorners::of(&n).unwrap();
        (0..4).map(|k| corners.radius(k)).collect::<Vec<_>>()
    };
    let depth = |bar: &crate::tests::panel_harness::Panel| bar.app().session.active().unwrap().history.undo.len();
    let before = depth(&bar);
    bar.wheel_field("Corner Radius:", 1);
    assert_eq!(radii(&bar), [1.0, 0.0, 0.0, 0.0], "the first notch shows");
    bar.wheel_on("Corner Radius:", 2);
    assert_eq!(radii(&bar), [3.0, 0.0, 0.0, 0.0], "each notch shows before the run ends");
    bar.end_wheel();
    assert_eq!((radii(&bar), depth(&bar)), (vec![3.0, 0.0, 0.0, 0.0], before + 1), "the run is one undo step");
    bar.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(radii(&bar), [0.0; 4]);

    // A field emptied after a value showed enters nothing.
    bar.click_role("Corner Radius:", Role::SPIN_BUTTON);
    bar.key(egui::Key::A, egui::Modifiers::COMMAND);
    bar.type_text("7");
    assert_eq!(radii(&bar), [7.0, 0.0, 0.0, 0.0]);
    bar.key(egui::Key::A, egui::Modifiers::COMMAND);
    bar.key(egui::Key::Backspace, egui::Modifiers::NONE);
    bar.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!((radii(&bar), depth(&bar)), (vec![0.0; 4], before));
}

/// File › Revert drops an unfinished Opacity expression in the Control bar, though the reverted document has the same
/// object, with the same opacity, selected again before the next frame.
#[test]
fn the_control_bar_opacity_drops_an_unfinished_value_on_file_revert() {
    use egui::{Key, Modifiers};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 20, "y": 50, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("transparency.set", json!({"ids": [a], "opacity": 50})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("control-bar-opacity-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Opacity.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the rectangle as saved.
    app.run("shape.rectangle", json!({"x": 200, "y": 50, "width": 40, "height": 40})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut bar = crate::tests::panel_harness::Panel::new(app, crate::chrome::control_bar);
    bar.room(egui::vec2(2400.0, 300.0)).frame();
    bar.click_role("Opacity:", Role::SPIN_BUTTON);
    bar.key(Key::A, Modifiers::COMMAND);
    bar.type_text("20+");
    bar.app().run("file.revert", json!({"confirmed": true})).unwrap();
    bar.app().run("select.set", json!({"ids": [a]})).unwrap();
    bar.type_text("1");
    bar.key(Key::Enter, Modifiers::NONE);
    let opacity = bar.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a.as_u64().unwrap())).unwrap().opacity;
    assert_eq!(opacity, 0.01, "Revert drops the unfinished value: 1%, not 20+1");
}

/// A radius typed into the Control bar's Corner Radius field and not yet entered is dropped when
/// another corner with the same radius is Direct-Selected: Enter sets only what was typed after.
#[test]
fn the_control_bar_corner_radius_drops_an_unfinished_value_when_the_corners_change() {
    use egui::{Key, Modifiers};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = crate::VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("object.expandShape", json!({})).unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let mut bar = crate::tests::panel_harness::Panel::new(app, crate::chrome::control_bar);
    bar.room(egui::vec2(2400.0, 400.0)).frame();
    bar.click_role("Corner Radius:", Role::SPIN_BUTTON);
    bar.key(Key::A, Modifiers::COMMAND);
    bar.type_text("3+");
    bar.app().run("select.anchors", json!({"id": id, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    bar.frame();
    assert_eq!(bar.value_role("Corner Radius:", Role::SPIN_BUTTON).as_deref(), Some("0 pt"), "the field shows the new corner's radius");
    bar.type_text("1");
    bar.key(Key::Enter, Modifiers::NONE);
    let n = bar.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let lc = vectorcraft_doc::LiveCorners::of(&n).unwrap();
    assert_eq!((0..4).map(|k| lc.radius(k)).collect::<Vec<_>>(), [0.0, 1.0, 0.0, 0.0], "the second corner takes 1 pt, not 3+1");
}
