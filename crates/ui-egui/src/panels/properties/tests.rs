// PLAN: control names are the accessible names of the controls (a field "X", not its label "X:"); a name that
// differs from the one assumed here fails with the visible names listed.
use egui::{Event, Key, Modifiers};
use serde_json::Value;
use vectorcraft_engine::Session;

use super::appearance_section::global_edit_results;
use super::*;
use crate::i18n::LangExt;
use crate::tests::panel_harness::Panel;
use crate::tests::synthetic::key_frame;

#[test]
fn remove_background_is_unavailable_for_a_selected_cmyk_image() {
    let mut app = new_app();
    let inks = vectorcraft_doc::cmyk::Inks::new(4, 2, [0, 0, 0, 0].repeat(8)).unwrap();
    let image = vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap();
    let data = vectorcraft_format::base64_encode(&image.bytes);
    let ids = app.run("file.place", json!({"name": "cmyk.tif", "dataBase64": data, "at": [100, 100], "link": false})).unwrap()["ids"].clone();
    app.run("select.set", json!({"ids": ids})).unwrap();

    let command = crate::addons::image::REMOVE_BACKGROUND;
    assert!(!quick_actions::shown(&mut app).iter().any(|action| action.id == command));
    assert!(!crate::menus::enabled(&app, command));
    let error = app.run(command, json!({})).unwrap_err();
    assert!(error.contains("a CMYK image has no transparency to set"), "{error}");
}

#[test]
fn connect_selected_end_points_follows_join_availability() {
    let mut app = new_app();
    let closed = app.run("path.create", json!({"d": "M10 10 L110 10 L110 80 L10 80 Z"})).unwrap()["id"].clone();
    app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
    app.run("select.anchors", json!({"id": closed, "anchors": [[0, 0]]})).unwrap();
    let mut panel = Panel::new(app, show);
    let button = "Connect Selected End Points";
    assert!(!panel.enabled(button), "a closed path with one picked anchor cannot join");

    let open = panel.app().run("path.create", json!({"d": "M10 10 L110 10 L110 80"})).unwrap()["id"].clone();
    panel.app().run("select.anchors", json!({"id": open, "anchors": [[0, 0]]})).unwrap();
    panel.frame();
    assert!(panel.enabled(button), "an open path with one picked end can close");
    panel.click(button);
    let app = panel.app();
    let path = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(open.as_u64().unwrap())).unwrap().path_data().unwrap();
    assert!(path.is_closed());
}

#[test]
fn the_properties_panel_shows_geometric_angle_for_a_single_straight_segment() {
    let mut app = new_app();
    let id = app.run("path.create", json!({"d": "M40 150 L140 50"})).unwrap()["id"].clone();
    let mut panel = Panel::new(app, super::transform_section::transform_section);
    assert!(panel.shows("Segment Angle") && panel.shows("45.0°"));
    panel
        .app()
        .run(
            "path.setAnchors",
            json!({"id": id, "subpaths": [{"closed": false, "anchors": [
                {"x": 40, "y": 150, "out": [70, 140]},
                {"x": 140, "y": 50, "in": [110, 80]}
            ]}]}),
        )
        .unwrap();
    panel.frame();
    assert!(!panel.shows("Segment Angle"), "a curve has no single geometric direction");
}

#[test]
fn selection_properties_focus_rejects_presentation_and_clears_pending_focus() {
    let mut app = new_app();
    let selected = rect(&mut app, 20.0, 20.0, 80.0, 40.0);
    app.run("select.set", json!({"ids": [selected]})).unwrap();
    let command = "window.focusSelectionProperties";
    // All modes that show panels accept the request, including both full screen modes.
    for mode in 0..3 {
        app.run("view.screenMode", json!({"mode": mode})).unwrap();
        app.run(command, json!({})).unwrap();
        assert!(app.ui.properties_panel.focus_selection.is_some());
    }
    app.run("view.presentation", json!({})).unwrap();
    app.run("window.panel.close", json!({"panel": "properties"})).unwrap();
    let layout = crate::panel_docking::layout_of(&app.ui).clone();
    let open_panel = app.ui.open_panel.clone();
    assert_eq!(app.run(command, json!({})).unwrap_err(), "panels can't be shown in Presentation Mode");
    assert!(app.ui.properties_panel.focus_selection.is_none(), "rejection leaves no deferred request");
    assert_eq!(crate::panel_docking::layout_of(&app.ui), &layout, "rejection leaves Properties closed");
    assert_eq!(app.ui.open_panel, open_panel, "rejection opens no flyout");
    app.run("view.screenMode", json!({"mode": 0})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    assert!(panel.app().ui.properties_panel.focus_selection.is_none(), "leaving Presentation Mode cannot revive the request");
    assert!(!panel.focused("Rotate"), "the rejected request cannot take keyboard focus later");
    panel.app().run(command, json!({})).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.focused("Rotate"));
    panel.type_text("90");
    panel.key(Key::Enter, Modifiers::NONE);
    let bounds = panel.app().run("document.node", json!({"id": selected, "summary": true})).unwrap()["bounds"].clone();
    assert!(bounds["width"].as_f64().unwrap() < bounds["height"].as_f64().unwrap(), "a fresh request rotates the artwork: {bounds}");
}

#[test]
fn selection_properties_focus_accepts_keyboard_input_and_discards_stale_requests() {
    let mut app = new_app();
    let selected = rect(&mut app, 20.0, 20.0, 80.0, 40.0);
    let other = rect(&mut app, 120.0, 20.0, 80.0, 40.0);
    app.run("select.set", json!({"ids": [selected.clone()]})).unwrap();
    let mut panel = Panel::new(app, show);

    let command = "window.focusSelectionProperties";
    assert_eq!(panel.app().run(command, json!({})), Ok(json!({"field": "rotate"})));
    panel.frame();
    panel.frame();
    panel.type_text("90");
    panel.key(Key::Enter, Modifiers::NONE);
    let bounds = panel.app().run("document.node", json!({"id": selected, "summary": true})).unwrap()["bounds"].clone();
    assert!((bounds["width"].as_f64().unwrap() - 40.0).abs() < 0.01, "{bounds}");

    panel.app().run(command, json!({})).unwrap();
    panel.app().run("select.set", json!({"ids": [other]})).unwrap();
    panel.frame();
    assert!(panel.app().ui.properties_panel.focus_selection.is_none());
    panel.app().run("select.none", json!({})).unwrap();
    assert!(panel.app().run(command, json!({})).is_err());
}

#[test]
fn selection_properties_focus_cancels_when_properties_is_hidden() {
    for (hide, params) in [
        ("window.panel.close", json!({"panel": "properties"})),
        ("window.panel.activate", json!({"panel": "layers"})),
        ("window.collapseDock", json!({"collapsed": true})),
        ("view.presentation", json!({})),
    ] {
        let mut app = new_app();
        let selected = rect(&mut app, 20.0, 20.0, 80.0, 40.0);
        app.run("select.set", json!({"ids": [selected]})).unwrap();
        app.run("window.focusSelectionProperties", json!({})).unwrap();
        // A failed close must preserve the request while Properties remains visible.
        assert!(app.run("window.panel.close", json!({"panel": "missing"})).is_err());
        assert!(app.ui.properties_panel.focus_selection.is_some());
        app.run(hide, params).unwrap();
        assert!(app.ui.properties_panel.focus_selection.is_none(), "{hide} must cancel pending focus");
        app.run("view.screenMode", json!({"mode": 0})).unwrap();
        app.run("window.collapseDock", json!({"collapsed": false})).unwrap();
        app.run("window.panel.activate", json!({"panel": "properties"})).unwrap();
        let mut panel = Panel::new(app, show);
        assert!(!panel.focused("Rotate"), "reopening after {hide} cannot revive focus");
        panel.app().run("window.focusSelectionProperties", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.focused("Rotate"), "a fresh request works after {hide}");
    }
}

#[test]
fn selection_properties_focus_tracks_anchor_and_segment_identity() {
    for (command, key) in [("select.anchors", "anchors"), ("select.segments", "segments")] {
        let mut app = new_app();
        let selected = rect(&mut app, 20.0, 20.0, 80.0, 40.0);
        app.run(command, json!({"id": selected, key: [[0, 0], [0, 1]]})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.app().run("window.focusSelectionProperties", json!({})).unwrap();
        // A rejected selection edit leaves the original target intact.
        assert!(panel.app().run(command, json!({"id": selected, key: [[0, 0], [0, 1]], "mode": "invalid"})).is_err());
        assert!(panel.app().ui.properties_panel.focus_selection.is_some());
        panel.frame();
        panel.frame();
        assert!(panel.focused("Rotate"), "unchanged {key} accept focus");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.app().run("window.focusSelectionProperties", json!({})).unwrap();
        panel.app().run(command, json!({"id": selected, key: [[0, 1], [0, 2]]})).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.app().ui.properties_panel.focus_selection.is_none());
        assert!(!panel.focused("Rotate"), "different {key} must cancel focus even with the same count");
        panel.app().run("window.focusSelectionProperties", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.focused("Rotate"), "a fresh request accepts the changed {key}");
    }
}

/// Two selected groups offer Ungroup and not Isolate Group. The same holds when a path is
/// selected ahead of a group, and when a group that holds another group is selected with other art.
/// Make Clipping Mask accepts a path or a plain group of paths in front of other art.
#[test]
fn standalone_quick_actions_follows_document_selection_and_artboard_tool() {
    assert!(crate::state::all_panels().any(|(id, label)| id == QUICK_ACTIONS_ID && label == "Quick Actions"));
    let mut app = new_app();
    app.run("window.panel", json!({"panel": QUICK_ACTIONS_ID, "open": true})).unwrap();
    let mut panel = Panel::new(app, show_quick_actions);
    assert!(panel.shows("Document Setup") && panel.shows("Preferences"));
    let a = rect(&mut panel.app(), 20.0, 20.0, 40.0, 30.0);
    let b = rect(&mut panel.app(), 90.0, 20.0, 40.0, 30.0);
    panel.app().run("select.set", json!({"ids": [a, b]})).unwrap();
    panel.frame();
    assert!(panel.shows("Group") && !panel.shows("Document Setup"));
    panel.click("Group");
    panel.frame();
    assert!(panel.shows("Ungroup"));
    panel.app().run("tool.select", json!({"tool": "artboard"})).unwrap();
    panel.frame();
    assert!(panel.shows("Rearrange All") && panel.shows("Exit"));
    panel.click("Exit");
    assert_eq!(panel.app().session.tool_id(), "selection");
}

#[test]
fn two_groups_offer_ungroup_without_isolate_group() {
    let mut app = new_app();
    let (first, second) = (group_at(&mut app, 20.0), group_at(&mut app, 160.0));
    // The later group is first in the selection, so a check of only the first node still sees a group.
    app.run("select.set", json!({"ids": [second, first]})).unwrap();

    let mut panel = Panel::new(app, quick_action_buttons);
    assert!(panel.shows("Ungroup") && !panel.shows("Isolate Group"));
    assert!(panel.shows("Make Clipping Mask"), "a plain group of paths can clip");
    assert!(!panel.shows("Unite"), "groups are not a vector selection");
    // A path selected ahead of a group that itself holds a group.
    let inner = group_at(&mut panel.app(), 300.0);
    let beside = rect(&mut panel.app(), 380.0, 20.0, 30.0, 30.0);
    panel.app().run("select.set", json!({"ids": [inner, beside]})).unwrap();
    let outer = panel.app().run("object.group", json!({})).unwrap()["id"].clone();
    let ahead = rect(&mut panel.app(), 20.0, 120.0, 24.0, 24.0);
    panel.app().run("select.set", json!({"ids": [ahead, outer]})).unwrap();
    panel.frame();
    assert!(panel.shows("Ungroup") && !panel.shows("Isolate Group"), "path then nested group");
    assert!(panel.shows("Group"));
    assert!(panel.shows("Make Clipping Mask"), "the front path can clip the nested group");
    assert!(!panel.shows("Unite"), "a group in the selection");

    panel.app().run("object.arrange.bringToFront", json!({"ids": [outer]})).unwrap();
    panel.app().run("select.set", json!({"ids": [ahead, outer]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Make Clipping Mask"), "the front group contains a nested group");
}

/// One selected group offers Ungroup and Isolate Group, including a group that holds another group.
#[test]
fn one_group_offers_ungroup_and_isolate_group() {
    let mut app = new_app();
    let inner = group_at(&mut app, 20.0);
    let beside = rect(&mut app, 120.0, 20.0, 30.0, 30.0);
    app.run("select.set", json!({"ids": [inner, beside]})).unwrap();
    let outer = app.run("object.group", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [outer]})).unwrap();

    let panel = Panel::new(app, quick_action_buttons);
    assert!(panel.shows("Ungroup") && panel.shows("Isolate Group"));
    assert!(!panel.shows("Unite") && !panel.shows("Make Clipping Mask"), "one group");
}

/// A clip group offers Ungroup while Ungroup Keeps Clipping Masks is off, and not while it is on; a plain group
/// selected with it still offers Ungroup.
#[test]
fn ungroup_keeps_clipping_masks_hides_ungroup_for_a_clip_group() {
    let mut app = new_app();
    let (art, mask) = (rect(&mut app, 20.0, 20.0, 80.0, 80.0), rect(&mut app, 30.0, 30.0, 40.0, 40.0));
    let clip = app.run("object.clippingMask.make", json!({"ids": [art, mask]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [clip]})).unwrap();

    let mut panel = Panel::new(app, quick_action_buttons);
    assert!(panel.shows("Ungroup"), "off: a clip group offers Ungroup");
    panel.app().run("prefs.set", json!({"key": "ungroupKeepsClippingMasks", "value": true})).unwrap();
    panel.frame();
    assert!(!panel.shows("Ungroup"), "on: a clip group does not offer Ungroup");
    let plain = group_at(&mut panel.app(), 200.0);
    panel.app().run("select.set", json!({"ids": [clip, plain]})).unwrap();
    panel.frame();
    assert!(panel.shows("Ungroup"), "on: a plain group selected with it still offers Ungroup");
}

/// Several paths, or a compound path with another path, offer Group, Make Clipping Mask and Unite.
/// Unite joins them in one undo step. A path selected with type does not offer Unite.
#[test]
fn several_paths_offer_group_clipping_mask_and_unite() {
    let mut app = new_app();
    let (a, b) = (rect(&mut app, 20.0, 20.0, 40.0, 40.0), rect(&mut app, 80.0, 20.0, 40.0, 40.0));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();

    let mut panel = Panel::new(app, quick_action_buttons);
    assert!(panel.shows("Group") && panel.shows("Make Clipping Mask") && panel.shows("Unite"));
    let before = panel.app().session.active().unwrap().selection.objects.len();
    let depth = undo_depth(&panel.app());
    panel.click("Unite");
    let after = panel.app().session.active().unwrap().selection.objects.len();
    assert!(after < before, "Unite joins the paths");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(panel.app().session.active().unwrap().selection.objects.len(), before, "Undo restores the paths");
    // A compound path and another path.
    panel.app().run("select.set", json!({"ids": [a.clone(), b.clone()]})).unwrap();
    let compound = panel.app().run("object.compoundPath.make", json!({})).unwrap()["id"].clone();
    let c = rect(&mut panel.app(), 160.0, 20.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [compound, c]})).unwrap();
    panel.frame();
    assert!(panel.shows("Group") && panel.shows("Make Clipping Mask") && panel.shows("Unite"), "compound path");
    // Type with a path is not a vector-only selection.
    let text = panel.app().run("text.create", json!({"x": 50, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
    panel.app().run("select.set", json!({"ids": [c, text]})).unwrap();
    panel.frame();
    assert!(panel.shows("Group") && !panel.shows("Unite"), "path and type");
}

/// #6333: the Unite Quick Action is the Pathfinder panel's Shape Mode. A click unites the paths;
/// Alt-click makes a compound shape; the Compound Shapes setting swaps the two; selected members of
/// a compound shape take Add.
#[test]
fn the_unite_quick_action_makes_a_compound_shape_on_alt_click() {
    let two_squares = || {
        let mut app = new_app();
        let (a, b) = (rect(&mut app, 20.0, 20.0, 40.0, 40.0), rect(&mut app, 40.0, 40.0, 40.0, 40.0));
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        Panel::new(app, quick_action_buttons)
    };
    let top = |panel: &Panel| {
        let app = panel.app();
        let top = app.session.active().unwrap().doc.layers[0].children().unwrap();
        (top.len(), top.iter().filter(|n| n.is_compound_shape()).count())
    };
    let mut panel = two_squares();
    panel.click("Unite");
    assert_eq!(top(&panel), (1, 0), "a click unites into one path");

    let mut panel = two_squares();
    panel.click_with("Unite", Modifiers::ALT);
    assert_eq!(top(&panel), (1, 1), "Alt-click makes a compound shape");

    // Both members selected and set to Minus Front: Unite gives them Add, keeping the shape.
    let members: Vec<_> = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        st.doc.node(st.selection.objects[0]).unwrap().children().unwrap().iter().map(|n| n.id.0).collect()
    };
    panel.app().run("select.set", json!({"ids": members})).unwrap();
    panel.app().run("object.compoundShape.setMode", json!({"mode": vectorcraft_doc::ShapeMode::Subtract.name()})).unwrap();
    panel.frame();
    panel.click("Unite");
    assert_eq!(top(&panel), (1, 1), "the compound shape is kept");
    assert_eq!(
        vectorcraft_engine::cmd::selected_member_modes(&panel.app().session),
        [vectorcraft_doc::ShapeMode::Add, vectorcraft_doc::ShapeMode::Add],
        "the members take Add"
    );

    // With the Compound Shapes setting on, click and Alt-click swap.
    let mut panel = two_squares();
    panel.app().run("window.pathfinder.compoundShapes", json!({})).unwrap();
    panel.click("Unite");
    assert_eq!(top(&panel), (1, 1), "with the setting on, a click makes a compound shape");
    let mut panel = two_squares();
    panel.app().run("window.pathfinder.compoundShapes", json!({})).unwrap();
    panel.click_with("Unite", Modifiers::ALT);
    assert_eq!(top(&panel), (1, 0), "with the setting on, Alt-click is permanent");

    // Removed from the row, Unite in the More Quick Actions menu follows the setting too.
    let mut panel = two_squares();
    panel.app().run("window.pathfinder.compoundShapes", json!({})).unwrap();
    panel.app().run("ui.quickActions.remove", json!({"command": "object.pathfinder.unite"})).unwrap();
    panel.frame();
    assert!(!panel.shows("Unite"));
    panel.click("More Quick Actions");
    panel.click_menu_item("Unite");
    panel.frame();
    assert_eq!(top(&panel), (1, 1), "with the setting on, the menu's Unite makes a compound shape");

    // The menu's Unite reads Alt from the click: an Alt released in the same frame, after the click, still counts.
    let mut panel = two_squares();
    panel.app().run("ui.quickActions.remove", json!({"command": "object.pathfinder.unite"})).unwrap();
    panel.frame();
    panel.click("More Quick Actions");
    let at = panel.menu_item_center("Unite");
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::ALT };
    panel.frame_with(vec![Event::PointerMoved(at), button(true), button(false)]);
    panel.frame();
    assert_eq!(top(&panel), (1, 1), "Alt-click on the menu's Unite makes a compound shape when Alt is up by the frame's end");
}

/// One selected clip group has Edit Clipping Path and Edit Contents at the top of the panel,
/// above the Transform section and before every other section, and they select its clipping path
/// or its clipped art; one that clips nothing has Edit Clipping Path alone. A plain group, or a
/// clip group selected with another object, has neither.
#[test]
fn one_clip_group_has_edit_clipping_path_and_edit_contents_at_the_top() {
    let mut app = new_app();
    let art = rect(&mut app, 100.0, 80.0, 200.0, 140.0);
    let mask = app.run("shape.ellipse", json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [art, mask]})).unwrap();
    let group = app.run("object.clippingMask.make", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    let mut panel = Panel::new(app, show);
    let selected = |panel: &Panel| panel.app().session.active().unwrap().selection.objects.iter().map(|n| json!(n.0)).collect::<Vec<_>>();
    assert!(panel.rect("Edit Clipping Path").top() < panel.rect("Transform").top(), "above the Transform section");
    assert!(panel.shows("Edit Contents"));
    panel.click("Edit Contents");
    assert_eq!(selected(&panel), std::slice::from_ref(&art), "Edit Contents selects the clipped art");
    panel.app().run("select.set", json!({"ids": [group]})).unwrap();
    panel.frame();
    panel.click("Edit Clipping Path");
    assert_eq!(selected(&panel), std::slice::from_ref(&mask), "Edit Clipping Path selects the clipping path");
    let neither = |panel: &mut Panel| {
        panel.frame();
        !panel.shows("Edit Clipping Path") && !panel.shows("Edit Contents")
    };
    // The clip group with another object, whichever is selected first.
    let other = rect(&mut panel.app(), 10.0, 10.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [group, other]})).unwrap();
    assert!(neither(&mut panel), "a clip group and another object");
    panel.app().run("select.set", json!({"ids": [other, group]})).unwrap();
    assert!(neither(&mut panel), "another object and a clip group");
    // A plain group.
    let b = rect(&mut panel.app(), 60.0, 10.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [other, b]})).unwrap();
    let plain = panel.app().run("object.group", json!({})).unwrap()["id"].clone();
    panel.app().run("select.set", json!({"ids": [plain]})).unwrap();
    assert!(neither(&mut panel), "a plain group");
    assert!(panel.shows("Ungroup"));
    // A clip group whose clipped art is deleted: Edit Clipping Path alone.
    panel.app().run("select.set", json!({"ids": [art]})).unwrap();
    panel.app().run("edit.clear", json!({})).unwrap();
    panel.app().run("select.set", json!({"ids": [group]})).unwrap();
    panel.frame();
    assert!(panel.shows("Edit Clipping Path") && !panel.shows("Edit Contents"), "nothing to edit");
    panel.click("Edit Clipping Path");
    assert_eq!(selected(&panel), std::slice::from_ref(&mask), "Edit Clipping Path selects the clipping path");
}

/// Selecting a second object, and going back to one, draws the panel in one pass: the sections are measured for the
/// new selection before they are placed, so the frame is not discarded and drawn again. The frame after each change
/// and a frame with no change take one pass too.
#[test]
fn a_selection_change_draws_the_panel_in_one_pass() {
    let mut app = new_app();
    let (a, b) = (rect(&mut app, 20.0, 20.0, 40.0, 40.0), rect(&mut app, 120.0, 20.0, 60.0, 30.0));
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, show);
    let passes = |panel: &mut Panel| {
        let before = panel.ctx().cumulative_pass_nr();
        panel.frame();
        panel.ctx().cumulative_pass_nr() - before
    };
    panel.frame();
    assert_eq!(passes(&mut panel), 1, "a settled frame");
    for round in 0..2 {
        for (what, ids) in [("select two", json!([a, b])), ("select one", json!([b])), ("select the other", json!([a]))] {
            panel.app().run("select.set", json!({ "ids": ids })).unwrap();
            assert_eq!(passes(&mut panel), 1, "{what}, round {round}");
            assert_eq!(passes(&mut panel), 1, "the frame after {what}, round {round}");
        }
    }
}

/// The same selection changes in the whole window, with the Properties panel docked: each frame takes one pass, so
/// the canvas and the other panels are drawn once.
#[test]
fn a_selection_change_draws_the_window_in_one_pass() {
    let mut app = new_app();
    let (a, b) = (rect(&mut app, 20.0, 20.0, 40.0, 40.0), rect(&mut app, 120.0, 20.0, 60.0, 30.0));
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("window.panel", json!({"panel": "properties"})).unwrap();
    let ctx = crate::testing::ui_context();
    let mut time = 0.0;
    let mut passes = |app: &mut VectorcraftApp| {
        time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0))),
            focused: true,
            ..Default::default()
        };
        let before = ctx.cumulative_pass_nr();
        let _ = crate::testing::app_frame(app, &ctx, raw);
        ctx.cumulative_pass_nr() - before
    };
    for _ in 0..4 {
        passes(&mut app);
    }
    assert_eq!(passes(&mut app), 1, "a settled frame");
    for round in 0..2 {
        for (what, ids) in [("select two", json!([a, b])), ("select one", json!([b])), ("select the other", json!([a]))] {
            app.run("select.set", json!({ "ids": ids })).unwrap();
            assert_eq!(passes(&mut app), 1, "{what}, round {round}");
            assert_eq!(passes(&mut app), 1, "the frame after {what}, round {round}");
        }
    }
}

/// Dragging the selected object with the Selection tool, with the Properties panel docked, does not measure the
/// panel's sections on each pointer move, and each frame of the drag takes one pass. The release measures them once
/// for the moved object, and so does an edit made without a drag.
#[test]
fn a_drag_does_not_measure_the_sections_on_each_move() {
    let measures = || SECTION_MEASURES.with(std::cell::Cell::get);
    let mut app = new_app();
    let a = rect(&mut app, 100.0, 100.0, 80.0, 80.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("window.panel", json!({"panel": "properties"})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let mut time = 0.0;
    // One frame with `events` → (the passes it took, the section measures it made).
    let mut frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
        time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0))),
            focused: true,
            events,
            ..Default::default()
        };
        let (pass, measured) = (ctx.cumulative_pass_nr(), measures());
        let _ = crate::testing::app_frame(app, &ctx, raw);
        (ctx.cumulative_pass_nr() - pass, measures() - measured)
    };
    for _ in 0..4 {
        frame(&mut app, vec![]);
    }
    let x = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        st.selection.objects.first().and_then(|id| st.doc.node(*id)).and_then(|n| n.geometric_bounds()).unwrap().x0
    };
    let start_x = x(&app);
    let start = app.canvas_view().unwrap().to_screen(craft::behavior::kurbo::Point::new(140.0, 140.0));
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    frame(&mut app, vec![Event::PointerMoved(start)]);
    assert_eq!(frame(&mut app, vec![button(start, true)]), (1, 0), "the press");
    let mut at = start;
    for step in 1..=6 {
        at = start + egui::vec2(8.0 * step as f32, 5.0 * step as f32);
        assert_eq!(frame(&mut app, vec![Event::PointerMoved(at)]), (1, 0), "move {step} of the drag");
    }
    assert_eq!(frame(&mut app, vec![button(at, false)]), (1, 1), "the release measures the moved object's sections once");
    assert!(x(&app) > start_x, "the drag moved the object");
    assert_eq!(frame(&mut app, vec![]).1, 0, "a settled frame");
    app.run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(frame(&mut app, vec![]).1, 1, "an edit without a drag measures the sections");
}

/// An edit made while an undo group is open, as a scrubbed field's drag makes, is measured once the group ends, also
/// when ending it does not move the document's revision.
#[test]
fn an_edit_during_a_drag_is_measured_when_the_drag_ends_without_a_new_revision() {
    let measures = || SECTION_MEASURES.with(std::cell::Cell::get);
    let mut app = new_app();
    let a = rect(&mut app, 100.0, 100.0, 80.0, 80.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("window.panel", json!({"panel": "properties"})).unwrap();
    let ctx = crate::testing::ui_context();
    let mut time = 0.0;
    let mut frame = |app: &mut VectorcraftApp| {
        time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0))),
            focused: true,
            ..Default::default()
        };
        let measured = measures();
        let _ = crate::testing::app_frame(app, &ctx, raw);
        measures() - measured
    };
    for _ in 0..4 {
        frame(&mut app);
    }
    app.run("edit.undoGroup.begin", json!({})).unwrap();
    assert_eq!(frame(&mut app), 0, "opening the group");
    app.run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(frame(&mut app), 0, "an edit inside the group");
    let revision = app.session.active().unwrap().revision;
    app.run("edit.undoGroup.end", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().revision, revision, "ending the group keeps the revision");
    assert_eq!(frame(&mut app), 1, "the end of the group measures the edit");
    assert_eq!(frame(&mut app), 0, "a settled frame");
}

/// Start Global Edit in Quick Actions starts it on the one selected path, the button then reads
/// Stop Global Edit, and Escape stops it. Selected type has no Start Global Edit button.
#[test]
fn start_global_edit_quick_action_and_escape() {
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
    rect(&mut app, 200.0, 20.0, 80.0, 80.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, show);
    let on = |panel: &Panel| panel.app().session.active().unwrap().global_edit.is_some();
    assert!(panel.shows("Start Global Edit") && !panel.shows("Stop Global Edit"));
    panel.click("Start Global Edit");
    assert!(on(&panel), "the Quick Action starts Global Edit");
    assert_eq!(panel.app().session.active().unwrap().global_edit.as_ref().unwrap().members.len(), 2);
    assert!(panel.shows("Stop Global Edit") && !panel.shows("Start Global Edit"));
    // The escape chain is the app's key stage, which the panel harness does not run.
    let escape = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
    key_frame(&mut panel.app(), &crate::testing::ui_context(), vec![escape]);
    panel.frame();
    assert!(!on(&panel), "Escape stops Global Edit");
    assert!(panel.shows("Start Global Edit"));
    let selection = panel.app().session.active().unwrap().selection.objects.iter().map(|n| json!(n.0)).collect::<Vec<_>>();
    assert_eq!(selection, [a]);
    let t = panel.app().run("text.create", json!({"x": 50, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
    panel.app().run("select.set", json!({"ids": [t]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Start Global Edit"), "type has no Global Edit");
}

/// The Quick Actions' Global Edit Options close when Global Edit starts while they are open, and
/// stay closed once it stops.
#[test]
fn global_edit_starting_closes_the_quick_action_options() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
    rect(&mut app, 200.0, 20.0, 40.0, 40.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, super::appearance_section::global_edit_row);
    let results = global_edit_results(2);
    panel.click("Global Edit Options");
    assert!(panel.app().ui.properties_panel.global_edit_open && panel.shows(&results), "the options open");
    panel.app().run("select.globalEdit", json!({})).unwrap();
    panel.frame();
    assert!(!panel.app().ui.properties_panel.global_edit_open && !panel.shows(&results), "Global Edit starting closes the open options");
    panel.app().run("select.globalEdit", json!({})).unwrap();
    panel.frame();
    panel.frame();
    assert!(!panel.app().ui.properties_panel.global_edit_open && !panel.shows(&results), "the options stay closed once Global Edit stops");
}

/// More Options and the Global Edit Options close when the artwork is deselected or the Artboard tool is chosen, and stay
/// closed when their buttons show again. The Global Edit Options also close for artwork that has no Global Edit.
#[test]
fn a_selections_popovers_close_when_their_buttons_are_gone() {
    let mut app = new_app();
    let path = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
    let text = app.run("text.create", json!({"x": 50, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
    let open = |panel: &Panel| {
        let app = panel.app();
        (app.ui.properties_panel.more_options_open, app.ui.properties_panel.global_edit_open)
    };
    app.run("select.set", json!({"ids": [path]})).unwrap();
    let mut panel = Panel::new(app, show);
    let set_open = |panel: &mut Panel| {
        panel.app().ui.properties_panel.more_options_open = true;
        panel.app().ui.properties_panel.global_edit_open = true;
    };
    set_open(&mut panel);
    panel.app().run("select.none", json!({})).unwrap();
    panel.frame();
    assert_eq!(open(&panel), (false, false), "nothing is selected");
    panel.app().run("select.set", json!({"ids": [path]})).unwrap();
    set_open(&mut panel);
    panel.app().select_tool("artboard");
    panel.frame();
    assert_eq!(open(&panel), (false, false), "the Artboard tool shows the artboard's sections");
    panel.app().select_tool("selection");
    panel.app().run("select.set", json!({"ids": [text]})).unwrap();
    panel.app().ui.properties_panel.global_edit_open = true;
    panel.frame();
    assert!(!open(&panel).1, "type has no Global Edit");
}

/// The Quick Actions panel has a Global Edit Options popover of its own, which closes with that panel and not with
/// Properties; closing Quick Actions leaves the popover of Properties open.
#[test]
fn global_edit_options_close_with_the_panel_they_are_in() {
    let close = |app: &mut VectorcraftApp, panel: &str| {
        app.run("window.panel.close", json!({"panel": panel})).unwrap();
        close_hidden_popovers(app);
        let state = &app.ui.properties_panel;
        (state.global_edit_open, state.quick_actions_global_edit_open)
    };
    for (panel, left) in [("properties", (false, true)), (QUICK_ACTIONS_ID, (true, false))] {
        let mut app = new_app();
        app.run("window.panel", json!({"panel": QUICK_ACTIONS_ID})).unwrap();
        app.run("window.panel.float", json!({"panel": QUICK_ACTIONS_ID})).unwrap();
        app.run("window.panel.activate", json!({"panel": "properties"})).unwrap();
        app.ui.properties_panel.global_edit_open = true;
        app.ui.properties_panel.quick_actions_global_edit_open = true;
        close_hidden_popovers(&mut app);
        let state = &app.ui.properties_panel;
        assert!(state.global_edit_open && state.quick_actions_global_edit_open, "both panels show");
        assert_eq!(close(&mut app, panel), left, "{panel} closed");
    }
}

/// The Global Edit Options are two groups, Match and On Artboards, and the Results line: the On Artboards caption is a
/// stack gap below the Size option, and the Results line a stack gap below Include Objects On Canvas.
#[test]
fn global_edit_options_groups_are_a_stack_gap_apart() {
    use craft::ui::contract::Role;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let stack = std::rc::Rc::new(std::cell::Cell::new(0.0));
    let seen = std::rc::Rc::clone(&stack);
    craft::ui::testing::Fixture::new(move |ui| seen.set(craft::ui::runtime::env::Env::of(ui).tokens.space.gap.stack)).frame(vec![]);
    let stack = stack.get();
    assert!(stack > 0.0, "the interface resolved its stack gap");
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
    rect(&mut app, 200.0, 20.0, 40.0, 40.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, super::appearance_section::global_edit_row);
    panel.click("Global Edit Options");
    let results = global_edit_results(2);
    assert!(panel.shows(&results), "the options open");
    let size = panel.rect_role("Size", Role::CHECK_BOX);
    let caption = panel.rect_role("On Artboards", Role::LABEL);
    let canvas = panel.rect_role("Include Objects On Canvas", Role::CHECK_BOX);
    let line = panel.rect(&results);
    let (above, below) = (caption.top() - size.bottom(), line.top() - canvas.bottom());
    assert!(above >= stack - 0.5, "On Artboards is {above} below Size, under the stack gap {stack}");
    assert!(below >= stack - 0.5, "Results is {below} below the last option, under the stack gap {stack}");
}

/// All Artboards turns the Range field on and off in place: the field is always shown, and the options below it do not
/// move.
#[test]
fn all_artboards_leaves_the_options_below_it_in_place() {
    use craft::ui::contract::Role;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
    rect(&mut app, 200.0, 20.0, 40.0, 40.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, super::appearance_section::global_edit_row);
    panel.click("Global Edit Options");
    let canvas = |panel: &Panel| panel.rect_role("Include Objects On Canvas", Role::CHECK_BOX);
    let all = canvas(&panel);
    assert!(!panel.enabled_role("Range:", Role::TEXT_INPUT), "All Artboards leaves the Range field unavailable");
    panel.click_role("All Artboards", Role::CHECK_BOX);
    panel.frame();
    assert!(panel.app().session.global_edit_options.artboards.is_some(), "All Artboards is off");
    assert!(panel.enabled_role("Range:", Role::TEXT_INPUT), "the Range field takes a range");
    let range = canvas(&panel);
    assert!((range.min - all.min).length() < 0.5, "the option below Range moved: {all:?} -> {range:?}");
    panel.click_role("All Artboards", Role::CHECK_BOX);
    panel.frame();
    assert!(panel.app().session.global_edit_options.artboards.is_none(), "All Artboards is on again");
    assert!((canvas(&panel).min - all.min).length() < 0.5, "the option below Range moved back");
}

/// The options' Results count is found once per document revision, options and selected
/// object, not every frame; another selected object or other options find it again.
#[test]
fn the_global_edit_result_count_is_cached() {
    // PLAN: assumed `appearance_section::global_edit_count(&mut VectorcraftApp) -> usize` over `app.canvas.global_edit_count`.
    use super::appearance_section::global_edit_count;
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
    rect(&mut app, 200.0, 20.0, 80.0, 80.0);
    let e = app.run("shape.ellipse", json!({"x": 20, "y": 150, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(global_edit_count(&mut app), 2);
    // The next frame reads the cache: a count planted under the same key is what it shows.
    let (key, _) = app.canvas.global_edit_count.take().expect("the count is memoised");
    app.canvas.global_edit_count = Some((key, 7));
    assert_eq!(global_edit_count(&mut app), 7);
    app.run("select.set", json!({"ids": [e]})).unwrap();
    assert_eq!(global_edit_count(&mut app), 1, "another selected object");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(global_edit_count(&mut app), 2);
    app.run("select.globalEditOptions", json!({"size": true})).unwrap();
    assert_eq!(global_edit_count(&mut app), 1, "other options");
}

/// Both panels forward the Move Artwork toggle when their actual X field is edited.
#[test]
fn artboard_coordinate_fields_move_art_in_properties_and_transform() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), super::super::transform::show] {
        for move_art in [false, true] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
            app.select_tool("artboard");
            app.session.set_tool_option("moveArt", &json!(move_art));
            let mut panel = Panel::new(app, draw);
            panel.click("X position");
            panel.key(Key::ArrowUp, Modifiers::NONE);
            let app = panel.app();
            let d = &app.session.doc().unwrap().doc;
            assert_eq!(d.artboards[0].rect.x0, 1.0, "the focused X field steps its position");
            assert_eq!(d.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0, if move_art { 11.0 } else { 10.0 });
            drop(app);
            panel.app().run("edit.undo", json!({})).unwrap();
            let app = panel.app();
            let d = &app.session.doc().unwrap().doc;
            assert_eq!(d.artboards[0].rect.x0, 0.0);
            assert_eq!(d.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0, 10.0);
        }
    }
}

/// #2401: a percentage typed alone into W in Properties or the Transform panel is that share of the width shown, in a
/// unit other than the stored points too.
#[test]
fn a_lone_percentage_in_w_is_that_share_of_the_width() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), super::super::transform::show] {
        let mut app = new_app();
        app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
        let id = rect(&mut app, 10.0, 20.0, 30.0, 40.0);
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.type_into("Width", "50%");
        let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
        let width = panel.app().session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().width();
        assert!((width - 15.0).abs() < 1e-6, "the width is {width}");
    }
}

/// A fraction with a unit typed into W in Properties or the Transform panel is that part of the unit, whatever unit the
/// document is in.
#[test]
fn a_fraction_of_an_inch_in_w_is_half_an_inch() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), super::super::transform::show] {
        for units in ["Points", "Millimeters"] {
            let mut app = new_app();
            app.run("document.setUnits", json!({"units": units})).unwrap();
            let id = rect(&mut app, 10.0, 20.0, 100.0, 40.0);
            app.run("select.set", json!({"ids": [id]})).unwrap();
            let mut panel = Panel::new(app, draw);
            panel.type_into("Width", "1/2 in");
            let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
            let width = panel.app().session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().width();
            assert!((width - 36.0).abs() < 1e-6, "{units}: the width is {width}");
        }
    }
}

/// Three landscape artboards, with Artboards 1 and 3 selected with the Artboard tool (Artboard
/// 1 active): 200 × 100, 200 × 100 and 300 × 150.
fn two_selected_artboards() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    app.run("artboard.setProps", json!({"index": 2, "width": 300, "height": 150})).unwrap();
    app.select_tool("artboard");
    super::super::artboards::select(&mut app, 0);
    app.session.set_tool_option("selected", &json!([0, 2]));
    app
}

/// Each artboard's (x0, y0, width, height).
fn boards(app: &VectorcraftApp) -> Vec<(f64, f64, f64, f64)> {
    app.session.doc().unwrap().doc.artboards.iter().map(|a| (a.rect.x0, a.rect.y0, a.rect.width(), a.rect.height())).collect()
}

/// #1482: with Artboards 1 and 3 selected, a W typed into Properties or the Transform panel
/// resizes both in one undo step, and Artboard 2 keeps its size. Both resize each about its own
/// center, their shared default reference point (#5219).
#[test]
fn artboard_width_resizes_every_selected_artboard_in_properties_and_transform() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), super::super::transform::show] {
        let mut panel = Panel::new(two_selected_artboards(), draw);
        let before = boards(&panel.app());
        let undo = undo_depth(&panel.app());
        panel.type_into("Width", "250");
        let mut want = before.clone();
        for (i, shift) in [(0, 25.0), (2, -25.0)] {
            want[i].2 = 250.0;
            want[i].0 -= shift;
        }
        assert_eq!(boards(&panel.app()), want);
        assert_eq!(undo_depth(&panel.app()), undo + 1, "one undo step");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(boards(&panel.app()), before);
    }
}

/// Variable fonts get the same Variable Font button in Properties as in the Character panel.
#[test]
fn properties_variable_font_button_for_variable_type() {
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, two_axis_font};
    vectorcraft_text::FontDb::global().add_font(two_axis_font().unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let plain = app.run("text.create", json!({"x": 20, "y": 50, "text": "Static"})).unwrap()["id"].clone();
    let id = app.run("text.create", json!({"x": 20, "y": 120, "text": "lIn", "font": TWO_AXIS_FAMILY})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.shows("Variable Font"));
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    panel.frame();
    assert!(panel.shows("Variable Font"));
}

/// The Name field renames the active artboard on Enter or when the field is left, with the text
/// trimmed; an empty name changes nothing. One rename is one command and one undo step.
#[test]
fn edit_artboards_renames_the_active_artboard() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    app.select_tool("artboard");
    super::super::artboards::select(&mut app, 1);
    let mut panel = Panel::new(app, show);
    let before = panel.app().session.doc().unwrap().doc.artboards.clone();
    let undo = undo_depth(&panel.app());
    let commands = |panel: &Panel| panel.app().run_count;
    let c = commands(&panel);
    panel.click("Name");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.key(Key::Backspace, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(commands(&panel).wrapping_sub(c), 0, "an empty field");
    assert_eq!(panel.app().session.doc().unwrap().doc.artboards, before);
    let c = commands(&panel);
    panel.type_into("Name", " Cover ");
    assert_eq!(commands(&panel).wrapping_sub(c), 1);
    let mut renamed = before.clone();
    renamed[1].name = "Cover".into();
    assert_eq!(panel.app().session.doc().unwrap().doc.artboards, renamed, "Artboard 2 alone is renamed");
    assert_eq!(undo_depth(&panel.app()), undo + 1, "one undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    {
        let app = panel.app();
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.artboards, before);
        assert!(!st.is_dirty());
    }
    // The click elsewhere is a click on the panel's "Artboard" heading, outside the field.
    panel.frame();
    let c = commands(&panel);
    panel.click("Name");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("Back");
    panel.click("Artboard");
    assert_eq!(commands(&panel).wrapping_sub(c), 1, "a click elsewhere");
    renamed[1].name = "Back".into();
    assert_eq!(panel.app().session.doc().unwrap().doc.artboards, renamed);
}

/// #5698: with Artboards 1 and 3 selected, a Fill chosen in Edit Artboards goes to both, in one
/// command and one undo step; Artboard 2 keeps none.
#[test]
fn edit_artboards_fill_sets_every_selected_artboard() {
    let mut panel = Panel::new(two_selected_artboards(), show);
    let colors = |panel: &Panel| panel.app().session.doc().unwrap().doc.artboards.iter().map(|a| a.color).collect::<Vec<_>>();
    let undo = undo_depth(&panel.app());
    panel.click("Fill");
    let commands = panel.app().run_count;
    panel.click("Black");
    assert_eq!(panel.app().run_count.wrapping_sub(commands), 1, "one command");
    let black = vectorcraft_color::Color::BLACK;
    assert_eq!(colors(&panel), [Some(black), None, Some(black)]);
    assert_eq!(undo_depth(&panel.app()), undo + 1, "one undo step");
}

/// In a CMYK document the artboard's Fill chip draws an out-of-gamut background as its nearest CMYK
/// reproduction, and the artboard keeps its own color.
#[test]
fn a_cmyk_artboards_fill_chip_draws_as_it_prints() {
    use crate::tests::panel_harness::assert_shown_printable;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "color": "#0307fa"})).unwrap();
    app.select_tool("artboard");
    super::super::artboards::select(&mut app, 0);
    let mut panel = Panel::new(app, show);
    assert_shown_printable(&mut panel, vectorcraft_color::Color::rgb8(3, 7, 250), 1);
    let stored = panel.app().session.doc().unwrap().doc.artboards[0].color.map(|c| c.to_hex());
    assert_eq!(stored.as_deref(), Some("#0307fa"));
}

fn artboard_deletion_app(count: usize) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": count})).unwrap();
    for i in 0..count {
        app.run("shape.rectangle", json!({"x": i * 250 + 10, "y": 10, "width": 30, "height": 20})).unwrap();
    }
    app.select_tool("artboard");
    super::super::artboards::select(&mut app, 0);
    app
}

/// The Artboards panel over `app`.
fn artboards_panel(app: VectorcraftApp) -> Panel {
    Panel::new(app, super::super::artboards::show)
}

/// Clicks the Artboards row `name` with `mods` held.
fn artboard_deletion_click(panel: &mut Panel, name: &str, mods: Modifiers) {
    panel.click_with(name, mods);
}

fn select_artboard_rows(panel: &mut Panel, indices: &[usize]) {
    for (at, i) in indices.iter().enumerate() {
        artboard_deletion_click(panel, &format!("Artboard {}", i + 1), if at == 0 { Modifiers::NONE } else { Modifiers::COMMAND });
    }
    let count = panel.app().session.doc().unwrap().doc.artboards.len();
    assert_eq!(super::super::artboards::picked(&panel.app(), count), indices, "the rows are selected before deletion");
}

/// The footer's Delete Artboard button.
fn delete_by_footer(panel: &mut Panel) {
    panel.click("Delete Artboard");
}

/// The panel menu's Delete row. A refusal is read from the unchanged document by the callers.
fn delete_by_command(panel: &mut Panel) {
    // PLAN: assumed `artboards::run(app, id, &Value) -> Option<Result<Value, String>>` with the row id `ui.artboards.delete` (ty.A15, document-panels-w12).
    let _ = super::super::artboards::run(&mut panel.app(), "ui.artboards.delete", &json!({}));
    panel.frame();
}

fn assert_artboard_deletion(delete: fn(&mut Panel)) {
    for indices in [vec![0, 2], vec![2], vec![3], vec![2, 3], vec![0, 1, 2, 3]] {
        let mut panel = artboards_panel(artboard_deletion_app(4));
        select_artboard_rows(&mut panel, &indices);
        let all_selected = indices == [0, 1, 2, 3];
        let (before, undo, commands, expected, artwork) = {
            let mut app = panel.app();
            app.session.doc_mut().unwrap().mark_saved();
            let before = app.session.doc().unwrap().doc.clone();
            let undo = app.session.doc().unwrap().history.undo.len();
            let expected: Vec<_> = if all_selected {
                assert_eq!(app.view().unwrap().artboard, 3, "the active last board must not replace the first-board survivor oracle");
                vec![&before.artboards[0]]
            } else {
                before.artboards.iter().enumerate().filter(|(i, _)| !indices.contains(i)).map(|(_, a)| a).collect()
            };
            let expected = serde_json::to_value(expected).unwrap();
            let artwork = serde_json::to_value(&before.layers).unwrap();
            (before, undo, app.run_count, expected, artwork)
        };

        delete(&mut panel);
        let mut app = panel.app();
        let st = app.session.doc().unwrap();
        assert_eq!(
            serde_json::to_value(&st.doc.artboards).unwrap(),
            expected,
            "selected deletion keeps the expected IDs; all-selected keeps original board 1"
        );
        assert_eq!(app.run_count, commands.wrapping_add(1), "one command from the actual deletion control");
        assert_eq!(serde_json::to_value(&st.doc.layers).unwrap(), artwork, "artwork IDs, geometry and appearance stay intact");
        assert_eq!(st.history.undo.len(), undo + 1, "one deletion is one undo step");
        assert!(st.is_dirty());
        let active = app.view().unwrap().artboard;
        if all_selected {
            assert_eq!(active, 0);
        }
        assert!(active < st.doc.artboards.len(), "the active artboard remains in range");
        assert_eq!(app.session.tool_options()["active"], json!(active));
        assert_eq!(super::super::artboards::picked(&app, st.doc.artboards.len()), [active]);
        assert_eq!(app.session.tool_options()["selected"], json!([active]), "raw tool selection contains only the remaining active board");

        app.run("edit.undo", json!({})).unwrap();
        let st = app.session.doc().unwrap();
        assert_eq!(serde_json::to_value(&st.doc.artboards).unwrap(), serde_json::to_value(&before.artboards).unwrap());
        assert_eq!(serde_json::to_value(&st.doc.layers).unwrap(), artwork);
        assert_eq!(st.history.undo.len(), undo);
        assert!(!st.is_dirty(), "one undo returns to the saved document");
        app.run("edit.redo", json!({})).unwrap();
        let st = app.session.doc().unwrap();
        assert_eq!(serde_json::to_value(&st.doc.artboards).unwrap(), expected, "redo removes the same artboard IDs");
        assert_eq!(serde_json::to_value(&st.doc.layers).unwrap(), artwork);
        assert_eq!(st.history.undo.len(), undo + 1);
        assert!(st.is_dirty());
    }
}

fn assert_artboard_deletion_guard(delete: fn(&mut Panel)) {
    let mut app = artboard_deletion_app(1);
    // Leave a redo entry to ensure a disabled action preserves both history branches.
    app.run("artboard.setProps", json!({"index": 0, "name": "Temporary"})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    let mut panel = artboards_panel(app);
    select_artboard_rows(&mut panel, &[0]);
    let (before, history, active, options, commands) = {
        let mut app = panel.app();
        app.session.doc_mut().unwrap().mark_saved();
        let before = app.session.doc().unwrap().doc.clone();
        let st = app.session.doc().unwrap();
        let history = (st.history.undo.len(), st.history.redo.len());
        assert!(history.1 > 0);
        (before, history, app.view().unwrap().artboard, app.session.tool_options(), app.run_count)
    };

    delete(&mut panel);
    let app = panel.app();
    assert_eq!(app.run_count, commands, "the disabled last-board control dispatches no command");
    let st = app.session.doc().unwrap();
    assert_eq!(serde_json::to_value(&st.doc.artboards).unwrap(), serde_json::to_value(&before.artboards).unwrap());
    assert_eq!(serde_json::to_value(&st.doc.layers).unwrap(), serde_json::to_value(&before.layers).unwrap());
    assert_eq!((st.history.undo.len(), st.history.redo.len()), history);
    assert!(!st.is_dirty(), "deleting the last artboard is a no-op");
    assert_eq!(app.view().unwrap().artboard, active);
    assert_eq!(app.session.tool_options(), options);
}

#[test]
fn artboard_menu_deletes_selected_artboards_in_one_undo_step() {
    assert_artboard_deletion(delete_by_command);
}

#[test]
fn artboard_menu_preserves_last_artboard() {
    assert_artboard_deletion_guard(delete_by_command);
}

#[test]
fn artboard_trash_deletes_selected_artboards_in_one_undo_step() {
    assert_artboard_deletion(delete_by_footer);
}

#[test]
fn artboard_trash_preserves_last_artboard() {
    assert_artboard_deletion_guard(delete_by_footer);
}

/// Click the actual panel footer's New Artboard button.
fn artboard_history_new(panel: &mut Panel) {
    let (count, commands) = {
        let app = panel.app();
        (app.session.doc().unwrap().doc.artboards.len(), app.run_count)
    };
    panel.click("New Artboard");
    let app = panel.app();
    assert_eq!(app.run_count, commands.wrapping_add(1), "the actual New button dispatches once");
    assert_eq!(app.session.doc().unwrap().doc.artboards.len(), count + 1);
    assert_eq!(app.session.tool_options()["active"], json!(count));
    assert_eq!(app.view().unwrap().artboard, count);
}

/// A key through the app's whole frame, as the window delivers it, so Undo and deletion take the
/// route they take in production. A whole frame comes first: the key goes where the window's frame
/// before it showed the canvas, not the panel's.
fn artboard_history_key(panel: &mut Panel, ctx: &egui::Context, key: Key, modifiers: Modifiers) {
    key_frame(&mut panel.app(), ctx, vec![]);
    for pressed in [true, false] {
        let events = vec![Event::ModifiersChanged(modifiers), Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }];
        key_frame(&mut panel.app(), ctx, events);
    }
    panel.frame();
}

/// Duplicate the artboards, or add a new one, the way the test's history step needs.
fn add_board(panel: &mut Panel, duplicate: bool) {
    if duplicate {
        let commands = panel.app().run_count;
        // PLAN: assumed row id `ui.artboards.duplicate` (document-panels-w12).
        super::super::artboards::run(&mut panel.app(), "ui.artboards.duplicate", &json!({})).unwrap().unwrap();
        panel.frame();
        let app = panel.app();
        assert_eq!(app.run_count, commands.wrapping_add(1));
        assert_eq!(app.session.doc().unwrap().doc.artboards.len(), 3);
        assert_eq!(app.session.tool_options()["active"], json!(2));
        assert_eq!(app.view().unwrap().artboard, 2);
    } else {
        artboard_history_new(panel);
    }
}

fn artboard_history_delete_after_undo(key: Key, duplicate: bool) {
    let mut app = artboard_deletion_app(2);
    app.session.set_tool_option("moveArt", &json!(false));
    app.session.set_tool_option("scaleArt", &json!(true));
    app.session.doc_mut().unwrap().mark_saved();
    let (before, selection, undo) = {
        let st = app.session.doc().unwrap();
        assert!(!st.selection.is_empty(), "selected artwork catches a Clear fallthrough");
        (st.doc.clone(), st.selection.clone(), st.history.undo.len())
    };
    let mut panel = artboards_panel(app);
    let ctx = panel.ctx().clone();
    add_board(&mut panel, duplicate);
    assert_eq!(undo_depth(&panel.app()), undo + 1);
    artboard_history_key(&mut panel, &ctx, Key::Z, Modifiers::COMMAND);
    {
        let app = panel.app();
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc, before, "the real Undo shortcut restores the original document");
        assert_eq!(st.selection, selection);
        assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, 1));
        assert!(!st.is_dirty());
    }
    delete_again_after_undo(&mut panel, &ctx, key, &before, &selection, undo);
}

/// Delete the normalized shown board after Undo, then verify its own Undo and Redo.
fn delete_again_after_undo(
    panel: &mut Panel,
    ctx: &egui::Context,
    key: Key,
    before: &std::sync::Arc<vectorcraft_doc::Document>,
    selection: &vectorcraft_doc::Selection,
    undo: usize,
) {
    // Capture the state before another panel or pointer can repair it: keyboard deletion used to do nothing.
    let after_undo = {
        let app = panel.app();
        (app.view().unwrap().artboard, app.session.tool_options())
    };
    artboard_history_key(panel, ctx, key, Modifiers::NONE);
    let deleted = {
        let app = panel.app();
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.artboards, vec![before.artboards[0].clone()], "deletion after Undo removes the shown second board");
        assert_eq!(st.doc.layers, before.layers, "ordinary artwork survives without geometry or style changes");
        assert_eq!(&st.selection, selection, "deletion never falls through to Clear");
        assert_eq!(after_undo.0, 1, "Undo normalizes the navigator before another gesture");
        assert_eq!(after_undo.1, json!({"active": 1, "selected": [1], "moveArt": false, "scaleArt": true}));
        assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo + 1, 0));
        assert_eq!(st.history.undo.last().unwrap().label, "Delete Artboard");
        assert!(st.is_dirty());
        assert_eq!(app.view().unwrap().artboard, 0);
        assert_eq!(app.session.tool_options(), json!({"active": 0, "selected": [0], "moveArt": false, "scaleArt": true}));
        st.doc.clone()
    };

    artboard_history_key(panel, ctx, Key::Z, Modifiers::COMMAND);
    {
        let app = panel.app();
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.as_ref(), before.as_ref());
        assert_eq!(&st.selection, selection);
        assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, 1));
        assert!(!st.is_dirty());
        // Valid current selection stays put; history does not restore an earlier artboard selection.
        assert_eq!(app.session.tool_options()["selected"], json!([0]));
    }
    artboard_history_key(panel, ctx, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    let app = panel.app();
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.as_ref(), deleted.as_ref());
    assert_eq!(&st.selection, selection);
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo + 1, 0));
    assert!(st.is_dirty());
}

#[test]
fn artboard_history_new_undo_delete_uses_remaining_board() {
    artboard_history_delete_after_undo(Key::Delete, false);
}

#[test]
fn artboard_history_new_undo_backspace_uses_remaining_board() {
    artboard_history_delete_after_undo(Key::Backspace, false);
}

#[test]
fn artboard_history_duplicate_undo_delete_uses_remaining_board() {
    artboard_history_delete_after_undo(Key::Delete, true);
}

#[test]
fn artboard_history_undo_prunes_only_removed_indices() {
    for order in [[0, 1, 2], [0, 2, 1]] {
        let mut app = artboard_deletion_app(2);
        app.session.set_tool_option("moveArt", &json!(false));
        app.session.set_tool_option("scaleArt", &json!(true));
        app.session.doc_mut().unwrap().mark_saved();
        let (before, selection, undo) = {
            let st = app.session.doc().unwrap();
            (st.doc.clone(), st.selection.clone(), st.history.undo.len())
        };
        let mut panel = artboards_panel(app);
        let ctx = panel.ctx().clone();
        artboard_history_new(&mut panel);
        let created = panel.app().session.doc().unwrap().doc.clone();
        for (at, i) in order.into_iter().enumerate() {
            artboard_deletion_click(&mut panel, &format!("Artboard {}", i + 1), if at == 0 { Modifiers::NONE } else { Modifiers::COMMAND });
        }
        let options = panel.app().session.tool_options();
        let expected = if order[2] == 2 { json!([0, 1]) } else { json!([1, 0]) };
        assert_eq!(options["selected"], if order[2] == 2 { json!([2, 0, 1]) } else { json!([1, 0, 2]) });
        artboard_history_key(&mut panel, &ctx, Key::Z, Modifiers::COMMAND);
        let mut normalized = options;
        normalized["active"] = expected[0].clone();
        normalized["selected"] = expected;
        {
            let app = panel.app();
            assert_eq!(app.session.tool_options(), normalized, "only the removed index is pruned, preserving surviving order and options");
            assert_eq!(json!(app.view().unwrap().artboard), normalized["active"]);
            let st = app.session.doc().unwrap();
            assert_eq!(st.doc, before);
            assert_eq!(st.selection, selection);
            assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, 1));
            assert!(!st.is_dirty());
        }
        artboard_history_key(&mut panel, &ctx, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
        let app = panel.app();
        assert_eq!(app.session.doc().unwrap().doc, created);
        assert_eq!(app.session.doc().unwrap().selection, selection);
        assert_eq!(app.session.tool_options(), normalized, "Redo does not replace an already valid multiselection");
    }
}

#[test]
fn artboard_history_valid_multiselection_survives_undo_redo() {
    let mut app = artboard_deletion_app(3);
    app.session.set_tool_option("moveArt", &json!(false));
    app.session.set_tool_option("scaleArt", &json!(true));
    let mut panel = artboards_panel(app);
    let ctx = panel.ctx().clone();
    select_artboard_rows(&mut panel, &[0, 1]);
    let (options, view, before, selection, undo) = {
        let mut app = panel.app();
        let options = app.session.tool_options();
        assert_eq!(options["selected"], json!([1, 0]));
        let view = app.view().unwrap().artboard;
        app.session.doc_mut().unwrap().mark_saved();
        let st = app.session.doc().unwrap();
        (options, view, st.doc.clone(), st.selection.clone(), st.history.undo.len())
    };
    panel.app().run("object.move", json!({"dx": 7, "dy": 9})).unwrap();
    let moved = panel.app().session.doc().unwrap().doc.clone();
    assert_ne!(moved, before);
    artboard_history_key(&mut panel, &ctx, Key::Z, Modifiers::COMMAND);
    {
        let mut app = panel.app();
        app.sync_views();
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc, before);
        assert_eq!(st.selection, selection);
        assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo, 1));
        assert!(!st.is_dirty());
        assert_eq!(app.session.tool_options(), options);
        assert_eq!(app.view().unwrap().artboard, view);
    }
    artboard_history_key(&mut panel, &ctx, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    let mut app = panel.app();
    app.sync_views();
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc, moved);
    assert_eq!(st.selection, selection);
    assert_eq!((st.history.undo.len(), st.history.redo.len()), (undo + 1, 0));
    assert!(st.is_dirty());
    assert_eq!(app.session.tool_options(), options);
    assert_eq!(app.view().unwrap().artboard, view);
}

/// #671: Edit Artboards shows the artboard's preset (Custom when it matches none) and its
/// orientation; the other orientation swaps its width and height, its corner staying put.
#[test]
fn edit_artboards_shows_the_preset_and_flips_the_orientation() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"preset": "Letter"})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "x": 10, "y": 20})).unwrap();
    app.select_tool("artboard");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Letter") && panel.shows("Portrait") && panel.shows("Landscape"));
    panel.click("Landscape");
    {
        let app = panel.app();
        let rect = app.session.active().unwrap().doc.artboards[0].rect;
        assert_eq!((rect.x0, rect.y0, rect.width(), rect.height()), (10.0, 20.0, 792.0, 612.0), "landscape, same corner");
    }
    assert!(panel.shows("Letter"), "still Letter, turned");
    panel.app().run("artboard.setProps", json!({"index": 0, "width": 333})).unwrap();
    panel.frame();
    assert!(panel.shows("Custom"));
}

/// #1482: with Artboards 1 and 3 selected, Portrait swaps the width and height of both in one
/// undo step, each keeping its top-left corner; Artboard 2 stays landscape. An artboard already
/// in that orientation keeps its size.
#[test]
fn edit_artboards_orientation_turns_every_selected_artboard() {
    let mut panel = Panel::new(two_selected_artboards(), show);
    let before = boards(&panel.app());
    let undo = undo_depth(&panel.app());
    panel.click("Portrait");
    let mut want = before.clone();
    for i in [0, 2] {
        (want[i].2, want[i].3) = (before[i].3, before[i].2);
    }
    assert_eq!(boards(&panel.app()), want);
    assert_eq!(undo_depth(&panel.app()), undo + 1, "one undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(boards(&panel.app()), before);
    // Artboard 3 portrait already: Portrait turns Artboard 1 alone.
    panel.app().run("artboard.setProps", json!({"index": 2, "width": 150, "height": 300})).unwrap();
    let before = boards(&panel.app());
    panel.click("Portrait");
    let mut want = before.clone();
    (want[0].2, want[0].3) = (100.0, 200.0);
    assert_eq!(boards(&panel.app()), want);
}

/// #1482: with Artboards 1 and 3 selected, a preset chosen in Edit Artboards sizes both in one
/// undo step, each in its own orientation and keeping its top-left corner: Letter (612 × 792 pt)
/// stays portrait for Artboard 1 and turns landscape for Artboard 3. Artboard 2 keeps its size.
#[test]
fn edit_artboards_preset_sizes_every_selected_artboard() {
    let mut app = two_selected_artboards();
    app.run("artboard.setProps", json!({"index": 0, "width": 100, "height": 200})).unwrap();
    let before = boards(&app);
    let undo = undo_depth(&app);
    let mut panel = Panel::new(app, show);
    panel.click("Custom");
    panel.click("Print");
    panel.click("Letter");
    let mut want = before.clone();
    (want[0].2, want[0].3) = (612.0, 792.0);
    (want[2].2, want[2].3) = (792.0, 612.0);
    assert_eq!(boards(&panel.app()), want);
    assert_eq!(undo_depth(&panel.app()), undo + 1, "one undo step");
}

/// #602: Edit Artboards shows Move and Scale Artwork with Artboard; with Scale on, a new size
/// (here the other orientation) takes the art on the artboard along.
#[test]
fn edit_artboards_scales_the_art_with_scale_artwork_with_artboard() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let r = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("artboard");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Move Artwork with Artboard"));
    assert_eq!(panel.app().session.tool_options()["scaleArt"], false);
    panel.click("Scale Artwork with Artboard");
    assert_eq!(panel.app().session.tool_options()["scaleArt"], true);
    // Portrait: 100 × 200, the art scaled by ½ across and 2 down.
    panel.click("Portrait");
    let app = panel.app();
    let d = &app.session.active().unwrap().doc;
    let ab = d.artboards[0].rect;
    assert_eq!((ab.width(), ab.height()), (100.0, 200.0));
    let b = d.node(vectorcraft_doc::NodeId(r)).unwrap().geometric_bounds().unwrap();
    assert_eq!((b.x0, b.y0, b.width(), b.height()), (10.0, 40.0, 20.0, 80.0));
}

/// An unfinished Opacity expression belongs to the object it was typed for: after another object with the same
/// opacity is selected, the field shows that object's value, and further typing starts a new value instead of
/// finishing the old expression.
#[test]
fn unfinished_opacity_does_not_reach_the_next_selected_object() {
    use craft::ui::contract::Role;
    let mut app = new_app();
    let (a, b) = (rect(&mut app, 20.0, 20.0, 40.0, 40.0), rect(&mut app, 200.0, 20.0, 40.0, 40.0));
    app.run("transparency.set", json!({"ids": [a, b], "opacity": 50})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let opacity =
        |panel: &Panel, id: &Value| panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().opacity;
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0)).frame();
    panel.click_role("Opacity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("20+");
    panel.app().run("select.set", json!({"ids": [b]})).unwrap();
    panel.frame();
    assert_eq!(panel.value_role("Opacity", Role::SPIN_BUTTON).as_deref(), Some("50%"), "the field shows the new object's value");
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!((opacity(&panel, &a), opacity(&panel, &b)), (0.5, 0.01), "the typing gives the new object 1%, not 20+1");
}

/// File › Revert drops an unfinished Opacity expression, though the reverted document has the same object, with the
/// same opacity, selected again before the next frame.
#[test]
fn unfinished_opacity_is_dropped_by_file_revert() {
    use craft::ui::contract::Role;
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
    app.run("transparency.set", json!({"ids": [a], "opacity": 50})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("properties-opacity-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Opacity.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the rectangle as saved.
    rect(&mut app, 200.0, 20.0, 40.0, 40.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0)).frame();
    panel.click_role("Opacity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("20+");
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    let opacity = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a.as_u64().unwrap())).unwrap().opacity;
    assert_eq!(opacity, 0.01, "Revert drops the unfinished value: 1%, not 20+1");
}

/// In German at a docked panel's width, the Quick Actions of a rectangle and of type show their whole labels inside the
/// panel: the buttons continue on a new line instead of being cut. It runs in a process of its own
/// ([`crate::testing::in_own_process`]): the interface language is the whole process's.
#[test]
fn quick_actions_show_their_whole_german_labels() {
    if !crate::testing::in_own_process("panels::properties::tests::quick_actions_show_their_whole_german_labels") {
        return;
    }
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").expect("de registered"));
    for kind in ["rectangle", "type"] {
        let mut app = new_app();
        if kind == "rectangle" {
            rect(&mut app, 20.0, 20.0, 40.0, 40.0);
        } else {
            app.run("text.create", json!({"x": 50, "y": 200, "text": "Hello"})).unwrap();
        }
        let panel = Panel::new(app, quick_action_buttons);
        let texts = panel.texts();
        assert!(texts.len() > 1, "{kind}: Quick Actions are shown: {texts:?}");
        assert_eq!(panel.elided_texts(), Vec::<String>::new(), "{kind}: no label is cut to an ellipsis");
        let room = crate::tests::panel_harness::ROOM.x;
        let outside: Vec<_> = texts.iter().filter(|(_, r)| r.right() > room + 0.5).collect();
        assert!(outside.is_empty(), "{kind}: every label is inside the panel: {outside:?}");
    }
}

#[test]
fn quick_actions_prioritize_selection_specific_commands_before_generic_ones() {
    let mut app = new_app();
    let group = group_at(&mut app, 20.0);
    app.run("select.set", json!({"ids": [group]})).unwrap();
    let actions = quick_actions::shown(&mut app);
    assert_eq!(actions.first().map(|action| action.id.as_str()), Some("object.isolate"));

    app.run("text.create", json!({"x": 50, "y": 200, "text": "Hello"})).unwrap();
    let actions = quick_actions::shown(&mut app);
    assert_eq!(actions.first().map(|action| action.id.as_str()), Some("ui.findAndReplace"));
}

fn undo_depth(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

fn rect(app: &mut VectorcraftApp, x: f64, y: f64, w: f64, h: f64) -> serde_json::Value {
    app.run("shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})).unwrap()["id"].clone()
}

/// One selected blend of two rectangles → the blend.
fn blend(app: &mut VectorcraftApp) -> Value {
    let (a, b) = (rect(app, 20.0, 20.0, 40.0, 40.0), rect(app, 200.0, 20.0, 40.0, 40.0));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let blend = app.run("object.blend.make", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [blend]})).unwrap();
    blend
}

/// One selected repeat made by `command` from a rectangle → the repeat.
fn repeat(app: &mut VectorcraftApp, command: &str) -> Value {
    let a = rect(app, 20.0, 20.0, 40.0, 40.0);
    let repeat = app.run(command, json!({"ids": [a]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [repeat]})).unwrap();
    repeat
}

/// A Live Paint group of two overlapping rectangles, a separate path and a text → (group, path, text).
fn live_paint(app: &mut VectorcraftApp) -> (Value, Value, Value) {
    let (a, b) = (rect(app, 20.0, 20.0, 100.0, 60.0), rect(app, 60.0, 40.0, 100.0, 60.0));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let group = app.run("livePaint.make", json!({})).unwrap()["id"].clone();
    let path = rect(app, 140.0, 30.0, 60.0, 60.0);
    let text = app.run("text.create", json!({"x": 50, "y": 250, "text": "Hi"})).unwrap()["id"].clone();
    (group, path, text)
}

/// A group of two rectangles at `x`, selected.
fn group_at(app: &mut VectorcraftApp, x: f64) -> Value {
    let (a, b) = (rect(app, x, 20.0, 40.0, 40.0), rect(app, x + 50.0, 20.0, 40.0, 40.0));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("object.group", json!({})).unwrap()["id"].clone()
}

/// A dynamic symbol instance, selected → the instance.
fn dynamic_instance(app: &mut VectorcraftApp) -> Value {
    let (a, b) = (rect(app, 20.0, 20.0, 40.0, 40.0), rect(app, 80.0, 20.0, 40.0, 40.0));
    let inst = app.run("symbol.new", json!({"ids": [a, b], "type": "dynamic"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [inst]})).unwrap();
    inst
}

/// A case of the Quick Actions table: the selection's setup, the commands it offers and the ones it does not.
type QuickCase = (&'static str, fn(&mut VectorcraftApp), &'static [&'static str], &'static [&'static str]);

/// Quick Actions offer each command only where it can run. A condition dropped from the rules
/// shows a command that fails or does nothing.
#[test]
fn quick_actions_follow_the_selection() {
    let cases: &[QuickCase] = &[
        ("one blend, as with the Selection tool (#4817)", |app| drop(blend(app)), &["ui.blendOptions"], &[]),
        (
            "a blend and another object",
            |app| {
                let blend = blend(app);
                let c = rect(app, 20.0, 200.0, 40.0, 40.0);
                app.run("select.set", json!({"ids": [blend, c]})).unwrap();
            },
            &[],
            &["ui.blendOptions"],
        ),
        (
            "a rectangle",
            |app| {
                let a = rect(app, 20.0, 20.0, 40.0, 40.0);
                app.run("select.set", json!({"ids": [a]})).unwrap();
            },
            &[],
            &["ui.blendOptions", "object.repeat.options", "livePaint.merge", "object.isolate", "symbol.instance.reset"],
        ),
        ("one radial repeat (#5181)", |app| drop(repeat(app, "object.repeat.radial")), &["object.repeat.options"], &[]),
        ("one grid repeat", |app| drop(repeat(app, "object.repeat.grid")), &["object.repeat.options"], &[]),
        ("one mirror repeat", |app| drop(repeat(app, "object.repeat.mirror")), &["object.repeat.options"], &[]),
        (
            "a repeat and another object",
            |app| {
                let repeat = repeat(app, "object.repeat.radial");
                let c = rect(app, 20.0, 200.0, 40.0, 40.0);
                app.run("select.set", json!({"ids": [repeat, c]})).unwrap();
            },
            &[],
            &["object.repeat.options"],
        ),
        (
            "a member in isolation mode",
            |app| {
                let g = group_at(app, 20.0);
                app.run("object.isolate", json!({"id": g})).unwrap();
                let member =
                    app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(g.as_u64().unwrap())).unwrap().children().unwrap()[0].id.0;
                app.run("select.set", json!({"ids": [member]})).unwrap();
            },
            &["object.lock", "object.path.offsetPath"],
            &[],
        ),
        ("a group outside isolation mode", |app| drop(group_at(app, 20.0)), &["object.lock", "object.ungroup", "object.isolate"], &[]),
        (
            "a Live Paint group with a path",
            |app| {
                let (group, path, _) = live_paint(app);
                app.run("select.set", json!({"ids": [group, path]})).unwrap();
            },
            &["livePaint.merge"],
            &[],
        ),
        (
            "a Live Paint group alone",
            |app| {
                let (group, ..) = live_paint(app);
                app.run("select.set", json!({"ids": [group]})).unwrap();
            },
            &[],
            &["livePaint.merge"],
        ),
        (
            "two plain paths",
            |app| {
                let (_, path, _) = live_paint(app);
                let other = rect(app, 300.0, 200.0, 40.0, 40.0);
                app.run("select.set", json!({"ids": [path, other]})).unwrap();
            },
            &[],
            &["livePaint.merge"],
        ),
        (
            "a Live Paint group and type",
            |app| {
                let (group, _, text) = live_paint(app);
                app.run("select.set", json!({"ids": [group, text]})).unwrap();
            },
            &[],
            &["livePaint.merge"],
        ),
        (
            "a Live Paint group, a path and type",
            |app| {
                let (group, path, text) = live_paint(app);
                app.run("select.set", json!({"ids": [group, path, text]})).unwrap();
            },
            &[],
            &["livePaint.merge"],
        ),
        (
            "a group in the art of an opacity mask being edited",
            |app| {
                let (obj, m) = (rect(app, 200.0, 100.0, 80.0, 80.0), rect(app, 200.0, 100.0, 40.0, 80.0));
                app.run("transparency.makeOpacityMask", json!({"ids": [obj, m]})).unwrap();
                app.run("transparency.editOpacityMask", json!({"id": obj})).unwrap();
                group_at(app, 200.0);
            },
            &["object.ungroup"],
            &["object.isolate"],
        ),
        (
            "type alone (#2238)",
            |app| {
                let t = app.run("text.create", json!({"x": 50, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
                app.run("select.set", json!({"ids": [t]})).unwrap();
            },
            &["object.lock"],
            &["object.path.offsetPath", "object.path.simplify"],
        ),
        (
            "type and a path",
            |app| {
                let t = app.run("text.create", json!({"x": 50, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
                let r = rect(app, 20.0, 20.0, 40.0, 40.0);
                app.run("select.set", json!({"ids": [t, r]})).unwrap();
            },
            &["object.path.offsetPath", "object.path.simplify"],
            &[],
        ),
        (
            "a dynamic instance with changes of its own (#4938)",
            |app| {
                dynamic_instance(app);
                app.run("symbol.instance.setAppearance", json!({"path": [0], "fill": "#ff0000"})).unwrap();
            },
            &["symbol.instance.reset"],
            &[],
        ),
        ("a dynamic instance without changes", |app| drop(dynamic_instance(app)), &[], &["symbol.instance.reset"]),
        (
            "one colour",
            |app| {
                rect(app, 10.0, 10.0, 50.0, 50.0);
                app.run("paint.setStroke", json!({"none": true})).unwrap();
            },
            &[],
            &["ui.recolorDialog"],
        ),
        (
            "white and red",
            |app| {
                rect(app, 10.0, 10.0, 50.0, 50.0);
                app.run("paint.setStroke", json!({"none": true})).unwrap();
                app.run("paint.setStroke", json!({"color": "#ff0000"})).unwrap();
            },
            &["ui.recolorDialog"],
            &[],
        ),
    ];
    for (case, setup, present, absent) in cases {
        let mut app = new_app();
        setup(&mut app);
        // PLAN: assumed `quick_actions` is reachable from `properties` (op.A10).
        let offered: Vec<&str> = quick_actions(&mut app).iter().map(|a| a.command).collect();
        for command in *present {
            assert!(offered.contains(command), "{case}: {command} in {offered:?}");
        }
        for command in *absent {
            assert!(!offered.contains(command), "{case}: no {command} in {offered:?}");
        }
    }
}

/// The panel lists the Quick Actions once per change of what they depend on, not in every frame. It runs in a process
/// of its own ([`crate::testing::in_own_process`]): its frames also show the menus and the other panels, which follow
/// the installed plug-ins' revision and the fonts' generation, and those are the whole process's.
#[test]
fn quick_actions_are_listed_again_only_after_a_change() {
    if !crate::testing::in_own_process("panels::properties::tests::quick_actions_are_listed_again_only_after_a_change") {
        return;
    }
    let mut app = new_app();
    // The scan of the installed fonts, which the app starts, changes the fonts' generation when it ends: wait for it.
    vectorcraft_text::FontDb::global().family_list();
    rect(&mut app, 10.0, 10.0, 40.0, 40.0);
    rect(&mut app, 80.0, 10.0, 40.0, 40.0);
    let ctx = crate::testing::ui_context();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0)));
    let mut time = 0.0;
    let mut frame = |app: &mut VectorcraftApp| {
        time += 0.05;
        crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), screen_rect, ..Default::default() });
    };
    for _ in 0..3 {
        frame(&mut app);
    }
    let lists = || QUICK_ACTION_LISTS.with(|n| n.get());
    let shown = |app: &VectorcraftApp| app.ui.properties_panel.quick_actions.as_ref().map(|(_, a)| a.iter().any(|a| a.id == "object.group"));
    assert_eq!(shown(&app), Some(false), "one object selected: no Group");
    let before = lists();
    frame(&mut app);
    frame(&mut app);
    assert_eq!(lists() - before, 0, "frames with nothing changed list no Quick Actions");
    app.run("select.all", json!({})).unwrap();
    let before = lists();
    frame(&mut app);
    frame(&mut app);
    assert_eq!(lists() - before, 1, "a new selection lists them once");
    assert_eq!(shown(&app), Some(true), "two objects selected: Group");
}

/// A variable-width stroke with a brush that takes no profile: the Width Profile list lists only
/// Uniform, which removes the profile.
#[test]
fn the_width_profile_of_a_brushed_stroke_offers_only_uniform() {
    let mut app = new_app();
    let line = app.run("shape.line", json!({"x1": 20, "y1": 100, "x2": 300, "y2": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [line]})).unwrap();
    app.run("stroke.set", json!({"profile": "lens"})).unwrap();
    app.run("brush.apply", json!({"ids": [line], "name": "Bristle Round"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click("Profile");
    assert!(!panel.shows("Taper Start"));
    panel.click("Uniform");
    let app = panel.app();
    let profile =
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(line.as_u64().unwrap())).unwrap().appearance.stroke().unwrap().profile.clone();
    assert_eq!(profile, None);
}

/// Two selected strokes, the shown one uniform and the other with a variable width: the Width
/// Profile row still shows, and its Uniform removes the other stroke's profile. With brushes on both
/// strokes the list holds only Uniform. Once both are uniform the row is hidden again.
#[test]
fn the_width_profile_shows_while_another_selected_stroke_has_a_variable_width() {
    for brushed in [false, true] {
        let mut app = new_app();
        let a = app.run("shape.line", json!({"x1": 20, "y1": 100, "x2": 300, "y2": 100})).unwrap()["id"].clone();
        let b = app.run("shape.line", json!({"x1": 20, "y1": 160, "x2": 300, "y2": 160})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [b]})).unwrap();
        app.run("stroke.set", json!({"profile": "lens"})).unwrap();
        if brushed {
            app.run("brush.apply", json!({"ids": [a, b], "name": "Bristle Round"})).unwrap();
        }
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        assert_eq!(super::super::current_stroke(&app).and_then(|s| s.profile), None, "the shown stroke is uniform");
        let mut panel = Panel::new(app, show);
        assert!(panel.shows("Profile"), "brushed {brushed}");
        panel.click("Profile");
        assert_eq!(panel.shows("Taper Start"), !brushed, "brushed {brushed}");
        panel.click("Uniform");
        let profile = panel
            .app()
            .session
            .active()
            .unwrap()
            .doc
            .node(vectorcraft_doc::NodeId(b.as_u64().unwrap()))
            .unwrap()
            .appearance
            .stroke()
            .unwrap()
            .profile
            .clone();
        assert_eq!(profile, None, "brushed {brushed}");
        assert!(!panel.shows("Profile"), "brushed {brushed}: every stroke is uniform");
    }
}

/// The Width Profile row follows a change of selection that leaves the document as it was: it
/// hides when the stroke with a variable width leaves the selection and shows again when it comes
/// back.
#[test]
fn the_width_profile_row_follows_a_selection_change() {
    let mut app = new_app();
    let a = app.run("shape.line", json!({"x1": 20, "y1": 100, "x2": 300, "y2": 100})).unwrap()["id"].clone();
    let b = app.run("shape.line", json!({"x1": 20, "y1": 160, "x2": 300, "y2": 160})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("stroke.set", json!({"profile": "lens"})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Profile"), "the other stroke has a variable width");
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Profile"), "the uniform stroke alone");
    panel.app().run("select.set", json!({"ids": [a, b]})).unwrap();
    panel.frame();
    assert!(panel.shows("Profile"), "both strokes again");
}

/// With Direct Selection, a path whose corner is selected shows that corner's kind and radius;
/// each edit sets that corner alone in one undo step. Not with the Selection tool, nor with the
/// whole path selected; a live rectangle keeps its own Corner Radius row instead.
#[test]
fn direct_selected_corners_show_their_kind_and_radius() {
    let mut app = new_app();
    let star = app.run("shape.star", json!({"cx": 200, "cy": 150, "radius1": 80, "radius2": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("select.anchors", json!({"id": star, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.shows("Corner"), "not with the Selection tool");
    panel.app().select_tool("directSelection");
    panel.app().run("select.anchors", json!({"id": star, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    panel.frame();
    assert!(panel.shows("Corner") && panel.shows("Corner Radius") && panel.shows("Corners"));
    let corners = |panel: &Panel| {
        let n = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(star)).unwrap().clone();
        let lc = vectorcraft_doc::LiveCorners::of(&n).unwrap();
        (lc.radius(0), lc.radius(2), lc.kind(0), lc.kind(2))
    };
    let depth = undo_depth(&panel.app());
    panel.type_into("Corner Radius", "6");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    let round = craft_geom::shapes::CornerKind::Round;
    assert_eq!(corners(&panel), (0.0, 6.0, round, round));
    // The kind, from its list.
    panel.click("Corner");
    panel.click("Chamfer");
    assert_eq!(undo_depth(&panel.app()), depth + 2, "one undo step");
    assert_eq!(corners(&panel), (0.0, 6.0, round, craft_geom::shapes::CornerKind::Chamfer));
    // The whole path selected.
    panel.app().run("select.set", json!({"ids": [star]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Corner"), "no corner selected");
    // A live rectangle's corner: its own Corner Radius row and Corner menu.
    let r = rect(&mut panel.app(), 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    panel.app().run("select.anchors", json!({"id": r, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    panel.frame();
    assert!(panel.shows("Corner") && panel.shows("Corner Radius"));
    // And the Corners link, for the pop-up's rounding: Relative on the picked corner's rectangle.
    panel.click("Corners");
    panel.click("Relative");
    let n = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(r)).unwrap().clone();
    assert!(vectorcraft_doc::LiveCorners::of(&n).unwrap().radii_relative());
}

/// With Direct Selection, a live rectangle or live polygon selected whole keeps its own rows and
/// shows the Corners link, whose pop-up sets every corner of the shape. A path with Live Corners
/// selected whole shows no corner rows.
#[test]
fn a_whole_live_shape_with_direct_selection_shows_the_corners_link() {
    let mut app = new_app();
    app.select_tool("directSelection");
    let r = rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    let polygon = app.run("shape.polygon", json!({"cx": 200, "cy": 150, "radius": 50, "sides": 5})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [polygon]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Corners"), "polygon");
    panel.app().run("select.set", json!({"ids": [r]})).unwrap();
    panel.frame();
    assert!(panel.shows("Corners") && panel.shows("Corner Radius"), "rectangle");
    // The pop-up's rounding: Relative on the rectangle.
    panel.click("Corners");
    let depth = undo_depth(&panel.app());
    panel.click("Relative");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    let n = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(r)).unwrap().clone();
    assert!(vectorcraft_doc::LiveCorners::of(&n).unwrap().radii_relative());
    // A plain path selected whole: no corner selected.
    let path = square_path(&mut panel.app(), 200.0);
    panel.app().select_tool("directSelection");
    panel.app().run("select.set", json!({"ids": [path]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Corner") && !panel.shows("Corners"));
}

/// A live rectangle with Relative rounding shows its radius as a document length in its Corner
/// Radius field, as the Corners pop-up does, not as the fraction it stores.
#[test]
fn a_relative_live_rectangle_shows_its_radius_as_a_length() {
    let mut app = new_app();
    let r = rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    app.run("select.set", json!({"ids": [r]})).unwrap();
    app.run("object.setLiveShape", json!({"ids": [r], "radius": 10})).unwrap();
    app.run("object.setLiveShape", json!({"ids": [r], "relativeRadii": true})).unwrap();
    let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(r)).unwrap().clone();
    assert!(vectorcraft_doc::LiveCorners::of(&n).unwrap().radii_relative());
    let shown = crate::panels::corner_radius(&app, &n).unwrap();
    assert!((shown - 10.0).abs() < 1e-6, "the field shows {shown}");
    assert_eq!(crate::panels::picked_corners(&app).unwrap().radius.map(|r| (r - 10.0).abs() < 1e-6), Some(true), "as the pop-up does");
}

/// A square path, not a live shape, its top-left corner at (`x`, 50) → its id.
fn square_path(app: &mut VectorcraftApp, x: f64) -> u64 {
    let id = rect(app, x, 50.0, 100.0, 100.0);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("object.expandShape", json!({})).unwrap();
    id.as_u64().unwrap()
}

/// The radius and kind of each corner of path `id`, from the top-left clockwise.
fn path_corners(app: &VectorcraftApp, id: u64) -> Vec<(f64, craft_geom::shapes::CornerKind)> {
    let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let lc = vectorcraft_doc::LiveCorners::of(&n).unwrap();
    (0..4).map(|k| (lc.radius(k), lc.kind(k))).collect()
}

/// The Corners link opens a pop-up with the corner kind, the radius and the rounding of the
/// Direct-Selected corners. A radius typed there, or a kind or rounding picked, sets the three
/// picked corners and leaves the fourth as it is, each in one undo step.
#[test]
fn the_corners_link_opens_the_settings_of_the_picked_corners() {
    let mut app = new_app();
    let id = square_path(&mut app, 50.0);
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.shows("Relative") && !panel.shows("Chamfer"), "closed");
    panel.click("Corners");
    for name in ["Round", "Inverted Round", "Chamfer", "Radius", "Relative", "Absolute"] {
        assert!(panel.shows(name), "the pop-up has {name}");
    }
    let depth = undo_depth(&panel.app());
    panel.type_into("Radius", "18");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    let (round, chamfer) = (craft_geom::shapes::CornerKind::Round, craft_geom::shapes::CornerKind::Chamfer);
    assert_eq!(path_corners(&panel.app(), id), vec![(18.0, round), (18.0, round), (18.0, round), (0.0, round)]);
    // A kind, picked in the pop-up.
    panel.click("Chamfer");
    assert_eq!(undo_depth(&panel.app()), depth + 2, "one undo step");
    assert_eq!(path_corners(&panel.app(), id), vec![(18.0, chamfer), (18.0, chamfer), (18.0, chamfer), (0.0, round)]);
    // Relative rounding, for the path the corners are on.
    panel.click("Relative");
    assert_eq!(undo_depth(&panel.app()), depth + 3, "one undo step");
    let n = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    assert!(vectorcraft_doc::LiveCorners::of(&n).unwrap().radii_relative());
}

/// With a corner of each of two paths Direct-Selected and their radii different, the pop-up's
/// radius is blank; a radius typed there sets both corners, and no other, in one undo step.
#[test]
fn the_corners_pop_up_sets_picked_corners_across_paths() {
    let mut app = new_app();
    let (a, b) = (square_path(&mut app, 20.0), square_path(&mut app, 200.0));
    app.run("object.setLiveShape", json!({"ids": [a], "corners": [0], "radius": 5})).unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": a, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    app.run("select.anchors", json!({"id": b, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    assert_eq!(crate::panels::picked_corners(&app).unwrap().radius, None, "blank while the radii differ");
    let mut panel = Panel::new(app, show);
    panel.click("Corners");
    let depth = undo_depth(&panel.app());
    panel.type_into("Radius", "7");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    let round = craft_geom::shapes::CornerKind::Round;
    assert_eq!(path_corners(&panel.app(), a), vec![(7.0, round), (0.0, round), (0.0, round), (0.0, round)]);
    assert_eq!(path_corners(&panel.app(), b), vec![(0.0, round), (7.0, round), (0.0, round), (0.0, round)]);
}

/// With a corner of one path Direct-Selected and a second path selected whole, the pop-up picks
/// that corner and every corner of the second path. While one path is Relative and the other
/// Absolute, no rounding is chosen; picking Absolute sets both paths in one undo step.
#[test]
fn the_corners_pop_up_takes_every_corner_of_a_whole_path_and_mixed_rounding() {
    let mut app = new_app();
    let (a, b) = (square_path(&mut app, 20.0), square_path(&mut app, 200.0));
    app.run("object.setLiveShape", json!({"ids": [a], "corners": [0], "radius": 5})).unwrap();
    app.run("object.setLiveShape", json!({"ids": [a], "relativeRadii": true})).unwrap();
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("select.anchors", json!({"id": a, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    let picked = crate::panels::picked_corners(&app).unwrap();
    assert_eq!(picked.relative, None, "no rounding while the paths differ");
    assert_eq!(picked.items.len(), 2);
    let mut panel = Panel::new(app, show);
    panel.click("Corners");
    let depth = undo_depth(&panel.app());
    panel.click("Absolute");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    assert_eq!(crate::panels::picked_corners(&panel.app()).unwrap().relative, Some(false), "both Absolute");
    panel.type_into("Radius", "7");
    assert_eq!(undo_depth(&panel.app()), depth + 2, "one undo step");
    let round = craft_geom::shapes::CornerKind::Round;
    assert_eq!(path_corners(&panel.app(), a), vec![(7.0, round), (0.0, round), (0.0, round), (0.0, round)]);
    assert_eq!(path_corners(&panel.app(), b), vec![(7.0, round); 4], "every corner of the path selected whole");
}

/// Types `3+` into number field `name`, runs `change`, checks that the field then shows `shown`,
/// and types `1` and presses Enter. `case` names the step in a failure.
fn finish_after_change(panel: &mut Panel, case: &str, name: &str, shown: &str, change: impl FnOnce(&mut VectorcraftApp)) {
    use craft::ui::contract::Role;
    panel.click_role(name, Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("3+");
    change(&mut panel.app());
    panel.frame();
    assert_eq!(panel.value_role(name, Role::SPIN_BUTTON).as_deref(), Some(shown), "{case}: the field shows the new target's radius");
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
}

/// The one corner the Direct-Selected anchor picks ([`crate::panels::picked_corners`]).
fn picked_corner(app: &VectorcraftApp) -> usize {
    let picked = crate::panels::picked_corners(app).unwrap();
    let corners = picked.items[0]["corners"].as_array().unwrap();
    assert_eq!((picked.items.len(), corners.len()), (1, 1), "one corner is picked");
    corners[0].as_u64().unwrap() as usize
}

/// The radii of live-cornered paths `a` and `b` ([`corner_radii`]).
fn two_corner_radii(panel: &Panel, a: u64, b: u64) -> (Vec<f64>, Vec<f64>) {
    let app = panel.app();
    (corner_radii(&app, a), corner_radii(&app, b))
}

/// The radius at each anchor of live-cornered path `id`, by anchor index counted across subpaths,
/// in document lengths. An anchor that is not a corner, such as an open subpath's end, reads 0.
fn corner_radii(app: &VectorcraftApp, id: u64) -> Vec<f64> {
    let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let lc = vectorcraft_doc::LiveCorners::of(&n).unwrap();
    let anchors = lc.base.subpaths.iter().map(|sp| sp.anchors.len()).sum();
    (0..anchors).map(|k| if lc.corner(k).is_some() { crate::panels::corner_length(&lc, k) } else { 0.0 }).collect()
}

/// A corner radius typed and not yet entered is dropped when the selection moves to other corners
/// with the same radius: Enter then sets only what was typed after the change, on the corners now
/// shown. Covers the Corner Radius field of live rectangles and live polygons, each corner's field
/// of a live rectangle, the field of Direct-Selected corners and the Corners pop-up's Radius.
#[test]
fn an_unfinished_corner_radius_does_not_reach_other_corners() {
    let polygon = |app: &mut VectorcraftApp, cx: f64| {
        app.run("shape.polygon", json!({"cx": cx, "cy": 150, "radius": 40, "sides": 5})).unwrap()["id"].as_u64().unwrap()
    };
    let mut app = new_app();
    let (a, b) = (rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap(), rect(&mut app, 120.0, 20.0, 60.0, 40.0).as_u64().unwrap());
    let (p, q) = (polygon(&mut app, 80.0), polygon(&mut app, 240.0));
    let star = app.run("shape.star", json!({"cx": 200, "cy": 200, "radius1": 80, "radius2": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));

    // With the selection unchanged, the value typed so far is kept: 3+1 gives 4.
    finish_after_change(&mut panel, "unchanged", "Corner Radius", "3+", |_| {});
    assert_eq!(corner_radii(&panel.app(), a), [4.0; 4], "an unchanged target keeps the typed value");
    panel.app().run("object.setLiveShape", json!({"ids": [a], "radius": 0})).unwrap();
    panel.frame();

    // A live rectangle's Corner Radius.
    finish_after_change(&mut panel, "rectangle", "Corner Radius", "0 pt", |app| {
        app.run("select.set", json!({"ids": [b]})).unwrap();
    });
    assert_eq!(two_corner_radii(&panel, a, b), (vec![0.0; 4], vec![1.0; 4]), "rectangle: b takes 1 pt, not 3+1");

    // A live polygon's Corner Radius.
    panel.app().run("select.set", json!({"ids": [p]})).unwrap();
    panel.frame();
    finish_after_change(&mut panel, "polygon", "Corner Radius", "0 pt", |app| {
        app.run("select.set", json!({"ids": [q]})).unwrap();
    });
    assert_eq!(two_corner_radii(&panel, p, q), (vec![0.0; 5], vec![1.0; 5]), "polygon: q takes 1 pt, not 3+1");

    // Each corner's field of a live rectangle, with Single Corner Radius off.
    crate::panels::transform::set_pref(&mut panel.app(), "singleCornerRadius", false);
    panel.app().run("object.setLiveShape", json!({"ids": [a, b], "radius": 0})).unwrap();
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.frame();
    finish_after_change(&mut panel, "Top Left", "Top Left", "0 pt", |app| {
        app.run("select.set", json!({"ids": [b]})).unwrap();
    });
    assert_eq!(two_corner_radii(&panel, a, b), (vec![0.0; 4], vec![1.0, 0.0, 0.0, 0.0]), "Top Left: b takes 1 pt, not 3+1");

    // Changing the selected rectangles drops the draft while their layer stays targeted.
    panel.app().run("object.setLiveShape", json!({"ids": [a, b], "radius": 0})).unwrap();
    panel.app().run("select.set", json!({"ids": [a, b]})).unwrap();
    let layer = panel.app().session.active().unwrap().doc.default_layer().unwrap();
    panel.app().session.active_mut().unwrap().selection.target = Some(layer);
    panel.frame();
    finish_after_change(&mut panel, "selected rectangles", "Top Left", "0 pt", |app| {
        app.session.active_mut().unwrap().selection.objects.retain(|id| id.0 == b);
    });
    assert_eq!(two_corner_radii(&panel, a, b), (vec![0.0; 4], vec![1.0, 0.0, 0.0, 0.0]), "selected rectangles: b takes 1 pt, not 3+1");
    panel.app().session.active_mut().unwrap().selection.target = None;
    crate::panels::transform::set_pref(&mut panel.app(), "singleCornerRadius", true);

    // Direct-Selected corners: another corner of the same path, so the selected objects stay the same.
    panel.app().select_tool("directSelection");
    panel.app().run("select.anchors", json!({"id": star, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    panel.frame();
    let before = picked_corner(&panel.app());
    finish_after_change(&mut panel, "Direct-Selected", "Corner Radius", "0 pt", |app| {
        app.run("select.anchors", json!({"id": star, "anchors": [[0, 4]], "mode": "set"})).unwrap();
    });
    let after = picked_corner(&panel.app());
    let radii = corner_radii(&panel.app(), star);
    assert_eq!((radii[before], radii[after]), (0.0, 1.0), "Direct-Selected: the second corner takes 1 pt, not 3+1");

    // The Corners pop-up's Radius.
    panel.app().run("select.anchors", json!({"id": star, "anchors": [[0, 6]], "mode": "set"})).unwrap();
    panel.frame();
    let before = picked_corner(&panel.app());
    panel.click("Corners");
    finish_after_change(&mut panel, "pop-up", "Radius", "0 pt", |app| {
        app.run("select.anchors", json!({"id": star, "anchors": [[0, 8]], "mode": "set"})).unwrap();
    });
    let after = picked_corner(&panel.app());
    let radii = corner_radii(&panel.app(), star);
    assert_eq!((radii[before], radii[after]), (0.0, 1.0), "pop-up: the second corner takes 1 pt, not 3+1");
}

/// Rounding a Direct-Selected sharp corner gives it new anchors, and the corner fields' edit target
/// stays the same, so a scrub that rounds the corner goes on editing it.
#[test]
fn rounding_a_direct_selected_corner_keeps_the_corner_fields_target() {
    let mut app = new_app();
    let star = app.run("shape.star", json!({"cx": 200, "cy": 150, "radius1": 80, "radius2": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": star, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    let anchors = app.session.active().unwrap().selection.anchors.clone();
    let target = |app: &VectorcraftApp| {
        let picked = crate::panels::picked_corners(app).unwrap();
        crate::panels::corner_target(app, &picked.corners)
    };
    let before = target(&app);
    let picked = crate::panels::picked_corners(&app).unwrap();
    crate::panels::set_picked_corners(&mut app, &picked, json!({"radius": 5}));
    assert_eq!(corner_radii(&app, star)[picked_corner(&app)], 5.0, "the corner is rounded");
    assert_ne!(app.session.active().unwrap().selection.anchors, anchors, "the rounded corner has other anchors");
    assert_eq!(target(&app), before, "the same corner is the target");
}

/// Reversing a path drops an unfinished radius, both while the picked anchor follows its point to
/// its new index and when the old index is picked again and names a different corner: an expanded
/// rectangle, a path whose first corner and last corner have sides of the same lengths and turn
/// the same way, a crossing path whose corners share a position, a path whose reversed corner has
/// sides in the same directions, a path with two corners at the same point whose sides lean the
/// same ways, and a small subpath beside a very large one.
#[test]
fn an_unfinished_corner_radius_is_dropped_when_the_path_is_reversed() {
    let mut app = new_app();
    let expanded = rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    app.run("select.set", json!({"ids": [expanded]})).unwrap();
    app.run("object.expandShape", json!({})).unwrap();
    let kite = app.run("path.create", json!({"d": "M20 20 L26 12 L36 28 L30 20 Z"})).unwrap()["id"].as_u64().unwrap();
    let crossing = app.run("path.create", json!({"d": "M0 0 L20 20 L40 0 L40 40 L20 20 L0 40"})).unwrap()["id"].as_u64().unwrap();
    let parallel = app.run("path.create", json!({"d": "M0 0 L0 20 L20 20 L40 40 L20 40 L20 20"})).unwrap()["id"].as_u64().unwrap();
    let coincident = app.run("path.create", json!({"d": "M0 0 L20 20 L40 30 L50 40 L20 20 L0 10"})).unwrap()["id"].as_u64().unwrap();
    let small =
        app.run("path.create", json!({"d": "M0 0 L0.2 0 L0.2 0.2 L0 0.2 Z M0 0 L1000000 0 L1000000 1000000 Z"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    for (case, id, index) in [
        ("expanded rectangle", expanded, 0),
        ("kite", kite, 0),
        ("crossing path", crossing, 1),
        ("parallel sides", parallel, 1),
        ("coincident corners", coincident, 1),
        ("small subpath", small, 1),
    ] {
        // Where corner `k` is and the directions its sides leave it in.
        let corner = |app: &VectorcraftApp, k: usize| {
            let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
            let c = *vectorcraft_doc::LiveCorners::of(node).unwrap().corner(k).unwrap();
            (c.at, c.u, c.v)
        };
        // The anchors of the first subpath, where `index` is.
        let first_subpath = |app: &VectorcraftApp| {
            app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().path_data().unwrap().subpaths[0].anchors.len()
        };

        // The picked anchor follows its point to its new index, and the draft is dropped.
        panel.app().run("select.anchors", json!({"id": id, "anchors": [[0, index]], "mode": "set"})).unwrap();
        panel.frame();
        let before = corner(&panel.app(), index);
        let reversed = first_subpath(&panel.app()) - 1 - index;
        finish_after_change(&mut panel, case, "Corner Radius", "0 pt", |app| {
            app.run("path.reverse", json!({"ids": [id]})).unwrap();
        });
        let mut app = panel.app();
        let picked = picked_corner(&app);
        assert_eq!(picked, reversed, "{case}: the picked anchor follows its point");
        assert_eq!(corner(&app, picked), (before.0, before.2, before.1), "{case}: the same corner, its sides swapped");
        let radii = corner_radii(&app, id);
        assert_eq!(radii[picked], 1.0, "{case}: the picked corner takes 1 pt");
        assert!(radii.iter().all(|&radius| radius != 4.0), "{case}: no corner takes the unfinished 3+1 draft");
        app.run("edit.undo", json!({})).unwrap();
        drop(app);

        // Picking `index` again after the reversal names a different corner and drops the draft.
        panel.app().run("select.anchors", json!({"id": id, "anchors": [[0, index]], "mode": "set"})).unwrap();
        panel.frame();
        let before = corner(&panel.app(), index);
        finish_after_change(&mut panel, case, "Corner Radius", "0 pt", |app| {
            app.run("path.reverse", json!({"ids": [id]})).unwrap();
            app.run("select.anchors", json!({"id": id, "anchors": [[0, index]], "mode": "set"})).unwrap();
        });
        let app = panel.app();
        assert_ne!(corner(&app, index), before, "{case}: index {index} names a different corner");
        assert_eq!(picked_corner(&app), index, "{case}: index {index} is picked");
        let radii = corner_radii(&app, id);
        assert_eq!(radii[index], 1.0, "{case}: the corner now picked takes 1 pt");
        assert!(radii.iter().all(|&radius| radius != 4.0), "{case}: no corner takes the unfinished 3+1 draft");
    }
}

/// Reversing another subpath keeps an unfinished radius for the picked corner of the first subpath.
#[test]
fn an_unfinished_corner_radius_stays_when_another_subpath_is_reversed() {
    let mut app = new_app();
    let id = app.run("path.create", json!({"d": "M0 0 L40 0 L40 30 L0 30 Z M100 100 L140 100 L120 140 Z"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    finish_after_change(&mut panel, "second subpath reversed", "Corner Radius", "3+", |app| {
        app.run("path.reverse", json!({"ids": [id], "subpath": 1})).unwrap();
    });
    let app = panel.app();
    assert_eq!(picked_corner(&app), 1, "the first subpath's corner stays picked");
    let radii = corner_radii(&app, id);
    assert_eq!(radii[1], 4.0, "the picked corner takes 3+1");
    assert!(radii[..4].iter().enumerate().all(|(index, &radius)| index == 1 || radius == 0.0), "the other corners of the first subpath stay sharp");
}

/// Moving another subpath's bounds keeps an unfinished radius for the picked corner of the first subpath.
#[test]
fn an_unfinished_corner_radius_stays_when_another_subpath_moves_the_bounds() {
    let mut app = new_app();
    let id = app.run("path.create", json!({"d": "M0 0 L40 0 L40 30 L0 30 Z M100 100 L140 100 L120 140 Z"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    finish_after_change(&mut panel, "second subpath moves the bounds", "Corner Radius", "3+", |app| {
        app.run("path.moveAnchor", json!({"id": id, "subpath": 1, "anchor": 0, "x": -200, "y": -200})).unwrap();
    });
    let app = panel.app();
    assert_eq!(picked_corner(&app), 1, "the first subpath's corner stays picked");
    let radii = corner_radii(&app, id);
    assert_eq!(radii[1], 4.0, "the picked corner takes 3+1");
    assert!(radii[..4].iter().enumerate().all(|(index, &radius)| index == 1 || radius == 0.0), "the other corners of the first subpath stay sharp");
}

/// Moving, rotating or scaling a live shape keeps an unfinished Corner Radius: Enter gives 3+1.
/// Moving a path keeps its corner target, and scaling a path drops it.
#[test]
fn an_unfinished_corner_radius_stays_while_the_shape_moves_rotates_or_scales() {
    let mut app = new_app();
    let p = app.run("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 40, "sides": 5})).unwrap()["id"].as_u64().unwrap();
    let r = rect(&mut app, 200.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    let path = square_path(&mut app, 300.0);
    let slanted = app.run("path.create", json!({"d": "M300 50 L360 70 L340 130 L290 110 Z"})).unwrap()["id"].as_u64().unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    let cases: [(&str, u64, usize, &str, Value); 4] = [
        ("polygon moved", p, 5, "object.move", json!({"dx": 12.25, "dy": -5})),
        ("polygon rotated", p, 5, "object.rotate", json!({"angle": 30})),
        ("rectangle scaled", r, 4, "object.scale", json!({"sx": 200, "sy": 100})),
        ("rectangle rotated", r, 4, "object.rotate", json!({"angle": 30})),
    ];
    for (case, id, corners, command, params) in cases {
        panel.app().run("select.set", json!({"ids": [id]})).unwrap();
        panel.frame();
        finish_after_change(&mut panel, case, "Corner Radius", "3+", |app| {
            app.run(command, params).unwrap();
        });
        assert_eq!(corner_radii(&panel.app(), id), vec![4.0; corners], "{case}: every corner takes 3+1");
        panel.app().run("object.setLiveShape", json!({"ids": [id], "radius": 0})).unwrap();
        panel.frame();
    }
    // Moving a path keeps its Direct-Selected corner target; scaling the path drops it.
    let mut app = panel.app();
    for path in [path, slanted] {
        let target = |app: &mut VectorcraftApp| {
            app.select_tool("directSelection");
            app.run("select.anchors", json!({"id": path, "anchors": [[0, 0]], "mode": "set"})).unwrap();
            let picked = crate::panels::picked_corners(app).unwrap();
            crate::panels::corner_target(app, &picked.corners)
        };
        let before = target(&mut app);
        let case = "path moved";
        app.select_tool("selection");
        app.run("select.set", json!({"ids": [path]})).unwrap();
        app.run("object.move", json!({"dx": 12.25, "dy": -5})).unwrap();
        assert_eq!(target(&mut app), before, "{case}: the same corner is the target");
        for (case, params) in [("path scaled", json!({"sx": 200, "sy": 200})), ("path scaled unevenly", json!({"sx": 200, "sy": 100}))] {
            let before = target(&mut app);
            app.select_tool("selection");
            app.run("select.set", json!({"ids": [path]})).unwrap();
            app.run("object.scale", params).unwrap();
            assert_ne!(target(&mut app), before, "{case}: scaling the path drops the value");
        }
    }
}

/// A Direct-Selected live star corner keeps an unfinished radius while the star rotates.
#[test]
fn an_unfinished_corner_radius_stays_while_a_star_rotates() {
    let mut app = new_app();
    let id = app.run("shape.star", json!({"cx": 100, "cy": 100, "radius1": 40, "radius2": 20, "points": 5})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    panel.frame();
    finish_after_change(&mut panel, "star rotated", "Corner Radius", "3+", |app| {
        app.select_tool("selection");
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("object.rotate", json!({"angle": 30})).unwrap();
        app.select_tool("directSelection");
        app.run("select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    });
    let app = panel.app();
    let picked = picked_corner(&app);
    assert_eq!(picked, 0, "the same star corner stays selected");
    assert_eq!(corner_radii(&app, id)[picked], 4.0, "the picked corner takes 3+1");
}

/// Selecting the same rectangles in another order keeps an unfinished radius for all their corners.
#[test]
fn an_unfinished_corner_radius_stays_when_the_same_objects_are_selected_in_another_order() {
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    let b = rect(&mut app, 200.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    finish_after_change(&mut panel, "selection order", "Corner Radius", "3+", |app| {
        app.run("select.set", json!({"ids": [b, a]})).unwrap();
    });
    assert_eq!(corner_radii(&panel.app(), a), [4.0; 4], "every corner of the first rectangle takes 3+1");
    assert_eq!(corner_radii(&panel.app(), b), [4.0; 4], "every corner of the second rectangle takes 3+1");
}

/// A live polygon's Corner Radius typed and not yet entered is dropped when the polygon gains a
/// side, since Enter would then set a corner the value was not typed for.
#[test]
fn an_unfinished_corner_radius_is_dropped_when_a_polygon_gains_a_side() {
    let mut app = new_app();
    let p = app.run("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 40, "sides": 5})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [p]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    finish_after_change(&mut panel, "sides", "Corner Radius", "0 pt", |app| {
        app.run("object.setLiveShape", json!({"ids": [p], "sides": 6})).unwrap();
    });
    assert_eq!(corner_radii(&panel.app(), p), [1.0; 6], "every corner of the six takes 1 pt, not 3+1");

    let p = panel.app().run("shape.polygon", json!({"cx": 200, "cy": 100, "radius": 40, "sides": 5})).unwrap()["id"].as_u64().unwrap();
    panel.app().select_tool("directSelection");
    panel.app().run("select.anchors", json!({"id": p, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    panel.frame();
    finish_after_change(&mut panel, "Direct-Selected vertex", "Corner Radius", "0 pt", |app| {
        app.run("object.setLiveShape", json!({"ids": [p], "sides": 6})).unwrap();
        app.run("select.anchors", json!({"id": p, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    });
    assert_eq!(picked_corner(&panel.app()), 2, "the same anchor index stays selected");
    assert!(corner_radii(&panel.app(), p).iter().all(|&radius| radius != 4.0), "no corner takes the unfinished 3+1 draft");
}

/// A live shape's Corner Radius typed and not yet entered is dropped when Direct Selection moves
/// to another corner of the same shape: the selected objects stay the same, and the corner the
/// field sets changes.
#[test]
fn an_unfinished_live_shape_corner_radius_is_dropped_when_another_corner_is_direct_selected() {
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    let p = app.run("shape.polygon", json!({"cx": 200, "cy": 150, "radius": 40, "sides": 5})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": a, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    panel.frame();
    finish_after_change(&mut panel, "rectangle corner", "Corner Radius", "0 pt", |app| {
        app.run("select.anchors", json!({"id": a, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    });
    assert_eq!(corner_radii(&panel.app(), a), [0.0, 1.0, 0.0, 0.0], "rectangle corner: the second corner takes 1 pt, not 3+1");

    panel.app().run("select.anchors", json!({"id": p, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    panel.frame();
    finish_after_change(&mut panel, "polygon corner", "Corner Radius", "0 pt", |app| {
        app.run("select.anchors", json!({"id": p, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    });
    assert_eq!(corner_radii(&panel.app(), p), [0.0, 0.0, 1.0, 0.0, 0.0], "polygon corner: the third corner takes 1 pt, not 3+1");
}

/// With Single Corner Radius off, a Top Left radius typed and not yet entered stays while Direct
/// Selection moves to another anchor of the same live rectangle: the field sets the top left
/// corner whichever anchors are selected.
#[test]
fn an_unfinished_rectangle_corner_radius_stays_while_its_anchors_change() {
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    crate::panels::transform::set_pref(&mut panel.app(), "singleCornerRadius", false);
    panel.app().select_tool("directSelection");
    panel.app().run("select.anchors", json!({"id": a, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    panel.frame();
    finish_after_change(&mut panel, "anchors", "Top Left", "3+", |app| {
        app.run("select.anchors", json!({"id": a, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    });
    assert_eq!(corner_radii(&panel.app(), a), [4.0, 0.0, 0.0, 0.0], "the typed value is kept: 3+1 gives 4");
}

/// A corner radius typed and not yet entered is dropped when File › Revert replaces the document,
/// even where the same rectangle is selected again with the same radius.
#[test]
fn an_unfinished_corner_radius_is_dropped_by_file_revert() {
    let mut app = new_app();
    let id = rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    let dir = vectorcraft_testkit::TempDir::new("corner-radius-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Corners.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the rectangle as saved.
    rect(&mut app, 200.0, 200.0, 20.0, 20.0);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    finish_after_change(&mut panel, "File Revert", "Corner Radius", "0 pt", |app| {
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
    });
    assert_eq!(corner_radii(&panel.app(), id), [1.0; 4], "Revert drops the unfinished value");
}

/// A corner radius typed and not yet entered is dropped when Undo or Redo restores the document,
/// even where the same rectangle is selected again with the same radius.
#[test]
fn an_unfinished_corner_radius_is_dropped_by_undo_and_redo() {
    for command in ["edit.undo", "edit.redo"] {
        let mut app = new_app();
        let id = rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
        // A step for Undo to take back and Redo to make again, leaving the rectangle as it is.
        rect(&mut app, 200.0, 200.0, 20.0, 20.0);
        if command == "edit.redo" {
            app.run("edit.undo", json!({})).unwrap();
        }
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(420.0, 920.0));
        finish_after_change(&mut panel, command, "Corner Radius", "0 pt", |app| {
            app.run(command, json!({})).unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
        });
        assert_eq!(corner_radii(&panel.app(), id), [1.0; 4], "{command} drops the unfinished value");
    }
}

/// One effect on the one selected object shows its name and a Delete icon beside the fx button,
/// which removes it in one undo step, the object's own or its stroke's. With several effects the
/// icon activates the Appearance panel; without one, or with several objects selected, no name.
#[test]
fn one_effect_has_a_delete_icon_in_appearance() {
    let mut app = new_app();
    let id = rect(&mut app, 20.0, 20.0, 80.0, 60.0);
    let node = vectorcraft_doc::NodeId(id.as_u64().unwrap());
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut panel = Panel::new(app, show);
    let effects = |panel: &Panel| {
        let n = panel.app().session.active().unwrap().doc.node(node).unwrap().clone();
        n.appearance.effects.len() + n.appearance.items.iter().map(|i| i.effects().len()).sum::<usize>()
    };
    let name = super::super::appearance::shown_effect_label("stylize.dropShadow");
    assert!(!panel.shows(&name), "no effect");
    // The object's own effect.
    panel.app().run("effect.apply", json!({"effect": "stylize.dropShadow"})).unwrap();
    panel.frame();
    assert!(panel.shows(&name));
    let depth = undo_depth(&panel.app());
    panel.click("Remove Effect");
    assert_eq!((effects(&panel), undo_depth(&panel.app())), (0, depth + 1), "removed in one undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(effects(&panel), 1);
    // The stroke's effect.
    panel.app().run("edit.undo", json!({})).unwrap();
    let stroke = panel.app().session.active().unwrap().doc.node(node).unwrap().appearance.items.iter().position(|i| !i.is_fill()).unwrap();
    panel.app().run("effect.apply", json!({"effect": "stylize.dropShadow", "item": stroke})).unwrap();
    panel.frame();
    let depth = undo_depth(&panel.app());
    panel.click("Remove Effect");
    assert_eq!((effects(&panel), undo_depth(&panel.app())), (0, depth + 1), "the stroke's effect removed in one undo step");
    // Two effects: the icon activates the Appearance panel and removes nothing.
    panel.app().run("effect.apply", json!({"effect": "stylize.dropShadow"})).unwrap();
    panel.app().run("effect.apply", json!({"effect": "stylize.dropShadow", "item": stroke})).unwrap();
    panel.frame();
    assert!(!panel.shows(&name));
    let depth = undo_depth(&panel.app());
    // PLAN: the icon fires `window.panel.activate {panel: "appearance"}`, which the dock's service handles; only its effect on the document is read here.
    panel.click("Remove Effect");
    assert_eq!((effects(&panel), undo_depth(&panel.app())), (2, depth));
    // Two objects with one effect each: no name.
    panel.app().run("edit.undo", json!({})).unwrap();
    let other = rect(&mut panel.app(), 200.0, 20.0, 40.0, 40.0);
    panel.app().run("effect.apply", json!({"effect": "stylize.dropShadow"})).unwrap();
    panel.app().run("select.set", json!({"ids": [id, other]})).unwrap();
    panel.frame();
    assert!(!panel.shows(&name), "two objects");
}

#[test]
fn properties_remove_effect_requires_the_whole_symbol_instance() {
    let mut app = new_app();
    let left = rect(&mut app, 20.0, 20.0, 20.0, 20.0);
    let right = rect(&mut app, 60.0, 20.0, 20.0, 20.0);
    let instance = app.run("symbol.new", json!({"type": "dynamic", "ids": [left, right]})).unwrap()["id"].clone();
    let node = vectorcraft_doc::NodeId(instance.as_u64().unwrap());
    app.run("effect.apply", json!({"ids": [instance], "effect": "stylize.dropShadow"})).unwrap();
    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    let mut panel = Panel::new(app, show);
    let effects = |panel: &Panel| panel.app().session.active().unwrap().doc.node(node).unwrap().appearance.effects.len();
    let depth = undo_depth(&panel.app());

    assert_eq!(effects(&panel), 1);
    panel.click("Remove Effect");
    assert_eq!((effects(&panel), undo_depth(&panel.app())), (1, depth), "a part cannot remove the whole instance’s effect");
    assert!(!panel.enabled("Remove Effect"));
    assert!(panel.shows("Appearance panel"), "Appearance remains available for inspection");

    panel.app().run("select.set", json!({"ids": [instance]})).unwrap();
    panel.frame();
    assert!(panel.enabled("Remove Effect"));
    panel.click("Remove Effect");
    assert_eq!((effects(&panel), undo_depth(&panel.app())), (0, depth + 1));
}

/// A rectangle at 100, 100, 100 × 60 pt, selected, with `then` run on it, and the Transform
/// panel's reference point on the top-left square.
fn reference_setup(then: &[(&str, Value)]) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 60})).unwrap();
    for (id, p) in then {
        app.run(id, p.clone()).unwrap();
    }
    app.ui.transform_panel.reference_point = 0;
    app
}

/// The Properties panel with the Transform panel below it, as when both are open.
fn properties_and_transform(app: &mut VectorcraftApp, ui: &mut Ui) {
    show(app, ui);
    ui.separator();
    crate::panels::transform::show(app, ui);
}

/// A panel (or panels) drawn in a test frame.
type Draw = fn(&mut VectorcraftApp, &mut Ui);

fn near(a: craft_geom::Point, b: craft_geom::Point) -> bool {
    (a - b).hypot() < 1e-6
}

/// #4285: with the locator's top-left square chosen, a rotation typed in the Properties panel's
/// Transform section turns the selection about the box's top-left corner, as the Transform panel
/// does: on a plain rectangle, on one already turned 30°, and with the Transform panel open too.
#[test]
fn a_typed_rotation_turns_about_the_reference_point() {
    // (case, the angle the rectangle starts at, the panels, the angle typed)
    let cases: [(&str, f64, Draw, &str); 4] = [
        ("section", 0.0, transform_section, "45"),
        ("panel", 0.0, show, "45"),
        ("turned 30°", 30.0, transform_section, "60"),
        ("with the Transform panel", 0.0, properties_and_transform, "45"),
    ];
    for (case, start, draw, value) in cases {
        let mut panel = Panel::new(reference_setup(&[("object.rotate", json!({"angle": start}))]), draw);
        assert_eq!(panel.app().ui.transform_panel.reference_point, 0, "{case}: the locator's choice");
        let corner = panel.app().selection_box().unwrap().reference_point(0);
        panel.type_into("Rotate", value);
        let mut app = panel.app();
        let bx = app.selection_box().unwrap();
        assert!((bx.angle - value.parse::<f64>().unwrap()).abs() < 1e-6, "{case}: turned to {}", bx.angle);
        assert!(near(bx.reference_point(0), corner), "{case}: the top-left corner {corner:?} moved to {:?}", bx.reference_point(0));
    }
}

/// #4285: the flip buttons mirror the selection about the chosen reference point: with the
/// top-left square, across the box's left edge (left-right) or top edge (top-bottom).
#[test]
fn the_flip_buttons_mirror_about_the_reference_point() {
    for (button, want) in [("Flip Along Horizontal Axis", (0.0, 100.0, 100.0, 160.0)), ("Flip Along Vertical Axis", (100.0, 40.0, 200.0, 100.0))] {
        let mut panel = Panel::new(reference_setup(&[]), transform_section);
        panel.click(button);
        let r = panel.app().selection_box().unwrap().rect;
        let got = (r.x0, r.y0, r.x1, r.y1);
        assert!([got.0 - want.0, got.1 - want.1, got.2 - want.2, got.3 - want.3].iter().all(|d| d.abs() < 1e-6), "{button}: {got:?}, want {want:?}");
    }
}

/// With Use Registration Point for Symbol on, one symbol instance turns about its symbol's
/// registration point (here the bottom-right one) whatever the locator shows: the locator
/// follows the registration point.
#[test]
fn a_symbol_instance_turns_about_its_registration_point() {
    let mut app = reference_setup(&[]);
    let id = app.run("symbol.new", json!({"name": "Corner", "registration": 8})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.prefs.use_registration_point_for_symbol = true;
    let mut panel = Panel::new(app, transform_section);
    panel.type_into("Rotate", "45");
    let mut app = panel.app();
    let bx = app.selection_box().unwrap();
    assert!((bx.angle - 45.0).abs() < 1e-6, "turned to {}", bx.angle);
    assert!(near(bx.reference_point(8), craft_geom::Point::new(200.0, 160.0)), "the registration point moved to {:?}", bx.reference_point(8));
}

/// With nothing selected the panel's heading is No Selection and "Document" appears once, as the
/// Document section's title, not also as the heading above it.
#[test]
fn nothing_selected_shows_document_once() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    assert!(panel.shows("No Selection"));
    let documents = panel.texts().iter().filter(|(text, _)| text == "Document").count();
    assert_eq!(documents, 1, "\"Document\" is shown once");
}

/// Ruler guides selected on their own (a click on one) show a Guides heading and a Transform
/// section, where X moves the vertical ones and Y the horizontal ones; with art selected too, the
/// panel shows the art's sections.
#[test]
fn selected_guides_show_their_position_in_a_transform_section() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let v = app.run("guide.add", json!({"vertical": true, "pos": 30})).unwrap()["index"].as_u64().unwrap();
    let h = app.run("guide.add", json!({"vertical": false, "pos": 20})).unwrap()["index"].as_u64().unwrap();
    let pos = |panel: &Panel, i: u64| panel.app().session.doc().unwrap().doc.ruler_guides()[i as usize].pos;
    let mut panel = Panel::new(app, show);
    for (index, name, before) in [(v, "X", 30.0), (h, "Y", 20.0)] {
        panel.app().run("guide.select", json!({"indexes": [index]})).unwrap();
        panel.frame();
        for shown in ["Guides", "Transform", "X", "Y"] {
            assert!(panel.shows(shown), "{shown:?}");
        }
        assert!(!panel.shows("Document"));
        panel.click(name);
        panel.key(Key::ArrowUp, Modifiers::NONE);
        panel.click("Guides");
        assert_eq!((pos(&panel, index) - before).abs(), 1.0, "{name} moves the selected guide");
    }
    // A guide and a rectangle: the rectangle's sections.
    let id = rect(&mut panel.app(), 10.0, 10.0, 30.0, 40.0);
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    panel.app().run("guide.select", json!({"indexes": [v], "toggle": true})).unwrap();
    panel.frame();
    assert!(!panel.shows("Guides") && panel.shows("Width"));
}

/// Ruler guides selected on their own show the Align section, whose buttons line them up as the
/// Align panel's do: Horizontal Align Left moves two vertical guides to the leftmost one.
#[test]
fn selected_guides_show_align_buttons_that_align_them() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let a = app.run("guide.add", json!({"vertical": true, "pos": 30})).unwrap()["index"].as_u64().unwrap();
    let b = app.run("guide.add", json!({"vertical": true, "pos": 80})).unwrap()["index"].as_u64().unwrap();
    let pos = |panel: &Panel, i: u64| panel.app().session.doc().unwrap().doc.ruler_guides()[i as usize].pos;
    let mut panel = Panel::new(app, show);
    // One guide: the section shows, and Align to the selection leaves it where it is.
    panel.app().run("guide.select", json!({"indexes": [b]})).unwrap();
    panel.frame();
    assert!(panel.shows("Guides") && panel.shows("Align"));
    assert!(panel.enabled("Horizontal Align Left"));
    panel.app().run("guide.select", json!({"indexes": [a, b]})).unwrap();
    panel.frame();
    assert!(panel.enabled("Horizontal Align Left"), "guides alone can be aligned");
    panel.click("Horizontal Align Left");
    assert_eq!((pos(&panel, a), pos(&panel, b)), (30.0, 30.0), "both guides at the leftmost one");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(pos(&panel, b), 80.0, "one undo step");
    // Nothing selected: no Align section.
    panel.app().run("select.none", json!({})).unwrap();
    panel.frame();
    assert!(!panel.shows("Horizontal Align Left"));
}

/// Two 20 pt squares attached to a horizontal line in an Objects on Path group (`rotate` degrees),
/// with the group selected → the group.
fn objects_on_path(app: &mut VectorcraftApp, y: f64, rotate: f64) -> Value {
    let line = app.run("shape.line", json!({"x1": 20, "y1": y, "x2": 380, "y2": y})).unwrap()["id"].clone();
    let a = rect(app, 40.0, y - 60.0, 20.0, 20.0);
    let b = rect(app, 80.0, y - 60.0, 20.0, 20.0);
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let group = app.run("object.objectsOnPath.attach", json!({"path": line, "rotate": rotate})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    group
}

/// The Pivot and Rotate of the Objects on Path group `id`.
fn pivot_rotate(app: &VectorcraftApp, id: &Value) -> (u8, f64) {
    let d = &app.session.active().unwrap().doc;
    let rec = d.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().extras().objects_on_path.as_deref().unwrap();
    (rec.pivot, rec.rotate)
}

/// The Objects on Path Options section alone.
fn objects_on_path_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    // PLAN: assumed `objects_on_path_section` lives in `object_sections` beside `selected_objects_on_path`.
    if let Some(oop) = super::object_sections::selected_objects_on_path(app) {
        super::object_sections::objects_on_path_section(app, ui, &oop);
    }
}

/// The help page's Objects on Path Options section of the Properties panel shows for an Objects on
/// Path group selected on its own or with other such groups, and not for a plain group, an object
/// or an Objects on Path group selected with another object.
#[test]
fn objects_on_path_groups_show_objects_on_path_options() {
    let mut app = new_app();
    let group = objects_on_path(&mut app, 150.0, 0.0);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Objects on Path Options") && panel.shows("Pivot") && panel.shows("Rotate"), "one group");
    let other = objects_on_path(&mut panel.app(), 250.0, 0.0);
    panel.app().run("select.set", json!({"ids": [group, other]})).unwrap();
    panel.frame();
    assert!(panel.shows("Objects on Path Options"), "two groups");
    let r = rect(&mut panel.app(), 300.0, 20.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [group, r]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Objects on Path Options"), "a group and a rectangle");
    panel.app().run("select.set", json!({"ids": [r]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Objects on Path Options"), "a rectangle");
    let s = rect(&mut panel.app(), 340.0, 20.0, 20.0, 20.0);
    panel.app().run("select.set", json!({"ids": [r, s]})).unwrap();
    panel.app().run("object.group", json!({})).unwrap();
    panel.frame();
    assert!(!panel.shows("Objects on Path Options"), "a plain group");
}

/// A click on a Pivot square and a typed Rotate each set the selected groups' Objects on Path
/// Options in one undo step: one group's, and two groups' at once, where Rotate starts blank as
/// the groups' angles differ.
#[test]
fn objects_on_path_options_set_pivot_and_rotate_in_one_undo_step() {
    let mut app = reference_setup(&[]);
    let group = objects_on_path(&mut app, 150.0, 0.0);
    let mut panel = Panel::new(app, objects_on_path_options);
    let depth = undo_depth(&panel.app());
    panel.click("Top left");
    assert_eq!(pivot_rotate(&panel.app(), &group), (0, 0.0), "Pivot: top left");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    panel.type_into("Rotate", "30");
    assert_eq!(pivot_rotate(&panel.app(), &group), (0, 30.0), "Rotate: 30°");
    assert_eq!(undo_depth(&panel.app()), depth + 2, "one undo step");
    let other = objects_on_path(&mut panel.app(), 250.0, 45.0);
    panel.app().run("select.set", json!({"ids": [group, other]})).unwrap();
    panel.frame();
    assert!(!matches!(panel.value("Rotate").as_deref(), Some("30°" | "45°")), "Rotate is blank");
    let depth = undo_depth(&panel.app());
    panel.click("Bottom right");
    assert_eq!(
        {
            let app = panel.app();
            (pivot_rotate(&app, &group), pivot_rotate(&app, &other))
        },
        ((8, 30.0), (8, 45.0)),
        "both groups' Pivot"
    );
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step for both groups");
}

/// Releasing Rotate after an outside fill reapplies the angle to the rolled-back document.
/// Repeated frames still skip redundant writes, and Escape keeps only the independent fill.
#[test]
fn a_rotate_scrub_keeps_its_angle_and_outside_fill_as_separate_steps() {
    use craft::ui::contract::Role;
    use craft::ui::runtime::env::{ScrubDrags, with_env};
    fn show_scrub(app: &mut VectorcraftApp, ui: &mut Ui) {
        with_env(
            ui,
            |env| {
                env.values.set(ScrubDrags::FieldAndLabel);
            },
            |ui| objects_on_path_options(app, ui),
        );
    }
    for cancel in [false, true] {
        let mut app = new_app();
        let other = rect(&mut app, 10.0, 10.0, 10.0, 10.0);
        let group = objects_on_path(&mut app, 150.0, 0.0);
        let mut panel = Panel::new(app, show_scrub);
        let base = undo_depth(&panel.app());
        panel.drag_hold_role("Rotate", Role::SPIN_BUTTON, egui::vec2(30.0, 0.0));
        let angle = pivot_rotate(&panel.app(), &group).1;
        assert_ne!(angle, 0.0, "the scrub applies an angle");
        let journaled = panel.app().session.journal.len();
        panel.frame();
        assert_eq!(panel.app().session.journal.len(), journaled, "unchanged Updates do not write again");
        panel.app().run("paint.setFill", json!({"id": other, "color": "#ff0000"})).unwrap();
        let filled = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other.as_u64().unwrap())).unwrap().appearance.clone();
        if cancel {
            panel.key(Key::Escape, Modifiers::NONE);
        } else {
            panel.release();
        }
        assert_eq!(pivot_rotate(&panel.app(), &group).1, if cancel { 0.0 } else { angle }, "the final angle survives Commit only");
        assert_eq!(undo_depth(&panel.app()), base + if cancel { 1 } else { 2 }, "the fill has its own step");
        if !cancel {
            panel.app().run("edit.undo", json!({})).unwrap();
        }
        assert_eq!(pivot_rotate(&panel.app(), &group).1, 0.0, "Undo restores the angle");
        assert_eq!(
            panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other.as_u64().unwrap())).unwrap().appearance,
            filled,
            "the fill survives undoing the angle"
        );
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_ne!(
            panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other.as_u64().unwrap())).unwrap().appearance,
            filled,
            "the next Undo restores the fill"
        );
    }
}

/// Clicks Rotate, selects its text and types `3+`, leaving the value unfinished.
fn unfinished_rotate(panel: &mut Panel) {
    use craft::ui::contract::Role;
    panel.click_role("Rotate", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("3+");
}

/// Types `1` into the focused field and presses Enter.
fn finish_with_one(panel: &mut Panel) {
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
}

/// A Rotate value typed for one Objects on Path group and not yet entered stays with that group:
/// with the selection unchanged, `3+` then `1` and Enter gives 4°. After another group with the
/// same Rotate is selected, the field shows that group's value and `1` and Enter gives it 1°. The
/// same groups selected in another order keep the value.
#[test]
fn an_unfinished_rotate_value_does_not_reach_another_group() {
    use craft::ui::contract::Role;
    let mut app = new_app();
    let a = objects_on_path(&mut app, 150.0, 0.0);
    let b = objects_on_path(&mut app, 250.0, 0.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, objects_on_path_options);
    let rotates = |panel: &Panel| {
        let app = panel.app();
        (pivot_rotate(&app, &a).1, pivot_rotate(&app, &b).1)
    };
    unfinished_rotate(&mut panel);
    panel.frame();
    finish_with_one(&mut panel);
    assert_eq!(rotates(&panel), (4.0, 0.0), "an unchanged target keeps the typed value");
    panel.app().run("object.objectsOnPath.options", json!({"ids": [a], "rotate": 0})).unwrap();
    panel.frame();

    unfinished_rotate(&mut panel);
    panel.app().run("select.set", json!({"ids": [b]})).unwrap();
    panel.frame();
    assert_ne!(panel.value_role("Rotate", Role::SPIN_BUTTON).as_deref(), Some("3+"), "the field drops the value typed for a");
    finish_with_one(&mut panel);
    assert_eq!(rotates(&panel), (0.0, 1.0), "b takes 1°, not 3+1");

    // The same groups selected in another order keep the value typed so far.
    panel.app().run("object.objectsOnPath.options", json!({"ids": [b], "rotate": 0})).unwrap();
    panel.app().run("select.set", json!({"ids": [a, b]})).unwrap();
    panel.frame();
    unfinished_rotate(&mut panel);
    panel.app().run("select.set", json!({"ids": [b, a]})).unwrap();
    panel.frame();
    finish_with_one(&mut panel);
    assert_eq!(rotates(&panel), (4.0, 4.0), "the same groups in another order keep the typed value");
}

/// A Rotate value typed and not yet entered is dropped when another document becomes active, even
/// where its group has the same id and Rotate.
#[test]
fn an_unfinished_rotate_value_is_dropped_by_another_document() {
    let mut app = new_app();
    let first = objects_on_path(&mut app, 150.0, 0.0);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let second = objects_on_path(&mut app, 150.0, 0.0);
    assert_eq!(first, second, "both documents' groups have the same id");
    app.run("document.activate", json!({"index": 0})).unwrap();
    let mut panel = Panel::new(app, objects_on_path_options);
    let rotate = |panel: &mut Panel, index: u64| {
        panel.app().run("document.activate", json!({"index": index})).unwrap();
        pivot_rotate(&panel.app(), &first).1
    };

    unfinished_rotate(&mut panel);
    panel.app().run("document.activate", json!({"index": 1})).unwrap();
    panel.frame();
    finish_with_one(&mut panel);
    assert_eq!((rotate(&mut panel, 0), rotate(&mut panel, 1)), (0.0, 1.0), "the other document takes 1°");
}

/// A Rotate value typed and not yet entered is dropped when File › Revert replaces the document's
/// content, even where the restored group, selected again, has the same id and Rotate.
#[test]
fn an_unfinished_rotate_value_is_dropped_by_file_revert() {
    let mut app = new_app();
    let group = objects_on_path(&mut app, 150.0, 0.0);
    let dir = vectorcraft_testkit::TempDir::new("objects-on-path-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Objects on Path.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the group as saved.
    rect(&mut app, 300.0, 20.0, 20.0, 20.0);
    app.run("select.set", json!({"ids": [group]})).unwrap();
    let mut panel = Panel::new(app, objects_on_path_options);
    unfinished_rotate(&mut panel);

    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.app().run("select.set", json!({"ids": [group]})).unwrap();
    panel.frame();
    finish_with_one(&mut panel);
    assert_eq!(pivot_rotate(&panel.app(), &group).1, 1.0, "Revert drops the unfinished value");
}

/// A Rotate value typed and not yet entered is dropped when Undo takes its group away and a new group with the same
/// Rotate takes the undone group's id.
#[test]
fn an_unfinished_rotate_value_does_not_reach_a_group_that_takes_an_undone_groups_id() {
    let mut app = new_app();
    let line = app.run("shape.line", json!({"x1": 20, "y1": 150, "x2": 380, "y2": 150})).unwrap()["id"].clone();
    let objects = [rect(&mut app, 40.0, 90.0, 20.0, 20.0), rect(&mut app, 80.0, 90.0, 20.0, 20.0)];
    let attach = |app: &mut VectorcraftApp| {
        app.run("select.set", json!({"ids": objects})).unwrap();
        let group = app.run("object.objectsOnPath.attach", json!({"path": line, "rotate": 0})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [group]})).unwrap();
        group
    };
    let group = attach(&mut app);
    let mut panel = Panel::new(app, objects_on_path_options);
    unfinished_rotate(&mut panel);
    panel.app().run("edit.undo", json!({})).unwrap();
    let again = attach(&mut panel.app());
    assert_eq!(again, group, "the new group takes the undone group's id");
    panel.frame();
    finish_with_one(&mut panel);
    assert_eq!(pivot_rotate(&panel.app(), &again).1, 1.0, "the new group takes 1°, not 3+1");
}

/// A Rotate value typed for a duplicated group in a preview and not yet entered is dropped when canceling the preview
/// takes the copy away and a new copy with the same Rotate takes its id.
#[test]
fn an_unfinished_rotate_value_does_not_reach_a_group_that_takes_a_canceled_previews_group_id() {
    let mut app = new_app();
    let group = objects_on_path(&mut app, 150.0, 0.0);
    app.run("select.set", json!({"ids": [group]})).unwrap();
    app.session.begin_interaction("Duplicate").unwrap();
    app.session.preview("edit.duplicate", &json!({})).unwrap();
    let copy = app.session.active().unwrap().selection.objects.clone();
    assert!(copy.len() == 1 && copy[0].0 != group.as_u64().unwrap(), "the preview selects the copy");
    let mut panel = Panel::new(app, objects_on_path_options);
    unfinished_rotate(&mut panel);
    {
        let mut app = panel.app();
        let rollbacks = app.session.active().unwrap().rollbacks;
        app.session.cancel_interaction().unwrap();
        assert!(app.session.active().unwrap().rollbacks > rollbacks, "canceling the preview advances the rollback count");
        app.run("edit.duplicate", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().selection.objects, copy, "the new copy takes the canceled copy's id");
    }
    panel.frame();
    finish_with_one(&mut panel);
    assert_eq!(pivot_rotate(&panel.app(), &json!(copy[0].0)).1, 1.0, "the new copy takes 1°, not 3+1");
}

/// The objects of the Objects on Path group `id`, in their order along the path.
fn on_path(app: &VectorcraftApp, id: &Value) -> Vec<u64> {
    let d = &app.session.active().unwrap().doc;
    let rec = d.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().extras().objects_on_path.as_deref().unwrap();
    rec.members.iter().map(|m| m.id.0).collect()
}

/// The help page's Detach in the Objects on Path Options section takes the object chosen with its
/// Select/Move widget off the path in one undo step and selects it. It is dimmed, and a click does
/// nothing, until one group is selected with an object chosen.
#[test]
fn detach_takes_the_chosen_object_off_the_path() {
    let mut app = reference_setup(&[]);
    let group = objects_on_path(&mut app, 150.0, 0.0);
    let [first, second] = on_path(&app, &group)[..] else { panic!("two objects") };
    let mut panel = Panel::new(app, objects_on_path_options);
    assert!(panel.shows("Detach"));
    let depth = undo_depth(&panel.app());
    assert!(!panel.enabled("Detach"));
    panel.click("Detach");
    assert_eq!(
        {
            let app = panel.app();
            (on_path(&app, &group), undo_depth(&app))
        },
        (vec![first, second], depth),
        "no object chosen: dimmed"
    );
    let other = objects_on_path(&mut panel.app(), 250.0, 0.0);
    panel.app().run("object.objectsOnPath.selectMember", json!({"member": first})).unwrap();
    panel.app().run("select.add", json!({"ids": [other]})).unwrap();
    panel.frame();
    assert!(!panel.enabled("Detach"));
    panel.click("Detach");
    assert_eq!(on_path(&panel.app(), &group), [first, second], "two groups: dimmed");
    panel.app().run("object.objectsOnPath.selectMember", json!({"member": first})).unwrap();
    panel.frame();
    assert!(panel.enabled("Detach"));
    let depth = undo_depth(&panel.app());
    panel.click("Detach");
    assert_eq!(on_path(&panel.app(), &group), [second]);
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    let app = panel.app();
    let sel = &app.session.active().unwrap().selection;
    assert_eq!((sel.objects.iter().map(|i| i.0).collect::<Vec<_>>(), sel.on_path_member), (vec![first], None));
}

/// #3759: with area type selected, the Properties panel's Paragraph section shows Align Top, Align
/// Center, Align Bottom and Justify Vertically; a click sets the alignment on every selected frame
/// in one undo step. Point type shows none; frames with rows or columns and threaded frames turn
/// the buttons off, as the public documentation limits vertical alignment to them.
#[test]
fn vertical_alignment_buttons_align_the_selected_area_type() {
    use vectorcraft_doc::{NodeId, VerticalAlign};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 500, "height": 400})).unwrap();
    let make = |app: &mut VectorcraftApp, x: f64, y: f64| {
        app.run("text.create", json!({"x": x, "y": y, "text": "Panel", "area": {"width": 100, "height": 120}})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (make(&mut app, 10.0, 10.0), make(&mut app, 200.0, 10.0));
    let point = app.run("text.create", json!({"x": 10, "y": 350, "text": "Point"})).unwrap()["id"].as_u64().unwrap();
    let align = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.area.vertical_align,
        k => panic!("{k:?}"),
    };
    app.run("select.set", json!({"ids": [point]})).unwrap();
    assert_eq!(vertical_align::shown(&app), None, "point type: no buttons");
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    assert_eq!(vertical_align::shown(&app), Some(vertical_align::Shown { shared: Some(VerticalAlign::Top), enabled: true }));
    let mut panel = Panel::new(app, type_sections);
    assert!(panel.shows("Paragraph"));
    let undo = undo_depth(&panel.app());
    panel.click("Align Center");
    assert_eq!(
        {
            let app = panel.app();
            (align(&app, a), align(&app, b))
        },
        (VerticalAlign::Center, VerticalAlign::Center)
    );
    assert_eq!(undo_depth(&panel.app()), undo + 1, "one undo step for both frames");
    // Differing alignments show none selected.
    panel.app().run("text.areaOptions", json!({"ids": [b], "verticalAlign": "bottom"})).unwrap();
    assert_eq!(vertical_align::shown(&panel.app()).map(|s| s.shared), Some(None));
    // Columns turn the buttons off, and a click does nothing.
    panel.app().run("text.areaOptions", json!({"ids": [b], "columns": 2})).unwrap();
    panel.frame();
    assert_eq!(vertical_align::shown(&panel.app()).map(|s| s.enabled), Some(false));
    assert!(!panel.enabled("Align Center"));
    let undo = undo_depth(&panel.app());
    panel.click("Align Center");
    assert_eq!(undo_depth(&panel.app()), undo, "turned off: no change");
    assert_eq!(align(&panel.app(), a), VerticalAlign::Center);
    // So does threading: a and c threaded, b left out of the selection.
    let c = make(&mut panel.app(), 10.0, 200.0);
    panel.app().run("select.set", json!({"ids": [a, c]})).unwrap();
    assert_eq!(vertical_align::shown(&panel.app()).map(|s| s.enabled), Some(true));
    panel.app().run("text.thread.create", json!({})).unwrap();
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(vertical_align::shown(&panel.app()).map(|s| s.enabled), Some(false));
}

/// With area type selected, the Paragraph section shows a Dynamic Text checkbox, and Word Gap and
/// Line Gap while Block is on in every selected frame. Point type in the selection shows none;
/// threaded frames turn the checkbox off.
#[test]
fn dynamic_text_rows_follow_the_selected_area_type() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 500, "height": 400})).unwrap();
    let make = |app: &mut VectorcraftApp, x: f64, y: f64| {
        app.run("text.create", json!({"x": x, "y": y, "text": "Panel\ntext", "area": {"width": 100, "height": 120}})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (make(&mut app, 10.0, 10.0), make(&mut app, 200.0, 10.0));
    let point = app.run("text.create", json!({"x": 10, "y": 350, "text": "Point"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, point]})).unwrap();
    assert_eq!(dynamic_text::shown(&app), None, "point type selected too: no rows");
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let off = dynamic_text::Shown { on: Some(false), word_gap: Some(100.0), line_gap: Some(0.0), enabled: true };
    assert_eq!(dynamic_text::shown(&app), Some(off));
    let mut panel = Panel::new(app, type_sections);
    assert!(panel.shows("Dynamic Text") && !panel.shows("Word Gap"));
    panel.app().run("type.dynamicText", json!({"on": true, "lineGap": 2})).unwrap();
    let on = dynamic_text::Shown { on: Some(true), word_gap: Some(100.0), line_gap: Some(2.0), enabled: true };
    assert_eq!(dynamic_text::shown(&panel.app()), Some(on));
    panel.frame();
    assert!(panel.shows("Word Gap") && panel.shows("Line Gap"));
    // Differing gaps and settings show as mixed.
    panel.app().run("type.dynamicText", json!({"ids": [b], "wordGap": 200})).unwrap();
    assert_eq!(dynamic_text::shown(&panel.app()).map(|s| (s.on, s.word_gap, s.line_gap)), Some((Some(true), None, Some(2.0))));
    panel.app().run("type.dynamicText", json!({"ids": [b], "on": false})).unwrap();
    assert_eq!(dynamic_text::shown(&panel.app()).map(|s| (s.on, s.word_gap)), Some((None, None)));
    // A threaded frame turns the checkbox off.
    panel.app().run("text.thread.create", json!({})).unwrap();
    assert_eq!(dynamic_text::shown(&panel.app()).map(|s| (s.on, s.enabled)), Some((Some(false), false)));
}

/// Two area type frames at `x` 10 and 200 with Dynamic Text on, Word Gap 100% and Line Gap 2 pt, in a new document →
/// their ids.
fn dynamic_text_frames(app: &mut VectorcraftApp) -> (u64, u64) {
    app.run("file.new", json!({"width": 500, "height": 400})).unwrap();
    let mut make = |x: f64| {
        let id = app.run("text.create", json!({"x": x, "y": 10, "text": "Panel\ntext", "area": {"width": 100, "height": 120}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.run("type.dynamicText", json!({"ids": [id], "on": true, "lineGap": 2})).unwrap();
        id
    };
    (make(10.0), make(200.0))
}

/// The Word Gap and Line Gap of area type `id` in the active document.
fn block_gaps(app: &VectorcraftApp, id: u64) -> (f64, f64) {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.area.block_gaps(),
        _ => panic!("object {id} is not type"),
    }
}

/// Selects all of the field `name`'s value and types `3+`, leaving it unfinished.
fn type_unfinished(panel: &mut Panel, name: &str) {
    use craft::ui::contract::Role;
    panel.click_role(name, Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("3+");
}

/// A Word Gap or Line Gap typed for one frame and not yet entered is dropped when another frame with the same gap is
/// selected, so it does not reach that frame. With the selection unchanged, the value typed so far is kept.
#[test]
fn dynamic_text_gaps_drop_an_unfinished_value_when_the_selection_changes() {
    use craft::ui::contract::Role;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, b) = dynamic_text_frames(&mut app);
    let mut panel = Panel::new(app, type_sections);
    for (name, gap) in [("Word Gap", 0), ("Line Gap", 1)] {
        let at = |panel: &Panel, id| {
            let gaps = block_gaps(&panel.app(), id);
            [gaps.0, gaps.1][gap]
        };
        let before = (at(&panel, a), at(&panel, b));
        panel.app().run("select.set", json!({"ids": [a]})).unwrap();
        panel.frame();
        type_unfinished(&mut panel, name);
        panel.app().run("select.set", json!({"ids": [b]})).unwrap();
        panel.frame();
        assert_ne!(panel.value_role(name, Role::SPIN_BUTTON).as_deref(), Some("3+"), "{name} drops the value typed for a");
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!((at(&panel, a), at(&panel, b)), (before.0, 1.0), "{name}: a keeps its gap, b takes 1, not 3+1");

        // With the selection unchanged, 3+ then 1 gives 4.
        type_unfinished(&mut panel, name);
        panel.frame();
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(at(&panel, b), 4.0, "{name}: an unchanged selection keeps the typed value");
        panel.app().run("type.dynamicText", json!({"ids": [b], "wordGap": 100, "lineGap": 2})).unwrap();
    }
}

/// The type follows a wheel run over Word Gap or Line Gap before the run ends, and the run is one undo step.
#[test]
fn a_wheel_run_on_a_dynamic_text_gap_shows_in_the_type_as_it_turns() {
    for (name, turned) in [("Word Gap", (120.0, 2.0)), ("Line Gap", (100.0, 4.0))] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let (a, _) = dynamic_text_frames(&mut app);
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let steps = undo_depth(&app);
        let mut panel = Panel::new(app, type_sections);
        panel.wheel_field(name, 2);
        assert_eq!(block_gaps(&panel.app(), a), turned, "{name} shows before the run ends");
        assert_eq!(undo_depth(&panel.app()), steps, "{name}: the run is not over");
        panel.end_wheel();
        assert_eq!(block_gaps(&panel.app(), a), turned, "{name} keeps the value");
        assert_eq!(undo_depth(&panel.app()), steps + 1, "{name} is one undo step");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(block_gaps(&panel.app(), a), (100.0, 2.0), "{name}");
    }
}

/// A step arrow of Word Gap takes no focus, so a click on it leaves a Line Gap typed and not yet entered in its field.
/// Both values stay, each as its own undo step, and Enter in Line Gap adds no third one.
#[test]
fn stepping_word_gap_keeps_a_line_gap_being_typed() {
    use craft::ui::contract::Role;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, _) = dynamic_text_frames(&mut app);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let steps = undo_depth(&app);
    let mut panel = Panel::new(app, type_sections);
    panel.click_role("Line Gap", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("4");
    let shown = |panel: &Panel| {
        let app = panel.app();
        (block_gaps(&app, a), undo_depth(&app))
    };
    assert_eq!(shown(&panel), ((100.0, 4.0), steps), "the typed gap shows");
    panel.click_part("Word Gap", craft::ui::text::NumberField::STEP_UP, Modifiers::NONE);
    let ((word, line), depth) = shown(&panel);
    assert!(word > 100.0, "Word Gap steps up: {word}");
    assert_eq!((line, depth), (4.0, steps + 2), "Line Gap keeps its typed value as a step of its own");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(shown(&panel), ((word, 4.0), steps + 2), "Enter changes nothing more");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(block_gaps(&panel.app(), a), (100.0, 4.0), "Undo takes back Word Gap alone");
    assert!(!panel.app().session.in_interaction(), "no preview is open");
}

/// The gap fields' unfinished value follows the area type frames Dynamic Text changes, not the selected objects: a
/// rectangle added to the selection keeps it, and a frame moved into a selected group drops it.
#[test]
fn dynamic_text_gaps_keep_an_unfinished_value_while_the_frames_stay_the_same() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, b) = dynamic_text_frames(&mut app);
    let square = app.run("shape.rectangle", json!({"x": 10, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, type_sections);
    type_unfinished(&mut panel, "Word Gap");
    panel.app().run("select.set", json!({"ids": [a, square]})).unwrap();
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(block_gaps(&panel.app(), a).0, 4.0, "the same frame keeps the typed value: 3+1");

    // b and a group holding a, selected; a third frame moved into the group while a value is typed.
    let c = {
        let mut app = panel.app();
        app.run("type.dynamicText", json!({"ids": [a], "wordGap": 100})).unwrap();
        let c = app.run("text.create", json!({"x": 10, "y": 150, "text": "Panel\ntext", "area": {"width": 100, "height": 120}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.run("type.dynamicText", json!({"ids": [c], "on": true, "lineGap": 2})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [b, group]})).unwrap();
        c
    };
    panel.frame();
    type_unfinished(&mut panel, "Word Gap");
    let selected = panel.app().session.active().unwrap().selection.objects.clone();
    let group = selected[1].0;
    panel.app().run("layer.move", json!({"id": c, "target": group, "place": "inside"})).unwrap();
    assert_eq!(panel.app().session.active().unwrap().selection.objects, selected, "b and the group stay selected");
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    let gaps = [a, b, c].map(|id| block_gaps(&panel.app(), id).0);
    assert_eq!(gaps, [1.0; 3], "all three frames take 1%, not 3+1");
}

/// A Word Gap typed in one document and not yet entered is dropped when another document whose frame has the same id
/// and the same gap becomes active, and when File › Revert restores the frame.
#[test]
fn dynamic_text_gaps_drop_an_unfinished_value_in_another_document_or_after_revert() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, _) = dynamic_text_frames(&mut app);
    let (other, _) = dynamic_text_frames(&mut app);
    assert_eq!(other, a, "both documents' first frames have the same id");
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, type_sections);
    type_unfinished(&mut panel, "Word Gap");
    panel.app().run("document.activate", json!({"index": 1})).unwrap();
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    let word_gap = |panel: &mut Panel, index: u64| {
        panel.app().run("document.activate", json!({"index": index})).unwrap();
        block_gaps(&panel.app(), a).0
    };
    assert_eq!((word_gap(&mut panel, 0), word_gap(&mut panel, 1)), (100.0, 1.0), "the other document's frame takes 1%, not 3+1");

    // The second document, saved, then changed so that Revert has something to undo.
    let dir = vectorcraft_testkit::TempDir::new("dynamic-text-revert");
    {
        let mut app = panel.app();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("type.dynamicText", json!({"ids": [a], "wordGap": 100})).unwrap();
        app.run("file.saveAs", json!({"path": dir.join("Dynamic Text.vectorcraft")})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 300, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
    }
    panel.frame();
    type_unfinished(&mut panel, "Word Gap");
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(block_gaps(&panel.app(), a).0, 1.0, "Revert drops the unfinished value");
}

/// A Word Gap typed and not yet entered is dropped when Undo takes its frame away and a new frame with the same gap
/// takes the undone frame's id.
#[test]
fn dynamic_text_gaps_drop_an_unfinished_value_when_a_new_frame_takes_an_undone_frames_id() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (_, b) = dynamic_text_frames(&mut app);
    app.run("select.set", json!({"ids": [b]})).unwrap();
    let mut panel = Panel::new(app, type_sections);
    type_unfinished(&mut panel, "Word Gap");
    let again = {
        let mut app = panel.app();
        // Undo Dynamic Text, then the frame itself.
        app.run("edit.undo", json!({})).unwrap();
        app.run("edit.undo", json!({})).unwrap();
        let id = app.run("text.create", json!({"x": 200, "y": 10, "text": "Panel\ntext", "area": {"width": 100, "height": 120}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.run("type.dynamicText", json!({"ids": [id], "on": true, "lineGap": 2})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        id
    };
    assert_eq!(again, b, "the new frame takes the undone frame's id");
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(block_gaps(&panel.app(), again).0, 1.0, "the new frame takes 1%, not 3+1");
}

/// A Word Gap typed for a duplicated frame in a preview and not yet entered is dropped when canceling the preview
/// takes the copy away and a new copy with the same gap takes its id.
#[test]
fn dynamic_text_gaps_drop_an_unfinished_value_when_a_new_frame_takes_a_canceled_previews_frame_id() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (_, b) = dynamic_text_frames(&mut app);
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.begin_interaction("Duplicate").unwrap();
    app.session.preview("edit.duplicate", &json!({})).unwrap();
    let copy = app.session.active().unwrap().selection.objects.clone();
    assert!(copy.len() == 1 && copy[0].0 != b, "the preview selects the copy");
    let mut panel = Panel::new(app, type_sections);
    type_unfinished(&mut panel, "Word Gap");
    {
        let mut app = panel.app();
        let rollbacks = app.session.active().unwrap().rollbacks;
        app.session.cancel_interaction().unwrap();
        assert!(app.session.active().unwrap().rollbacks > rollbacks, "canceling the preview advances the rollback count");
        app.run("edit.duplicate", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().selection.objects, copy, "the new copy takes the canceled copy's id");
    }
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(block_gaps(&panel.app(), copy[0].0).0, 1.0, "the new copy takes 1%, not 3+1");
}

/// A document with a graph of `kind` and three series, selected → the graph's id.
fn graph_doc(app: &mut VectorcraftApp, kind: &str, x: f64) -> u64 {
    if app.session.active().is_none() {
        app.run("file.new", json!({"width": 800, "height": 400})).unwrap();
    }
    let csv = ",a,b,c\nQ1,1,2,3\nQ2,3,4,5";
    app.run("graph.create", json!({"type": kind, "x": x, "y": 0, "width": 200, "height": 150, "csv": csv})).unwrap()["id"].as_u64().unwrap()
}

/// The ids of graph `graph`'s series groups, in series order.
fn series_groups(app: &VectorcraftApp, graph: u64) -> Vec<u64> {
    let st = app.session.active().unwrap();
    let mut groups: Vec<(u32, u64)> = st
        .doc
        .node(vectorcraft_doc::NodeId(graph))
        .and_then(vectorcraft_doc::Node::children)
        .into_iter()
        .flatten()
        .filter_map(|c| c.extras().series_index.map(|i| (i, c.id.0)))
        .collect();
    groups.sort_unstable();
    groups.into_iter().map(|(_, id)| id).collect()
}

/// Column… shows when every series it would change draws columns or bars, Marker… when every one
/// draws lines, scatter points or radar lines: series picked with Group Selection count on their
/// own, and a combined graph selected whole shows neither.
#[test]
fn the_graph_sections_column_and_marker_follow_the_series_they_would_change() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let g = graph_doc(&mut app, "column", 0.0);
    app.run("graph.setType", json!({"seriesIndexes": [1], "type": "line"})).unwrap();
    app.run("select.set", json!({"ids": [g]})).unwrap();
    assert_eq!(graph::shown(&app), Some(graph::Shown { column: false, marker: false }), "column and line series");
    let groups = series_groups(&app, g);
    assert_eq!(groups.len(), 3, "{groups:?}");
    app.run("select.set", json!({"ids": [groups[1]]})).unwrap();
    assert_eq!(graph::shown(&app), Some(graph::Shown { column: false, marker: true }), "the line series");
    app.run("select.set", json!({"ids": [groups[0], groups[2]]})).unwrap();
    assert_eq!(graph::shown(&app), Some(graph::Shown { column: true, marker: false }), "the column series");
    app.run("select.set", json!({"ids": [groups[0], groups[1]]})).unwrap();
    assert_eq!(graph::shown(&app), Some(graph::Shown { column: false, marker: false }), "one of each");
    for (kind, shown) in [
        ("line", (false, true)),
        ("scatter", (false, true)),
        ("radar", (false, true)),
        ("bar", (true, false)),
        ("pie", (false, false)),
        ("area", (false, false)),
    ] {
        let id = graph_doc(&mut app, kind, 300.0);
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(graph::shown(&app).map(|s| (s.column, s.marker)), Some(shown), "{kind}");
        app.run("edit.clear", json!({})).unwrap();
    }
    // A graph whose data was cleared has no series for Column… or Marker… to change.
    for kind in ["column", "line"] {
        let id = graph_doc(&mut app, kind, 300.0);
        app.run("graph.setData", json!({"id": id, "series": [], "categories": [], "rows": []})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(graph::shown(&app), Some(graph::Shown { column: false, marker: false }), "an empty {kind} graph");
        app.run("edit.clear", json!({})).unwrap();
    }
}

/// The Graph section shows only while everything selected is one graph or lies in it.
#[test]
fn the_graph_section_needs_one_graph_selected() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let a = graph_doc(&mut app, "column", 0.0);
    let b = graph_doc(&mut app, "column", 300.0);
    let rect = app.run("shape.rectangle", json!({"x": 600, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let mut panel = Panel::new(app, show);
    for (ids, what) in [(vec![rect], "a rectangle"), (vec![a, rect], "a graph and a rectangle"), (vec![a, b], "two graphs")] {
        panel.app().run("select.set", json!({ "ids": ids })).unwrap();
        panel.frame();
        assert_eq!(graph::shown(&panel.app()), None, "{what}");
        assert!(!panel.shows("Graph Type…"), "{what}");
    }
    let groups = series_groups(&panel.app(), a);
    panel.app().run("select.set", json!({"ids": [groups[0], groups[1]]})).unwrap();
    assert!(graph::shown(&panel.app()).is_some(), "two series of one graph");
    let other = series_groups(&panel.app(), b)[0];
    panel.app().run("select.set", json!({"ids": [groups[0], other]})).unwrap();
    assert_eq!(graph::shown(&panel.app()), None, "series of two graphs");
}

/// With the Type tool, the Character section's font style shows the style of the first selected
/// character (or of the character before the caret), not the text object's first run; with the
/// Selection tool, the first run's (#8189).
#[test]
fn character_section_shows_the_type_tool_selections_style() {
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, two_axis_font};
    vectorcraft_text::FontDb::global().add_font(two_axis_font().unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    // Regular 0..8, Bold 8..13, Condensed 13..22.
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Regular Bold Condensed", "font": TWO_AXIS_FAMILY})).unwrap()["id"].clone();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 8, "end": 13, "style": "Bold"})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 13, "end": 22, "style": "Condensed"})).unwrap();
    let mut panel = Panel::new(app, type_sections);
    // The style the Style picker shows.
    let shown = |panel: &mut Panel| {
        panel.frame();
        panel.value("Style")
    };
    for (start, end, want) in [(8, 12, "Bold"), (13, 22, "Condensed"), (0, 7, "Regular"), (15, 15, "Condensed"), (13, 13, "Bold")] {
        panel.app().session.set_tool_option("select", &json!({"start": start, "end": end}));
        assert_eq!(crate::panels::character::text_editing(&panel.app()).map(|(_, a, b)| (a, b)), Some((start, end)));
        assert_eq!(shown(&mut panel).as_deref(), Some(want), "{start}..{end}");
    }
    panel.app().session.select_tool("selection", Default::default()).unwrap();
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(crate::panels::character::text_editing(&panel.app()), None);
    assert_eq!(shown(&mut panel).as_deref(), Some("Regular"), "the Selection tool shows the first run's style");
}

/// With type selected, Quick Actions offers Create Outlines, Retype and Find and Replace… (G12): Create Outlines
/// outlines the type in one undo step, Find and Replace… opens its dialog and Retype shows the Retype panel, leaving it
/// shown when clicked again. A path offers Offset Path and Simplify instead of Create Outlines.
#[test]
fn type_quick_actions_show_text_commands_and_create_outlines() {
    use craft::text::ui::find::FindReplaceDialog;
    let mut app = new_app();
    let t = app.run("text.create", json!({"x": 50, "y": 200, "text": "Hello"})).unwrap()["id"].clone();
    let mut panel = Panel::new(app, show);
    for name in ["Create Outlines", "Retype", "Find and Replace…", "Arrange: Bring to Front", "Lock"] {
        assert!(panel.shows(name), "type shows {name}");
    }
    assert!(!panel.shows("Offset Path") && !panel.shows("Simplify"), "no Offset Path or Simplify for type alone");
    let undo = undo_depth(&panel.app());
    panel.click("Create Outlines");
    assert_eq!(undo_depth(&panel.app()), undo + 1, "one undo step");
    {
        let app = panel.app();
        let st = app.session.doc().unwrap();
        assert!(!st.selection.objects.is_empty(), "the outlines are selected");
        for id in &st.selection.objects {
            assert!(!matches!(st.doc.node(*id).unwrap().kind, NodeKind::Text(_)), "outlined, not type");
        }
    }
    panel.app().run("edit.undo", json!({})).unwrap();
    {
        let app = panel.app();
        let node = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(t.as_u64().unwrap())).cloned().unwrap();
        assert!(matches!(node.kind, NodeKind::Text(_)), "undo brings the type back");
    }
    let r = rect(&mut panel.app(), 20.0, 20.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [r]})).unwrap();
    panel.frame();
    assert!(panel.shows("Offset Path") && panel.shows("Simplify"), "a path shows Offset Path and Simplify");
    assert!(!panel.shows("Create Outlines"), "a path shows no Create Outlines");
    panel.app().run("select.set", json!({"ids": [t]})).unwrap();
    let ctx = panel.ctx().clone();
    panel.app().ui_ctx = Some(ctx);
    panel.frame();
    panel.click("Find and Replace…");
    let open = panel.app().dialogs().expect("a window").with(|host| host.get::<FindReplaceDialog>().is_some());
    assert!(open, "Find and Replace… opens its dialog");
    let retype = crate::panels::retype::ID;
    assert!(!crate::panel_docking::visible(&panel.app(), retype), "Retype starts hidden");
    panel.click("Retype");
    assert!(crate::panel_docking::visible(&panel.app(), retype), "Retype shows the Retype panel");
    panel.click("Retype");
    assert!(crate::panel_docking::visible(&panel.app(), retype), "a second click leaves it shown");
}

/// Retype can identify outlined paths and placed raster images; opening its panel is no artwork edit.
/// Two complete app fixtures include image placement and the panel-opening command frames.
#[test]
fn retype_quick_action_follows_supported_outline_and_image_selections() {
    for raster in [false, true] {
        let mut app = new_app();
        if raster {
            let pixels = craft_image_codecs::Image::from_raw(
                8,
                8,
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U8,
                vec![0; 8 * 8 * 4],
            )
            .unwrap();
            let png = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
            app.run("file.place", json!({"name": "letters.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
        } else {
            app.run("path.create", json!({"d": "M50 50 L70 50 L70 100 L50 100 Z"})).unwrap();
        }
        let mut panel = Panel::new(app, show);
        assert!(crate::menus::enabled(&panel.app(), "type.retype"), "the registered Retype command accepts this selection");
        assert!(panel.shows("Retype"), "Properties offers Retype for raster={raster}");
        let (before, selected, undo) = {
            let app = panel.app();
            let st = app.session.doc().unwrap();
            (st.doc.clone(), st.selection.clone(), undo_depth(&app))
        };
        panel.click("Retype");
        assert!(crate::panel_docking::visible(&panel.app(), crate::panels::retype::ID), "the real Quick Action opens Retype");
        {
            let app = panel.app();
            let st = app.session.doc().unwrap();
            assert_eq!(st.doc, before, "opening Retype preserves the artwork");
            assert_eq!(st.selection, selected, "opening Retype preserves the selection");
            assert_eq!(undo_depth(&app), undo, "opening Retype adds no undo step");
        }
        panel.app().run("select.none", json!({})).unwrap();
        panel.frame();
        assert!(!panel.shows("Retype"), "clearing the selection removes the contextual action");
    }
}

#[test]
fn canceled_property_corner_kind_keeps_the_selected_anchors_and_undo() {
    use craft::ui::contract::Role;
    use craft_geom::shapes::CornerKind;
    use vectorcraft_doc::{LiveCorners, NodeId};

    let mut app = new_app();
    let id = app.run("shape.star", json!({"cx": 200, "cy": 150, "radius1": 80, "radius2": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    panel.type_into("Corner Radius", "6");
    let original = panel.app().session.active().unwrap().doc.clone();
    let original_corners = LiveCorners::of(original.node(NodeId(id)).unwrap()).unwrap();
    assert_eq!(original_corners.radius(2), 6.0);
    assert_eq!(original_corners.kind(2), CornerKind::Round);
    let undo = undo_depth(&panel.app());

    panel.click_role("Corner", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    assert!(panel.app().session.active().unwrap().doc == original, "highlighting a kind leaves the star as it was");
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(panel.app().session.active().unwrap().doc == original);
    assert_eq!(undo_depth(&panel.app()), undo);

    panel.click_role("Corner", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    {
        let app = panel.app();
        let doc = &app.session.active().unwrap().doc;
        let corners = LiveCorners::of(doc.node(NodeId(id)).unwrap()).unwrap();
        assert_eq!(corners.kind(2), CornerKind::ALL[1]);
        for corner in [0, 1, 3, 4, 5, 6, 7, 8, 9] {
            assert_eq!(corners.kind(corner), original_corners.kind(corner));
        }
        assert_eq!(corners.radius(2), 6.0);
        assert_eq!(undo_depth(&app), undo + 1);
    }
    panel.app().run("edit.undo", json!({})).unwrap();
    assert!(panel.app().session.active().unwrap().doc == original);
}

#[test]
fn select_by_path_properties_edits_the_saved_dialog_option() {
    use vectorcraft_tools::select_by_path::{ID, IGNORE_FILL_AREAS};

    let mut app = new_app();
    app.select_tool(ID);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Ignore Fill Areas") && panel.shows("Tool Options…"));
    assert_eq!(panel.app().session.tool_options_of(ID)[IGNORE_FILL_AREAS], json!(false));
    panel.click("Ignore Fill Areas");
    assert_eq!(panel.app().session.tool_options_of(ID)[IGNORE_FILL_AREAS], json!(true));
    panel.app().select_tool("selection");
    panel.frame();
    assert!(!panel.shows("Ignore Fill Areas"));
    panel.app().select_tool(ID);
    panel.frame();
    assert!(panel.shows("Ignore Fill Areas"));
    assert_eq!(panel.app().session.tool_options_of(ID)[IGNORE_FILL_AREAS], json!(true));
}

#[test]
fn scallop_tool_options_show_in_properties_with_nothing_selected() {
    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Width") && panel.shows("Complexity") && panel.shows("Tool Options…"));
    let height = panel.app().session.tool_options_of("scallop")["height"].clone();
    panel.type_into("Width", "80");
    panel.type_into("Complexity", "7");
    panel.type_into("Intensity", "30");
    let opts = panel.app().session.tool_options_of("scallop");
    assert_eq!(opts["width"].as_f64(), Some(80.0), "{opts}");
    assert_eq!(opts["complexity"].as_f64(), Some(7.0), "{opts}");
    assert!((opts["intensity"].as_f64().unwrap() - 0.3).abs() < 1e-9, "the percentage is kept as a fraction: {opts}");
    assert_eq!(opts["height"], height, "only the field entered changes");
    panel.type_into("Height", "65");
    let opts = panel.app().session.tool_options_of("scallop");
    assert_eq!(opts["height"].as_f64(), Some(65.0), "{opts}");
    assert_eq!(opts["width"].as_f64(), Some(80.0), "committing Height preserves Width");
    // The Global Brush Dimensions are shared, so another Liquify tool brushes at the new width.
    assert_eq!(panel.app().session.tool_options_of("bloat")["width"].as_f64(), Some(80.0));
    // A value typed and canceled with Escape sets nothing.
    panel.focus("Width");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("120");
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["width"].as_f64(), Some(80.0), "Escape keeps the width");
    // Pen pressure sets the intensity of each dab, so the field is dimmed, as in the dialog.
    assert!(panel.enabled("Intensity"));
    panel.app().run("tool.setOption", json!({"key": "usePressure", "value": true})).unwrap();
    panel.frame();
    assert!(!panel.enabled("Intensity"), "Use Pressure Pen dims Intensity");
}

#[test]
fn liquify_intensity_relative_edits_start_at_the_displayed_percentage() {
    use craft::ui::contract::Role;

    let mut app = new_app();
    app.select_tool("scallop");
    app.run("tool.setOption", json!({"key": "intensity", "value": 0.125})).unwrap();
    let mut panel = Panel::new(app, show);
    assert_eq!(panel.value_role("Intensity", Role::SPIN_BUTTON).as_deref(), Some("13%"), "12.5% displays as 13%");
    panel.type_into("Intensity", "+1");
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.14));
    panel.app().run("tool.setOption", json!({"key": "intensity", "value": 0.125})).unwrap();
    panel.type_into("Intensity", "+0");
    assert_eq!(
        panel.app().session.tool_options_of("scallop")["intensity"].as_f64(),
        Some(0.125),
        "a result equal to the shown value keeps the option"
    );
}

#[test]
fn liquify_width_scrub_changes_the_brush_only_on_commit() {
    use craft::ui::contract::Role;
    use craft::ui::runtime::env::{ScrubDrags, with_env};

    fn show_scrub(app: &mut VectorcraftApp, ui: &mut Ui) {
        with_env(
            ui,
            |env| {
                env.values.set(ScrubDrags::LabelOnly);
            },
            |ui| show(app, ui),
        );
    }

    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show_scrub);
    let width = |app: &VectorcraftApp| app.session.tool_options_of("scallop")["width"].as_f64().unwrap();
    let before = width(&panel.app());
    let movement = egui::vec2(30.0, 0.0);

    panel.drag_hold_role("Width", Role::LABEL, movement);
    assert_eq!(width(&panel.app()), before, "a scrub in progress leaves the brush width alone");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!(width(&panel.app()), before, "Escape cancels the scrub");

    panel.drag_hold_role("Width", Role::LABEL, movement);
    assert_eq!(width(&panel.app()), before);
    panel.release();
    assert!(width(&panel.app()) > before, "releasing the scrub commits the new width");
}

#[test]
fn a_liquify_value_typed_for_one_tool_is_dropped_when_another_becomes_active() {
    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    let before = panel.app().session.tool_options_of("crystallize")["complexity"].clone();
    let scallop_before = panel.app().session.tool_options_of("scallop")["complexity"].clone();
    panel.focus("Complexity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("9");
    panel.app().select_tool("crystallize");
    panel.frame();
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("crystallize")["complexity"], before, "Scallop's draft is not set on Crystallize");
    assert_eq!(panel.app().session.tool_options_of("scallop")["complexity"], scallop_before, "switching tools does not set the draft on Scallop");
}

#[test]
fn a_liquify_width_draft_is_dropped_when_document_units_change() {
    let mut app = new_app();
    app.select_tool("scallop");
    app.session.prefs.numbers_without_units_are_points = false;
    app.run("document.setUnits", json!({"units": "Inches"})).unwrap();
    let mut panel = Panel::new(app, show);
    let before = panel.app().session.tool_options_of("scallop")["width"].clone();
    panel.focus("Width");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("2");
    panel.app().run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    panel.frame();
    panel.frame();
    commit_tool_draft(&mut panel.app());
    assert_eq!(panel.app().session.tool_options_of("scallop")["width"], before, "a canvas press uses the saved width after changing units");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["width"], before, "changing units preserves the saved width");
}

#[test]
fn a_liquify_width_draft_is_dropped_when_unitless_numbers_preference_changes() {
    let mut app = new_app();
    app.select_tool("scallop");
    app.session.prefs.numbers_without_units_are_points = false;
    // The preference changes what a bare number means in a picas document.
    app.run("document.setUnits", json!({"units": "Picas"})).unwrap();
    let mut panel = Panel::new(app, show);
    let before = panel.app().session.tool_options_of("scallop")["width"].clone();
    panel.focus("Width");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("2");
    panel.app().session.prefs.numbers_without_units_are_points = true;
    panel.frame();
    panel.frame();
    commit_tool_draft(&mut panel.app());
    assert_eq!(panel.app().session.tool_options_of("scallop")["width"], before, "a canvas press uses the saved width after changing the preference");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["width"], before, "changing the preference preserves the saved width");
}

#[test]
fn a_liquify_intensity_draft_is_dropped_when_use_pressure_pen_is_enabled() {
    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    let before = panel.app().session.tool_options_of("scallop")["intensity"].clone();
    panel.focus("Intensity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("73");
    panel.app().run("tool.setOption", json!({"key": "usePressure", "value": true})).unwrap();
    panel.frame();
    panel.frame();
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"], before, "enabling pressure preserves the saved intensity");
    assert!(!panel.enabled("Intensity"), "Use Pressure Pen disables Intensity");
    panel.app().run("tool.setOption", json!({"key": "usePressure", "value": false})).unwrap();
    panel.frame();
    panel.focus("Intensity");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"], before, "the draft does not come back with the field");
}

/// A canvas press sets the Tool Options value being typed, unless what the field edits has changed or its section is
/// no longer drawn.
#[test]
fn a_canvas_press_sets_a_liquify_draft_only_while_its_field_stands() {
    let typed = |field: &str| {
        let mut app = new_app();
        app.select_tool("scallop");
        let mut panel = Panel::new(app, show);
        panel.focus(field);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("73");
        panel
    };
    let option = |panel: &Panel, key: &str| panel.app().session.tool_options_of("scallop")[key].as_f64();
    let intensity = |panel: &Panel| option(panel, "intensity");
    let before = Some(0.5);

    let panel = typed("Intensity");
    assert_eq!(intensity(&panel), before, "typing alone sets nothing");
    commit_tool_draft(&mut panel.app());
    assert_eq!(intensity(&panel), Some(0.73));

    let panel = typed("Intensity");
    panel.app().run("file.new", json!({"width": 400, "height": 300})).unwrap();
    commit_tool_draft(&mut panel.app());
    assert_eq!(intensity(&panel), before, "a press before the panel is redrawn sets nothing in the new document");

    let mut panel = typed("Intensity");
    panel.app().run("file.new", json!({"width": 400, "height": 300})).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.enabled("Intensity"), "Intensity is still available in the new document");
    commit_tool_draft(&mut panel.app());
    assert_eq!(intensity(&panel), before, "switching documents drops the draft");

    let panel = typed("Width");
    let width_before = option(&panel, "width");
    panel.app().select_tool("crystallize");
    commit_tool_draft(&mut panel.app());
    assert_eq!(option(&panel, "width"), width_before, "a press after a tool switch, before the panel is redrawn, sets nothing");

    let panel = typed("Width");
    panel.app().run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    commit_tool_draft(&mut panel.app());
    assert_eq!(option(&panel, "width"), width_before, "a press after a unit change, before the panel is redrawn, sets nothing");

    let panel = typed("Width");
    let bare_points = panel.app().session.prefs.numbers_without_units_are_points;
    panel.app().session.prefs.numbers_without_units_are_points = !bare_points;
    commit_tool_draft(&mut panel.app());
    assert_eq!(option(&panel, "width"), width_before, "a press after the unitless numbers preference changes sets nothing");

    let panel = typed("Intensity");
    panel.app().run("tool.setOption", json!({"key": "usePressure", "value": true})).unwrap();
    commit_tool_draft(&mut panel.app());
    assert_eq!(intensity(&panel), before, "Use Pressure Pen dims the field, which drops the draft");

    let mut panel = typed("Width");
    panel.app().run("tool.setOption", json!({"key": "usePressure", "value": true})).unwrap();
    panel.frame();
    commit_tool_draft(&mut panel.app());
    assert_eq!(option(&panel, "width"), Some(73.0), "Use Pressure Pen leaves a Width being typed");

    let mut panel = typed("Intensity");
    // 30.4% shows as 30%. Clearing the field puts 30 back, which is no edit of the stored value.
    panel.app().run("tool.setOption", json!({"key": "intensity", "value": 0.304})).unwrap();
    panel.key(Key::Escape, Modifiers::NONE);
    panel.focus("Intensity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("70");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.key(Key::Backspace, Modifiers::NONE);
    panel.frame();
    commit_tool_draft(&mut panel.app());
    assert_eq!(intensity(&panel), Some(0.304), "a cleared field leaves the stored value");

    let mut panel = typed("Intensity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("abc");
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    commit_tool_draft(&mut panel.app());
    assert_eq!(intensity(&panel), before, "text the field refuses leaves the stored value");

    let panel = typed("Intensity");
    // The pass that drew the section ends, then one that did not.
    drop_unshown_tool_draft(&mut panel.app());
    drop_unshown_tool_draft(&mut panel.app());
    commit_tool_draft(&mut panel.app());
    assert_eq!(intensity(&panel), before, "a section no longer drawn leaves no draft");
}

#[test]
fn liquify_length_drafts_accept_pixels_and_split_picas() {
    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    for (label, key, text, points) in [("Width", "width", "12px", 12.0), ("Height", "height", "2p6", 30.0)] {
        panel.focus(label);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(text);
        commit_tool_draft(&mut panel.app());
        assert_eq!(panel.app().session.tool_options_of("scallop")[key].as_f64(), Some(points), "{text}");
    }
}

#[test]
fn localized_liquify_multiplication_waits_for_commit() {
    use craft::host::{AppInfo, Host};
    use craft::i18n::{Format, I18n};
    use std::sync::Arc;

    let format = Format::from_tag("ar-EG");
    assert_eq!(format.separators().0, '٫');
    let (i18n, problems) = I18n::from_owned([("ar".into(), String::new(), "@id\ttest.label\tاختبار\n".into())], &["ar"]);
    assert!(problems.is_empty(), "{problems:?}");
    i18n.set_format(format);
    let mut app = new_app();
    app.session.prefs.interface_language = "en".into();
    app.host = Arc::new(Host::builder(AppInfo { id: "test", name: "Test", version: "0" }).i18n(Arc::new(i18n)).build());
    app.select_tool("scallop");
    app.run("tool.setOption", json!({"key": "intensity", "value": 0.304})).unwrap();
    let mut panel = Panel::new(app, |app, ui| {
        assert_eq!(craft::ui::runtime::env::Env::of(ui).format().separators().0, '٫');
        show(app, ui);
    });
    panel.focus("Intensity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("60");
    panel.type_text("x٫5");
    panel.frame();
    commit_tool_draft(&mut panel.app());
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.304));
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.30));

    panel.focus("Intensity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("٩٠٫٦%");
    commit_tool_draft(&mut panel.app());
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.91), "a localized literal applies before the press");
}

#[test]
fn a_pending_liquify_draft_does_not_overwrite_a_newer_option() {
    for redraw in [false, true] {
        let mut app = new_app();
        app.select_tool("scallop");
        let mut panel = Panel::new(app, show);
        panel.focus("Intensity");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("73");
        panel.app().run("tool.setOption", json!({"key": "intensity", "value": 0.2})).unwrap();
        if redraw {
            panel.frame();
        }
        commit_tool_draft(&mut panel.app());
        assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.2), "redraw: {redraw}");

        panel.focus("Intensity");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("73");
        assert!(panel.app().run("tool.setOption", json!({"key": "intensity", "value": "bad"})).is_err());
        commit_tool_draft(&mut panel.app());
        assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.73), "a failed update leaves the edit current");
    }
}

#[test]
fn typed_liquify_intensity_is_dropped_when_the_saved_fraction_changes_under_the_same_percentage() {
    let mut app = new_app();
    app.select_tool("scallop");
    app.run("tool.setOption", json!({"key": "intensity", "value": 0.304})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.focus("Intensity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("73");
    panel.app().run("tool.setOption", json!({"key": "intensity", "value": 0.301})).unwrap();
    panel.frame();
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.301), "the newer saved value stays");
}

#[test]
fn a_liquify_draft_uses_only_the_current_plain_number_before_canvas_press() {
    for (tool, label, key, expected) in [
        ("scallop", "Width", "width", 12.0),
        ("scallop", "Height", "height", 12.0),
        ("scallop", "Intensity", "intensity", 0.12),
        ("twirl", "Twirl Rate", "rate", 12.0),
        ("scallop", "Complexity", "complexity", 12.0),
    ] {
        for (suffix, restore) in [("+1", false), ("x", false), ("", false), ("+1", true)] {
            let mut app = new_app();
            app.select_tool(tool);
            let before = app.session.tool_options_of(tool)[key].as_f64();
            let mut panel = Panel::new(app, show);
            panel.focus(label);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("12");
            if !suffix.is_empty() {
                panel.type_text(suffix);
            }
            if restore {
                // Re-enter the last reported value. It can be coalesced with the original numeric update.
                panel.key(Key::A, Modifiers::COMMAND);
                panel.type_text("12");
            }
            panel.frame();
            commit_tool_draft(&mut panel.app());
            let wanted = if suffix.is_empty() || restore { Some(expected) } else { before };
            assert_eq!(panel.app().session.tool_options_of(tool)[key].as_f64(), wanted, "{label} with suffix {suffix:?}, restored: {restore}");
            if suffix == "+1" && !restore {
                panel.key(Key::Enter, Modifiers::NONE);
                let expression = if key == "intensity" { 0.13 } else { 13.0 };
                assert_eq!(panel.app().session.tool_options_of(tool)[key].as_f64(), Some(expression), "{label} commits the expression");
            }
        }
    }
}

/// A focused field retains its press-ready number while clipped, including when the caret moves. Input that may
/// edit the clipped text clears the value that a canvas press can use.
#[test]
fn a_liquify_draft_scrolled_out_of_view_keeps_its_plain_number() {
    enum Input {
        Text(&'static str),
        Key(Key),
        Undo,
        SelectAllAndType(&'static str),
        Paste,
        Cut,
        ImeCommit,
    }
    let cases = [
        (None, Some(0.73)),
        (Some(Input::Key(Key::ArrowLeft)), Some(0.73)),
        (Some(Input::Key(Key::F13)), Some(0.73)),
        (Some(Input::Undo), None),
        (Some(Input::Text("+1")), None),
        (Some(Input::Text("x")), None),
        (Some(Input::Text("0")), None),
        (Some(Input::Key(Key::Backspace)), None),
        (Some(Input::SelectAllAndType("1+1")), None),
        (Some(Input::Paste), None),
        (Some(Input::Cut), None),
        (Some(Input::ImeCommit), None),
    ];
    for (more, expected) in cases {
        let mut app = new_app();
        app.select_tool("scallop");
        let before = app.session.tool_options_of("scallop")["intensity"].as_f64();
        let clipped = std::rc::Rc::new(std::cell::Cell::new(false));
        let clip = std::rc::Rc::clone(&clipped);
        let mut panel = Panel::showing(app, move |app, ui| {
            if clip.get() {
                ui.set_clip_rect(egui::Rect::NOTHING);
            }
            show(app, ui);
        });
        panel.focus("Intensity");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("73");
        clipped.set(true);
        panel.frame();
        let expression = matches!(more, Some(Input::Paste | Input::ImeCommit));
        let what = match more {
            None => "nothing".to_owned(),
            Some(Input::Text(text)) => {
                panel.type_text(text);
                format!("{text:?} typed")
            }
            Some(Input::Key(key)) => {
                panel.key(key, Modifiers::NONE);
                format!("{key:?} pressed")
            }
            Some(Input::Undo) => {
                panel.key(Key::Z, Modifiers::COMMAND);
                "undo".to_owned()
            }
            Some(Input::SelectAllAndType(text)) => {
                panel.key(Key::A, Modifiers::COMMAND);
                panel.type_text(text);
                format!("{text:?} typed over the text")
            }
            Some(Input::Paste) => {
                panel.key(Key::A, Modifiers::COMMAND);
                panel.frame_with(vec![Event::Paste("40+2".into())]);
                "paste".to_owned()
            }
            Some(Input::Cut) => {
                panel.key(Key::A, Modifiers::COMMAND);
                panel.frame_with(vec![Event::Cut]);
                "cut".to_owned()
            }
            Some(Input::ImeCommit) => {
                panel.key(Key::A, Modifiers::COMMAND);
                panel.frame_with(vec![Event::Ime(egui::ImeEvent::Commit("40+2".into()))]);
                "IME commit".to_owned()
            }
        };
        panel.frame();
        commit_tool_draft(&mut panel.app());
        let wanted = expected.or(before);
        assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), wanted, "out of view: {what}");
        if expression {
            panel.key(Key::Enter, Modifiers::NONE);
            assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.42), "committed after {what}");
        }
    }
}

#[test]
fn canvas_press_uses_explicit_intensity_even_when_the_display_is_unchanged() {
    for (clear, expected) in [(false, 0.3), (true, 0.304)] {
        let mut app = new_app();
        app.select_tool("scallop");
        app.run("tool.setOption", json!({"key": "intensity", "value": 0.304})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.focus("Intensity");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("30");
        if clear {
            panel.key(Key::A, Modifiers::COMMAND);
            panel.key(Key::Backspace, Modifiers::NONE);
        }
        panel.frame();
        commit_tool_draft(&mut panel.app());
        assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(expected), "cleared: {clear}");
    }
}

#[test]
fn a_pending_liquify_draft_requires_a_visible_tool_options_section() {
    for change in ["close", "tab", "minimize", "presentation", "art", "guide", "slice", "failed close"] {
        let mut app = new_app();
        let id = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
        let guide = app.run("guide.add", json!({"vertical": true, "pos": 30})).unwrap()["index"].clone();
        let slice = app.run("object.slice.create", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
        app.run("select.none", json!({})).unwrap();
        app.run("window.panel.activate", json!({"panel": "properties"})).unwrap();
        app.select_tool("scallop");
        let mut panel = Panel::new(app, show);
        panel.focus("Intensity");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("73");
        drop_unshown_tool_draft(&mut panel.app());

        let (command, params) = match change {
            "close" => ("window.panel.close", json!({"panel": "properties"})),
            "tab" => ("window.panel.activate", json!({"panel": "layers"})),
            "minimize" => ("window.panel.collapse", json!({"panel": "properties", "collapsed": true})),
            "presentation" => ("view.presentation", json!({})),
            "art" => ("select.set", json!({"ids": [id]})),
            "guide" => ("guide.select", json!({"indexes": [guide]})),
            "slice" => ("object.slice.select", json!({"slices": [slice]})),
            "failed close" => ("window.panel.close", json!({"panel": "missing"})),
            _ => panic!("unknown visibility change {change}"),
        };
        assert_eq!(panel.app().run(command, params).is_ok(), change != "failed close", "{change}");
        // The canvas handles the press before another Properties pass can clear the draft.
        commit_tool_draft(&mut panel.app());
        let expected = if change == "failed close" { 0.73 } else { 0.5 };
        assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(expected), "{change}");
    }
}

#[test]
fn liquify_intensity_entered_is_compared_with_the_stored_fraction() {
    let mut app = new_app();
    app.select_tool("scallop");
    // 30.4% shows as 30%; entering 30 still sets 30%.
    app.run("tool.setOption", json!({"key": "intensity", "value": 0.304})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.type_into("Intensity", "30");
    let intensity = panel.app().session.tool_options_of("scallop")["intensity"].as_f64().unwrap();
    assert!((intensity - 0.3).abs() < 1e-9, "{intensity}");
}

#[test]
fn liquify_intensity_entered_rounds_to_a_whole_percentage() {
    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    for (typed, stored) in [("31.4", 0.31), ("31.6", 0.32)] {
        panel.type_into("Intensity", &crate::tests::regional_text(typed));
        let intensity = panel.app().session.tool_options_of("scallop")["intensity"].as_f64().unwrap();
        assert!((intensity - stored).abs() < 1e-9, "{typed}: {intensity}");
    }
}

#[test]
fn liquify_intensity_alt_wheel_steps_by_one_whole_percentage_point() {
    use craft::ui::contract::Role;

    let mut app = new_app();
    app.select_tool("scallop");
    app.run("tool.setOption", json!({"key": "intensity", "value": 0.5})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click_role("Intensity", Role::SPIN_BUTTON);
    assert!(panel.focused_role("Intensity", Role::SPIN_BUTTON));
    let at = panel.rect_role("Intensity", Role::SPIN_BUTTON).center();
    let mut notch = craft::ui::testing::pointer::wheel_lines(1.0);
    if let Event::MouseWheel { modifiers, .. } = &mut notch {
        *modifiers = Modifiers::ALT;
    }
    panel.frame_with(vec![Event::PointerMoved(at), notch]);
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.5), "nothing is set until the wheel ends");
    panel.end_wheel();
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.51));
}

#[test]
fn liquify_intensity_set_by_a_screen_reader_is_a_whole_percentage() {
    use craft::ui::contract::Role;
    use craft::ui::testing::focus::AccessActionKind;

    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    for (asked, stored) in [(33.4, 0.33), (33.6, 0.34)] {
        panel.access_role("Intensity", Role::SPIN_BUTTON, AccessActionKind::SetValue(asked));
        assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(stored), "the stored value is the one shown");
    }
}

#[test]
fn eyedropper_tool_options_expose_the_sample_size_and_independent_attribute_trees() {
    let mut app = new_app();
    app.select_tool("eyedropper");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Raster Sample Size") && panel.shows("Tool Options…"));
    assert!(!panel.shows("Transparency, Focal Fill, Eyedropper Picks Up"));
    panel.click("Raster Sample Size");
    panel.click("3 x 3 Average");
    assert_eq!(panel.app().session.prefs.eyedropper.sample_size, 3);
    let before = panel.app().session.prefs.eyedropper;
    panel.click("Appearance Options, Eyedropper Picks Up");
    panel.frame();
    assert!(panel.shows("Transparency, Focal Fill, Eyedropper Picks Up"));
    assert!(!panel.shows("Transparency, Focal Fill, Eyedropper Applies"));
    assert_eq!(panel.app().session.prefs.eyedropper, before);
    panel.click("Color, Focal Fill, Eyedropper Picks Up");
    let current = panel.app().session.prefs.eyedropper;
    assert_ne!(current.pick_up.appearance.fill.color, before.pick_up.appearance.fill.color);
    assert_eq!(current.apply, before.apply);

    panel.app().run("eyedropper.setOptions", json!({"sampleSize": 5})).unwrap();
    panel.frame();
    assert_eq!(panel.value("Raster Sample Size").as_deref(), Some("5 x 5 Average"));
    panel.app().select_tool("pen");
    panel.frame();
    assert!(!panel.shows("Raster Sample Size") && !panel.shows("Tool Options…"));
}

#[test]
fn twirl_tool_options_show_its_twirl_rate_and_no_complexity() {
    let mut app = new_app();
    app.select_tool("twirl");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Twirl Rate") && !panel.shows("Complexity"));
    panel.type_into("Twirl Rate", "-90");
    assert_eq!(panel.app().session.tool_options_of("twirl")["rate"].as_f64(), Some(-90.0));
}

#[test]
fn symbolism_tool_options_follow_the_active_tool_and_share_brush_values() {
    let mut app = new_app();
    app.select_tool("symbolSprayer");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Diameter") && panel.shows("Symbol Set Density") && panel.shows("Symbol Sprayer Options"));
    assert!(!panel.enabled("Intensity"));
    assert!(panel.shows("Tool Options…") && !panel.shows("Symbol Sizer Options"));
    panel.type_into("Diameter", "120");
    assert_eq!(panel.app().session.tool_options_of("symbolSprayer")["diameter"].as_f64(), Some(120.0));

    panel.app().select_tool("symbolSizer");
    panel.frame();
    assert!(panel.shows("Symbol Sizer Options") && !panel.shows("Symbol Sprayer Options"));
    assert!(panel.enabled("Intensity"));
    assert_eq!(panel.app().session.tool_options_of("symbolSizer")["diameter"].as_f64(), Some(120.0));
    let proportional = panel.app().session.tool_options_of("symbolSizer")["proportional"].as_bool().unwrap();
    panel.click("Proportional Resizing");
    assert_eq!(panel.app().session.tool_options_of("symbolSizer")["proportional"].as_bool(), Some(!proportional));

    let before = panel.app().session.tool_options_of("symbolSizer")["intensity"].clone();
    panel.focus("Intensity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("7");
    assert_eq!(panel.app().session.tool_options_of("symbolSizer")["intensity"], before);
    commit_tool_draft(&mut panel.app());
    assert_eq!(panel.app().session.tool_options_of("symbolSizer")["intensity"].as_f64(), Some(7.0));
}

#[test]
fn circle_and_trim_tool_options_show_and_edit_existing_settings() {
    let mut app = new_app();
    app.select_tool(vectorcraft_tools::circle::ID);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("From Center") && panel.shows("Round Sizes") && panel.shows("Tool Options…"));
    assert!(!panel.shows("Size:"));
    panel.click("From Center");
    panel.frame();
    assert_eq!(panel.app().session.tool_options()["fromCenter"], json!(true));
    assert!(panel.shows("Size:"));
    panel.click("Size:");
    panel.frame();
    panel.click("Diameter");
    assert_eq!(panel.app().session.tool_options()["centerSize"], json!("diameter"));
    panel.click("Round Sizes");
    assert_eq!(panel.app().session.tool_options()["roundSizes"], json!(true));

    panel.app().select_tool(vectorcraft_tools::addons::trim::ID);
    panel.frame();
    assert!(panel.shows("Join") && panel.shows("Tool Options…"));
    assert!(!panel.shows("From Center") && !panel.shows("Round Sizes"));
    let join = panel.app().session.tool_options()["join"].as_bool().unwrap();
    panel.click("Join");
    assert_eq!(panel.app().session.tool_options()["join"], json!(!join));
}

#[test]
fn tool_options_section_follows_the_active_tool_and_the_selection() {
    let mut app = new_app();
    app.select_tool("paintbrush");
    let mut panel = Panel::new(app, show);
    // A tool whose options are a dialog: the button alone.
    assert!(panel.shows("Tool Options…") && !panel.shows("Intensity"));
    panel.app().select_tool("pen");
    panel.frame();
    assert!(!panel.shows("Tool Options…"), "the Pen tool has no Tool Options");
    panel.app().select_tool("scallop");
    panel.frame();
    assert!(panel.shows("Complexity"));
    let id = rect(&mut panel.app(), 20.0, 20.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Tool Options…") && !panel.shows("Complexity"), "a selection shows its own sections");
    panel.app().run("select.set", json!({"ids": []})).unwrap();
    let guide = panel.app().run("guide.add", json!({"vertical": true, "pos": 30})).unwrap()["index"].clone();
    panel.app().run("guide.select", json!({"indexes": [guide]})).unwrap();
    panel.frame();
    assert!(panel.shows("Guides") && !panel.shows("Tool Options…"), "a selected ruler guide shows its own sections");
}

#[test]
fn a_selected_slice_hides_tool_options_but_keeps_document_sections() {
    let mut app = new_app();
    let id = app.run("object.slice.create", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("object.slice.select", json!({"slices": [id]})).unwrap();
    app.select_tool("scallop");
    assert_eq!(app.session.tool_id(), "scallop");
    let selection = &app.session.active().unwrap().selection;
    assert!(!selection.slices.is_empty() && selection.objects.is_empty());

    let panel = Panel::new(app, show);
    assert!(!panel.shows("Tool Options…"));
    assert!(panel.shows("Document"));
}

#[test]
fn tool_options_button_opens_the_active_tools_dialog() {
    let mut app = new_app();
    app.select_tool("scallop");
    app.run("tool.setOption", json!({"key": "complexity", "value": 9})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click("Tool Options…");
    panel.frame();
    let open = panel.app().dialogs().and_then(|d| d.with(|h| h.open_dialogs().pop())).expect("the button opens a dialog");
    assert_eq!(open.key.as_deref(), Some(crate::dialogs::liquify::KIND));
    assert_eq!(open.fields.unwrap()["complexity"].as_f64(), Some(9.0), "the dialog opens with Scallop's complexity");
}
