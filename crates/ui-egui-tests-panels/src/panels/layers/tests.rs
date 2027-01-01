use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::*;
use craft::keymap::Chord;

include!("../../../../ui-egui/src/tests/support/panels/layers/tests.rs");

/// `ui.layersExpand` changes only the rows that `ids` names, and its `count` leaves out an id that the
/// document does not have.
#[test]
fn layers_expand_changes_only_the_rows_it_is_given() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let [first, second] = ["First", "Second"].map(|name| app.run("layer.new", json!({"name": name})).unwrap()["id"].as_u64().unwrap());
    app.run("ui.layersExpand", json!({"open": false})).unwrap();
    for (params, count, open) in [
        (json!({"ids": [first, 999_999]}), 1, [true, false]),
        (json!({"ids": [first, second], "open": true}), 2, [true, true]),
        (json!({"ids": [first], "open": false}), 1, [false, true]),
    ] {
        assert_eq!(app.run("ui.layersExpand", params.clone()), Ok(json!({"count": count})), "{params}");
        let rows = &app.session.active().unwrap().layers_open;
        assert_eq!([first, second].map(|id| rows.contains(NodeId(id))), open, "{params}");
    }
}

/// Rows `layer.delete` refuses are refused without a question, and OK deletes nothing once another
/// document is active.
#[test]
fn delete_selection_refusals_and_a_document_change() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = app.ui_ctx().clone().unwrap();
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}));
    let only = app.session.active().unwrap().doc.layers[0].id.0;
    let e = app.run("ui.layerDelete", json!({ "ids": [only] })).unwrap_err();
    assert!(e.contains("at least one layer") && !app.any_dialog_open(), "{e}");
    for bad in [json!({"ids": [999_999]}), json!({"id": "x"}), json!({"ids": 3}), json!({"confirmed": "yes"}), json!({"doc": -1})] {
        assert!(app.run("ui.layerDelete", bad.clone()).is_err() && !app.any_dialog_open(), "{bad}");
    }
    let art = run(&mut app, "layer.new", json!({}))["id"].as_u64().unwrap();
    run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}));
    run(&mut app, "artboard.setProps", json!({"index": 0, "locked": true}));
    let e = app.run("ui.layerDelete", json!({ "ids": [art] })).unwrap_err();
    assert!(e.contains("locked artboard") && !app.any_dialog_open(), "{e}");
    run(&mut app, "artboard.setProps", json!({"index": 0, "locked": false}));
    app.run("ui.layerDelete", json!({ "ids": [art] })).unwrap();
    assert!(asked(&app).is_some());
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    answer(&mut app, &ctx, true);
    assert!(app.ui.status.contains("nothing was deleted"), "{}", app.ui.status);
    let first = &app.session.documents()[0].doc;
    assert!(first.node(NodeId(art)).is_some(), "the first document keeps the layer");
}

/// Cmd+Alt+L pressed through the key stage opens Layer Options for a new layer on the host, as
/// Alt-clicking New Layer does; OK adds the layer, Cancel adds none, and Cmd+L adds one with no
/// dialog.
#[test]
fn cmd_alt_l_opens_new_layer_options() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let ctx = app.ui_ctx().clone().unwrap();
    let layers = |app: &VectorcraftApp| app.session.active().unwrap().doc.layers.len();
    // PLAN: assumed `Chord::parse(&str) -> Option<Chord>` and `Chord::to_egui_shortcut() -> egui::KeyboardShortcut`.
    let press = |app: &mut VectorcraftApp, chord: &str| {
        let shortcut = Chord::parse(chord).unwrap().to_egui_shortcut();
        let key = |pressed| egui::Event::Key { key: shortcut.logical_key, physical_key: None, pressed, repeat: false, modifiers: shortcut.modifiers };
        // A keyboard's tap: a second press with no release between is a repeat.
        crate::tests::synthetic::key_frame(app, &ctx, vec![key(true), key(false)]);
    };
    let open = |app: &VectorcraftApp| app.dialogs().map(|d| d.with(|host| host.open_dialogs())).unwrap_or_default();
    // The window's first frame builds its keymap.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    press(&mut app, "Cmd+Alt+L");
    let dialogs = open(&app);
    assert_eq!(dialogs.len(), 1, "one dialog opens");
    assert_eq!(dialogs[0].fields.as_ref().and_then(|f| f.get("mode")), Some(&json!("new")), "Layer Options for a new layer");
    assert_eq!(layers(&app), 1, "nothing is added before OK");
    answer(&mut app, &ctx, false);
    assert_eq!(layers(&app), 1, "Cancel adds none");
    // The dialog showed in the frame of its key: the next frame draws the window without it.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    press(&mut app, "Cmd+Alt+L");
    answer(&mut app, &ctx, true);
    assert_eq!(layers(&app), 2, "OK adds the layer");
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    press(&mut app, "Cmd+L");
    assert!(open(&app).is_empty(), "Cmd+L opens no dialog");
    assert_eq!(layers(&app), 3, "and adds a layer");
}

/// `ui.layersFilter` reads its lists by name in the popup's order, keeps a list it is not given,
/// and changes nothing when a list holds anything else.
#[test]
fn the_filter_command_reads_its_lists_by_name() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let r = app.run("ui.layersFilter", json!({"objects": ["guides", "paths", "paths"], "layers": ["hidden"]})).unwrap();
    assert_eq!(r, json!({"objects": ["paths", "guides"], "layers": ["hidden"]}));
    let r = app.run("ui.layersFilter", json!({"layers": []})).unwrap();
    assert_eq!(r, json!({"objects": ["paths", "guides"], "layers": []}));
    for bad in [json!({"objects": ["paths", "layers"]}), json!({"objects": "paths"}), json!({"objects": [], "layers": ["visible"]})] {
        let e = app.run("ui.layersFilter", bad.clone()).unwrap_err();
        let key = if bad["layers"].is_null() { "objects" } else { "layers" };
        assert!(e.starts_with(&format!("`{key}` must be an array of these names: ")), "{bad}: {e}");
    }
    assert_eq!(app.run("ui.layersFilter", json!({})).unwrap(), json!({"objects": ["paths", "guides"], "layers": []}), "unchanged");
}

/// Whether object `id` in the active document has a basic appearance.
fn basic(app: &VectorcraftApp, id: NodeId) -> bool {
    app.session.active().unwrap().doc.node(id).unwrap().appearance.is_basic()
}

/// The row of an object with an effect has no effects arrow or fx badge, as the panel lists no effects under it: its
/// target circle shows the additional appearance, and the Effects filter lists only that object (#12825).
#[test]
fn an_object_with_an_effect_has_no_effects_arrow_or_badge() {
    use crate::tests::panel_harness::Panel;
    use craft::layers::ui::filter::FilterObject;
    use craft::ui::contract::Role;

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("effect.apply", json!({"ids": [a.0], "effect": "stylize.dropShadow"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert!(!basic(&app, a) && basic(&app, b), "only A has the effect");

    let mut panel = Panel::new(app, show);
    let badge = craft::layers::testing::fx_badge_rect(panel.ctx(), panel.node_role("A", Role::TREE_ITEM));
    let arrow = ["Expand effects A", "Collapse effects A"].map(|name| panel.shows(name));
    assert_eq!((badge, arrow), (None, [false, false]), "A's row has no fx badge and no effects arrow");
    let additional = "Target appearance: not targeted, additional appearance or transparency";
    assert_eq!(panel.description("Target A").as_deref(), Some(additional), "the target circle shows the appearance");

    panel.app().ui.layers_ui.filter.objects = vec![FilterObject::Effects];
    panel.frame();
    assert!(panel.shows("Target A") && !panel.shows("Target B"), "the Effects filter lists the object with the effect");
}

/// A target circle dropped on Delete Selection reduces its row's appearance to a basic appearance and keeps the row;
/// Create New Layer refuses it. Neither button takes a paint or the selected art dragged from a panel.
#[test]
fn delete_selection_reduces_a_dropped_appearance_to_basic() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("appearance.addFill", json!({"ids": [a.0]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert!(!basic(&app, a) && basic(&app, b));
    let rows = rows_of(&app);
    let mut panel = Panel::new(app, drag_sources_and_layers);

    for (name, role) in [("Dragged paint", Role::LIST_ITEM), ("Dragged art", Role::LIST_ITEM), ("Target A", Role::BUTTON)] {
        for button in ["Delete Selection", "Create New Layer"] {
            if name == "Target A" && button == "Delete Selection" {
                continue;
            }
            let from = panel.rect_role(name, role).center();
            let to = panel.rect(button).center();
            panel.drag_hold_role(name, role, to - from);
            assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "{name} carries its payload");
            assert!(drag::mark(panel.ctx()).is_none(), "{button} refuses {name}");
            let history = undo_len(&panel.app());
            panel.release();
            let app = panel.app();
            assert_eq!(undo_len(&app), history, "{name} on {button} makes no edit");
            assert!(!basic(&app, a) && rows_of(&app) == rows, "{name} on {button} leaves the rows as they were");
        }
    }

    let from = panel.rect_role("Target A", Role::BUTTON).center();
    let to = panel.rect("Delete Selection").center();
    panel.drag_hold_role("Target A", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "Delete Selection takes a target circle's appearance");
    let history = undo_len(&panel.app());
    panel.release();
    let app = panel.app();
    assert!(basic(&app, a) && basic(&app, b), "the dropped appearance is reduced to a basic appearance");
    assert_eq!(undo_len(&app), history + 1);
    assert_eq!(rows_of(&app), rows, "the row is not deleted");
    assert!(crate::dialogs::confirm::open_question(&app).is_none());
}

/// Delete Selection refuses an appearance carried over from another document: held across Next Document and
/// released on the trash, it leaves the object with the same ID there as it was.
#[test]
fn delete_selection_refuses_an_appearance_from_another_document() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Key, Modifiers};

    let (app, [a, _]) = two_documents_with_a_styled();
    let first = app.session.active().unwrap().uid;
    let mut panel = Panel::new(app, show);
    let from = panel.rect_role("Target A", Role::BUTTON).center();
    let to = panel.rect("Delete Selection").center();
    panel.drag_hold_role("Target A", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "Delete Selection takes an appearance from its own document");

    panel.key(Key::F6, Modifiers::COMMAND);
    let history = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_ne!(st.uid, first, "Next Document switches documents during the drag");
        st.history.undo.len()
    };
    let carried = drag::active::<PanelDrag>(panel.ctx());
    assert!(matches!(carried.as_deref(), Some(PanelDrag::Appearance { document, source, .. }) if *document == first && *source == a));
    assert!(drag::mark(panel.ctx()).is_none(), "Delete Selection refuses an appearance from another document");
    panel.release();
    {
        let app = panel.app();
        assert!(!basic(&app, a), "the object with the same ID keeps its appearance");
        assert_eq!(undo_len(&app), history, "the foreign drop makes no edit");
    }

    panel.drag("Target A", "Delete Selection", Modifiers::NONE);
    assert!(basic(&panel.app(), a), "a drag within the new document still reduces the appearance");
}

/// The footer's layer count is in the accessibility tree, and it follows the document's layers.
#[test]
fn the_footer_counts_the_layers() {
    use crate::tests::panel_harness::Panel;
    let (app, _, _) = two_rects();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("1 Layer"));
    panel.app().session.execute("layer.new", &json!({})).unwrap();
    panel.frame();
    assert!(panel.shows("2 Layers") && !panel.shows("1 Layer"));
}

#[test]
fn footer_disables_unavailable_actions_and_enables_valid_targets() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.enabled("Locate Object"));
    assert!(!panel.enabled("Make/Release Clipping Mask"));
    assert!(!panel.enabled("Delete Selection"));

    panel.app().session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    panel.frame();
    assert!(panel.enabled("Locate Object"));
    assert!(panel.enabled("Make/Release Clipping Mask"));

    panel.app().session.execute("layer.new", &json!({})).unwrap();
    panel.frame();
    assert!(panel.enabled("Delete Selection"));
    assert!(!panel.enabled("Make/Release Clipping Mask"));
}

/// The target and the selected objects, sorted.
fn targeted(app: &VectorcraftApp) -> (Option<NodeId>, Vec<NodeId>) {
    let st = app.session.active().unwrap();
    let mut ids = st.selection.objects.clone();
    ids.sort();
    (st.selection.target, ids)
}

/// Shift-clicking a target circle selects the art of every row from the last circle clicked to
/// it, as Shift-clicking a name highlights a range of rows (#8639); Shift+Ctrl/Cmd adds a range to
/// the selection. Nothing is targeted, and hidden art in the range is left out.
#[test]
fn shift_clicking_a_target_circle_selects_a_range_of_rows() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    let (mut app, _, [a, b]) = two_rects();
    let rect = |app: &mut VectorcraftApp, x: i32, y: i32| {
        NodeId(app.session.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap())
    };
    let (c, d) = (rect(&mut app, 120, 0), rect(&mut app, 0, 60));
    for (id, name) in [(a, "A"), (b, "B"), (c, "C"), (d, "D")] {
        name_row(&mut app, id, name);
    }
    app.session.execute("select.none", &json!({})).unwrap();
    // Rows top down: the layer, D, C, B, A.
    let mut panel = Panel::new(app, show);
    panel.click_with("Target C", Modifiers::NONE);
    assert_eq!(targeted(&panel.app()), (Some(c), vec![c]));
    panel.click_with("Target A", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![a, b, c]));
    // A Shift range starts at the last circle clicked, not at the end of the last range.
    panel.click_with("Target B", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![b, c]));
    // Shift+Ctrl/Cmd adds a range: from C up to D.
    panel.click_with("Target D", Modifiers::SHIFT | Modifiers::COMMAND);
    assert_eq!(targeted(&panel.app()), (None, vec![b, c, d]));
    // Ctrl/Cmd takes one out again.
    panel.click_with("Target D", Modifiers::COMMAND);
    assert_eq!(targeted(&panel.app()), (None, vec![b, c]));
    // Hidden art in a range stays unselected.
    panel.app().session.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    panel.app().session.execute("object.hide", &json!({})).unwrap();
    panel.click_with("Target C", Modifiers::NONE);
    panel.click_with("Target A", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![a, c]));
}

/// The Shift-click anchor of the target circles belongs to the document it was clicked in: node
/// ids are per document, so in another document a Shift-click with no circle clicked there yet
/// targets only its own row, never a range from a row that has the old anchor's id.
#[test]
fn the_target_circle_anchor_does_not_carry_over_to_another_document() {
    use crate::tests::panel_harness::Panel;
    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    let mut panel = Panel::new(app, show);
    panel.click_with("Target A", egui::Modifiers::NONE);
    let (a2, b2) = {
        let mut app = panel.app();
        let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
        run(&mut app, "file.new", json!({"width": 200, "height": 200}));
        let a2 = NodeId(run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
        let b2 = NodeId(run(&mut app, "shape.rectangle", json!({"x": 60, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
        name_row(&mut app, a2, "A");
        name_row(&mut app, b2, "B");
        run(&mut app, "select.none", json!({}));
        (a2, b2)
    };
    assert_eq!(a2, a, "the new document reuses the old anchor's id, so a stale anchor would find a row");
    panel.click_with("Target B", egui::Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (Some(b2), vec![b2]));
}

/// Shift-clicking a selection square selects the art of every row from the last square clicked to
/// it, down or up and across a sublayer and a group, leaving out locked and hidden rows, and
/// Shift+Ctrl/Cmd adds that art. A plain click selects one row's art, and Ctrl/Cmd adds it or takes
/// it out again.
#[test]
fn shift_clicking_a_selection_square_selects_the_art_of_a_range_of_rows() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    let (mut app, [_, _, g, b, a, c]) = nested();
    for (id, name) in [(g, "G"), (b, "B"), (a, "A"), (c, "C")] {
        name_row(&mut app, id, name);
    }
    // Rows top down: the layer, the sublayer, G, B (in G), A, then C on the layer itself.
    let mut panel = Panel::new(app, show);
    panel.click_with("Select art of A", Modifiers::NONE);
    assert_eq!(targeted(&panel.app()), (None, vec![a]), "a plain click selects one row's art");
    panel.click_with("Select art of C", Modifiers::SHIFT);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.len() == 2 && sel.contains(&a) && sel.contains(&c), "a range down, out of the sublayer: {sel:?}");
    // A range starts at the last square clicked, not at the end of the last range.
    panel.click_with("Select art of G", Modifiers::SHIFT);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&g) && sel.contains(&a) && !sel.contains(&c), "a range up, across the group: {sel:?}");
    // Shift+Ctrl/Cmd adds a range: from A down to C.
    panel.click_with("Select art of C", Modifiers::SHIFT | Modifiers::COMMAND);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&g) && sel.contains(&a) && sel.contains(&c), "{sel:?}");
    // Ctrl/Cmd takes one row's art out again.
    panel.click_with("Select art of C", Modifiers::COMMAND);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&g) && !sel.contains(&c), "{sel:?}");
    // Locked and hidden rows in a range stay unselected.
    panel.app().session.execute("layer.setProps", &json!({"ids": [a.0], "locked": true})).unwrap();
    panel.app().session.execute("layer.setProps", &json!({"ids": [b.0], "visible": false})).unwrap();
    panel.click_with("Select art of G", Modifiers::NONE);
    panel.click_with("Select art of C", Modifiers::SHIFT);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&g) && sel.contains(&c) && !sel.contains(&a) && !sel.contains(&b), "{sel:?}");
}

/// With no selection square clicked yet, Shift-clicking one adds its row's art, or takes it out
/// when it is all selected, and that square becomes where the next Shift-click starts.
#[test]
fn shift_clicking_the_first_selection_square_adds_or_removes_one_row() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    let (mut app, [_, _, g, _, a, c]) = nested();
    for (id, name) in [(g, "G"), (a, "A"), (c, "C")] {
        name_row(&mut app, id, name);
    }
    app.session.execute("select.set", &json!({"ids": [a.0, c.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click_with("Select art of A", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![c]), "a selected row's art is taken out");
    panel.click_with("Select art of C", Modifiers::SHIFT);
    let (_, sel) = targeted(&panel.app());
    assert!(sel.contains(&a) && sel.contains(&c) && !sel.contains(&g), "the range from A to C: {sel:?}");
}

/// Each document keeps the selection square clicked last in it: after a click in a second
/// document, a Shift-click back in the first selects the range from the first document's square.
#[test]
fn each_document_keeps_its_selection_square_anchor() {
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    let (mut app, _, [a, b]) = two_rects();
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    let c = NodeId(run(&mut app, "shape.rectangle", json!({"x": 120, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
    for (id, name) in [(a, "A"), (b, "B"), (c, "C")] {
        name_row(&mut app, id, name);
    }
    run(&mut app, "select.none", json!({}));
    let mut panel = Panel::new(app, show);
    panel.click_with("Select art of A", Modifiers::NONE);
    {
        let mut app = panel.app();
        run(&mut app, "file.new", json!({"width": 200, "height": 200}));
        let other = NodeId(run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
        name_row(&mut app, other, "D");
        run(&mut app, "select.none", json!({}));
    }
    panel.click_with("Select art of D", Modifiers::NONE);
    {
        let mut app = panel.app();
        run(&mut app, "document.activate", json!({"index": 0}));
        run(&mut app, "select.none", json!({}));
    }
    panel.click_with("Select art of C", Modifiers::SHIFT);
    assert_eq!(targeted(&panel.app()), (None, vec![a, b, c]), "the range from A, the first document's square, to C");
}

/// A collapsed row's held-art mark stays legible next to a full selection and inside the hit cell.
#[test]
fn a_collapsed_layers_held_art_mark_is_legible_and_distinct() {
    use crate::tests::panel_harness::Panel;
    use egui::{Color32, Rect, Shape};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 320, "height": 240})).unwrap();
    app.run("layer.new", json!({"name": "Empty", "color": "#20f1da"})).unwrap();
    app.run("layer.new", json!({"name": "Full", "color": "#e33acf"})).unwrap();
    let full = app.run("shape.rectangle", json!({"x": 35, "y": 80, "width": 35, "height": 25})).unwrap()["id"].clone();
    app.run("layer.new", json!({"name": "Partial", "color": "#e3c33a"})).unwrap();
    let held = app.run("shape.rectangle", json!({"x": 35, "y": 120, "width": 35, "height": 25})).unwrap()["id"].clone();
    app.run("shape.rectangle", json!({"x": 120, "y": 120, "width": 35, "height": 25})).unwrap();
    app.run("select.set", json!({"ids": [full, held]})).unwrap();
    app.run("ui.layersExpand", json!({"open": false})).unwrap();
    let mut panel = Panel::new(app, show);

    for pixels_per_point in [1.0, 1.5] {
        let (shapes, _) = panel.paint_at(pixels_per_point);
        let cell = |row: &str| panel.rect(&format!("Select art of {row}"));
        let mark = |cell: Rect, fill| {
            shapes.iter().find_map(|shape| match shape {
                Shape::Rect(rect) if rect.fill == fill && cell.contains(rect.rect.center()) => Some(rect.rect),
                _ => None,
            })
        };
        let held_cell = cell("Partial");
        let full_cell = cell("Full");
        let held = mark(held_cell, Color32::from_rgb(227, 195, 58)).expect("collapsed partial layer's mark");
        let full = mark(full_cell, Color32::from_rgb(227, 58, 207)).expect("full selection mark");
        assert!(held.width() >= 0.75 * full.width(), "the held mark remains easy to see at {pixels_per_point} px/pt");
        assert!(held.width() < full.width(), "full and partial selection remain visibly different");
        assert!(held_cell.contains_rect(held) && full_cell.contains_rect(full));
        assert!(held_cell.width() > full.width() && held_cell.size() == full_cell.size());
        assert!(mark(cell("Empty"), Color32::from_rgb(32, 241, 218)).is_none());
    }
}

/// Collect in New Layer in an object row's menu moves the row, or every highlighted row when it is one of them, into
/// a new sublayer in one undo step, whatever art is selected. The new layer's row is highlighted.
#[test]
fn row_menu_collects_its_rows_in_a_new_layer() {
    use crate::tests::panel_harness::Panel;

    let (mut app, layer, [a, b]) = two_rects();
    let c = NodeId(app.run("shape.rectangle", json!({"x": 120, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    for (id, name) in [(layer, "Art"), (a, "A"), (b, "B"), (c, "C")] {
        name_row(&mut app, id, name);
    }
    expand(&mut app, &json!({})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.run("layer.highlight", json!({"ids": [a.0, b.0]})).unwrap();
    let held = |app: &VectorcraftApp, id: NodeId| -> Vec<NodeId> {
        app.session.active().unwrap().doc.node(id).unwrap().children().unwrap().iter().map(|n| n.id).collect()
    };

    let mut panel = Panel::new(app, show);
    let undo = undo_len(&panel.app());
    row_menu_on(&mut panel, "C");
    panel.click_menu_item("Collect in New Layer");
    let [alone] = rows_of(&panel.app())[..] else { panic!("the new layer's row alone is highlighted") };
    assert_eq!(held(&panel.app(), alone), vec![c], "a row that is not highlighted is collected alone");
    assert_eq!(held(&panel.app(), layer), vec![a, b, alone], "the new layer is where the row was");
    assert_eq!(undo_len(&panel.app()), undo + 1, "one undo step");

    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().run("layer.highlight", json!({"ids": [a.0, b.0]})).unwrap();
    row_menu_on(&mut panel, "B");
    panel.click_menu_item("Collect in New Layer");
    let [both] = rows_of(&panel.app())[..] else { panic!("the new layer's row alone is highlighted") };
    assert_eq!(held(&panel.app(), both), vec![a, b], "every highlighted row is collected");
    assert_eq!(held(&panel.app(), layer), vec![both, c]);
}

/// From the top-layer row menu, Locate Object scrolls the selected artwork's offscreen row into view.
#[test]
fn layer_row_menu_locate_object_scrolls_to_the_selected_artwork() {
    use crate::tests::panel_harness::Panel;

    let (mut app, layer, [bottom, _]) = two_rects();
    name_row(&mut app, layer, "Art");
    name_row(&mut app, bottom, "Located artwork");
    for i in 0..30 {
        app.run("shape.rectangle", json!({"x": i * 3, "y": 80, "width": 10, "height": 10})).unwrap();
    }
    expand(&mut app, &json!({})).unwrap();
    app.run("select.set", json!({"ids": [bottom.0]})).unwrap();

    let mut panel = Panel::new(app, show);
    panel.exact_window(egui::vec2(360.0, 240.0));
    panel.frame();
    assert!(!panel.shows("Located artwork") || !panel.in_view("Located artwork"), "the selected object's row starts offscreen");
    row_menu_on(&mut panel, "Art");
    assert!(panel.menu_item_enabled("Locate Object"));
    panel.click_menu_item("Locate Object");
    for _ in 0..4 {
        panel.frame();
    }
    assert_eq!(rows_of(&panel.app()), vec![bottom]);
    assert!(panel.in_view("Located artwork"), "Locate Object scrolls the selected artwork into view");
}

/// Whether `a` and `b` are within float rounding of each other.
fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-6
}

/// Object `id`'s opacity in the active document.
fn opacity(app: &VectorcraftApp, id: NodeId) -> f32 {
    app.session.active().unwrap().doc.node(id).unwrap().opacity
}

/// Two documents, each with rows "A" and "B" of the same local IDs in both; A has a second fill and 30% opacity.
/// The first document is active.
fn two_documents_with_a_styled() -> (VectorcraftApp, [NodeId; 2]) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let mut ids = Vec::new();
    for _ in 0..2 {
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mut add = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        let (a, b) = (add(0), add(60));
        name_row(&mut app, a, "A");
        name_row(&mut app, b, "B");
        app.run("appearance.addFill", json!({"ids": [a.0]})).unwrap();
        app.run("transparency.set", json!({"ids": [a.0], "opacity": 30})).unwrap();
        app.run("select.none", json!({})).unwrap();
        ids.push([a, b]);
    }
    assert_eq!(ids[0], ids[1], "the documents have different objects with the same local IDs");
    assert!(app.session.set_active(0));
    (app, ids[0])
}

/// The Layers panel under three list rows that drag, from the active document, a paint, the bottom object as
/// selected art and the bottom object's appearance.
fn drag_sources_and_layers(app: &mut VectorcraftApp, ui: &mut Ui) {
    use crate::panel_drag::PanelDrag;
    use craft::ui::contract::ListDrag;
    use craft::ui::contract::ShowCollection as _;
    use craft::ui::list::{List, ListRow};

    let st = app.session.active().unwrap();
    let (document, reverts) = (st.uid, st.reverts);
    let source = st.doc.layers[0].children().unwrap()[0].id;
    let drags = [
        ("Dragged paint", PanelDrag::paint(vectorcraft_color::Paint::None)),
        ("Dragged art", PanelDrag::Art { document, reverts, ids: vec![source] }),
        ("Dragged appearance", PanelDrag::Appearance { document, reverts, source }),
    ];
    egui::Panel::top("drag-sources").exact_size(150.0).show(ui, |ui| {
        for (name, drag) in drags {
            ui.allocate_ui(egui::vec2(ui.available_width(), 48.0), |ui| {
                let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
                List::<usize>::new(name)
                    .drag_payload(move |_: &ListDrag<usize>| Some(drag.clone()))
                    .show_items(ui, &keys, &mut |_, _| ListRow::new(name));
            });
        }
    });
    show(app, ui);
}

/// A target circle takes an appearance from another row's circle of the same document: a plain drop moves it and an
/// Alt drop copies it. Held back over its own row's circle, the appearance is refused and nothing changes.
#[test]
fn a_target_circle_takes_another_rows_appearance_and_refuses_its_own() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Event, Modifiers};

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("transparency.set", json!({"ids": [a.0], "opacity": 30})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let mut panel = Panel::new(app, show);

    let own = panel.rect_role("Target A", Role::BUTTON).center();
    let other = panel.rect_role("Target B", Role::BUTTON).center();
    panel.drag_hold_role("Target A", Role::BUTTON, other - own);
    assert!(drag::mark(panel.ctx()).is_some(), "another row's circle takes the appearance");
    panel.frame_with(vec![Event::PointerMoved(own)]);
    assert!(drag::mark(panel.ctx()).is_none(), "the circle refuses its own row's appearance");
    let history = undo_len(&panel.app());
    panel.release();
    {
        let app = panel.app();
        assert_eq!(undo_len(&app), history, "the drop on its own circle makes no edit");
        assert!(near(opacity(&app, a), 0.3) && near(opacity(&app, b), 1.0));
    }

    panel.drag("Target A", "Target B", Modifiers::ALT);
    {
        let app = panel.app();
        assert!(near(opacity(&app, a), 0.3) && near(opacity(&app, b), 0.3), "an Alt drop copies the appearance");
    }
    panel.app().run("transparency.set", json!({"ids": [a.0], "opacity": 50})).unwrap();
    panel.drag("Target A", "Target B", Modifiers::NONE);
    let app = panel.app();
    assert!(near(opacity(&app, a), 1.0) && near(opacity(&app, b), 0.5), "a plain drop moves the appearance");
}

/// A target circle refuses an appearance carried over from another document: held across Next Document and
/// released on the new document's circle, it leaves the objects with the same IDs there as they were.
#[test]
fn a_target_circle_refuses_an_appearance_from_another_document() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Event, Key, Modifiers};

    let (app, [a, b]) = two_documents_with_a_styled();
    let first = app.session.active().unwrap().uid;
    let mut panel = Panel::new(app, show);
    let from = panel.rect_role("Target A", Role::BUTTON).center();
    let to = panel.rect_role("Target B", Role::BUTTON).center();
    panel.drag_hold_role("Target A", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "the circle takes an appearance from its own document");

    panel.key(Key::F6, Modifiers::COMMAND);
    let history = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_ne!(st.uid, first, "Next Document switches documents during the drag");
        st.history.undo.len()
    };
    let to = panel.rect_role("Target B", Role::BUTTON).center();
    panel.frame_with(vec![Event::PointerMoved(to)]);
    let carried = drag::active::<PanelDrag>(panel.ctx());
    assert!(matches!(carried.as_deref(), Some(PanelDrag::Appearance { document, source, .. }) if *document == first && *source == a));
    assert!(drag::mark(panel.ctx()).is_none(), "the circle refuses an appearance from another document");
    panel.release();
    {
        let app = panel.app();
        assert!(near(opacity(&app, b), 1.0), "the object with the same ID keeps its look");
        assert_eq!(undo_len(&app), history, "the foreign drop makes no edit");
    }

    panel.drag("Target A", "Target B", Modifiers::NONE);
    assert!(near(opacity(&panel.app(), b), 0.3), "a drag within the new document still moves the appearance");
}

/// A target circle takes only an appearance: a paint or the selected art dragged from a panel is refused and
/// leaves the row as it was.
#[test]
fn a_target_circle_refuses_a_paint_and_dragged_art() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("transparency.set", json!({"ids": [a.0], "opacity": 30})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let mut panel = Panel::new(app, drag_sources_and_layers);
    let hold = |panel: &mut Panel, name: &str| {
        let from = panel.rect_role(name, Role::LIST_ITEM).center();
        let to = panel.rect_role("Target B", Role::BUTTON).center();
        panel.drag_hold_role(name, Role::LIST_ITEM, to - from);
        drag::active::<PanelDrag>(panel.ctx()).map(|carried| (*carried).clone())
    };

    for name in ["Dragged paint", "Dragged art"] {
        let carried = hold(&mut panel, name);
        assert!(matches!(carried, Some(PanelDrag::Paint { .. } | PanelDrag::Art { .. })), "{name} carries its payload");
        assert!(drag::mark(panel.ctx()).is_none(), "the circle refuses {name}");
        let history = undo_len(&panel.app());
        panel.release();
        let app = panel.app();
        assert_eq!(undo_len(&app), history, "{name} makes no edit");
        assert!(near(opacity(&app, b), 1.0), "{name} leaves the row's appearance alone");
    }

    let carried = hold(&mut panel, "Dragged appearance");
    let (document, reverts) = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        (st.uid, st.reverts)
    };
    assert_eq!(carried, Some(PanelDrag::Appearance { document, reverts, source: a }));
    assert!(drag::mark(panel.ctx()).is_some(), "the circle takes an appearance from a panel");
    panel.release();
    assert!(near(opacity(&panel.app(), b), 0.3), "the dropped appearance moves to the row");
}

/// A target circle's appearance held across File › Revert and dropped on another row's circle
/// leaves the restored objects with the same IDs as they were; a drag started after the revert
/// still moves the appearance.
#[test]
fn a_target_circle_drop_after_file_revert_leaves_the_restored_appearance_in_place() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::Modifiers;

    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [a.0]})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff", "ids": [b.0]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let folder = vectorcraft_testkit::TempDir::new("layers-appearance-drag-revert");
    let path = folder.join("drawing.vectorcraft");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
    app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    let fill = |app: &VectorcraftApp, id: NodeId| app.session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint();
    let (red, blue) = (fill(&app, a), fill(&app, b));
    assert_ne!(red, blue);
    // An edit that leaves the rows where they are, so the revert has changes to discard.
    app.run("paint.setFill", json!({"color": "#00ff00", "ids": [b.0]})).unwrap();
    app.run("select.none", json!({})).unwrap();

    let mut panel = Panel::new(app, show);
    let from = panel.rect_role("Target A", Role::BUTTON).center();
    let to = panel.rect_role("Target B", Role::BUTTON).center();
    panel.drag_hold_role("Target A", Role::BUTTON, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "the other row's circle takes the appearance before the revert");
    let opening = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        (st.uid, st.reverts)
    };

    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.frame();
    let history = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!((st.uid, st.reverts), (opening.0, opening.1 + 1));
        st.history.undo.len()
    };
    let carried = drag::active::<PanelDrag>(panel.ctx());
    assert!(matches!(carried.as_deref(), Some(PanelDrag::Appearance { source, .. }) if *source == a), "the revert leaves the drag held");
    assert!(drag::mark(panel.ctx()).is_none(), "the circle refuses an appearance carried from before the revert");
    panel.release();
    {
        let app = panel.app();
        assert_eq!((fill(&app, a), fill(&app, b)), (red.clone(), blue.clone()), "the restored objects with the same IDs keep their looks");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history, "the stale drop makes no edit");
    }

    panel.drag("Target A", "Target B", Modifiers::NONE);
    assert_eq!(fill(&panel.app(), b), red, "a target circle drag started after the revert still moves the appearance");
}

/// The cardinal four-point outline actually painted by the native cell, independently of its constants.
fn appearance_diamond(shape: &egui::Shape) -> Option<(egui::Pos2, f32, f32)> {
    let egui::Shape::Path(path) = shape else { return None };
    if !path.closed || path.fill != egui::Color32::TRANSPARENT || path.points.len() != 4 {
        return None;
    }
    let c = egui::pos2((path.points[0].x + path.points[2].x) / 2.0, (path.points[0].y + path.points[2].y) / 2.0);
    let r = path.points[0].distance(c);
    if ![2.5, 1.0].iter().any(|expected| (r - expected).abs() < 1e-4) {
        return None;
    }
    let expected = [c - egui::vec2(0.0, r), c + egui::vec2(r, 0.0), c + egui::vec2(0.0, r), c - egui::vec2(r, 0.0)];
    path.points.iter().zip(expected).all(|(a, b)| a.distance(b) < 1e-4).then_some((c, r, path.stroke.width))
}

/// The actual native cell's marks at `name`, read from the fixture's paint output: radius, diamond, width.
fn target_marks_painted(panel: &mut crate::tests::panel_harness::Panel, name: &str) -> Vec<(f32, bool, f32)> {
    let center = panel.rect(name).center();
    let (shapes, _) = panel.paint_at(1.0);
    let ink = shapes
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Circle(circle) if circle.center.distance(center) < 0.01 && (circle.radius - 5.0).abs() < 1e-4 => Some(circle.stroke.color),
            _ => None,
        })
        .expect("the cell's outer target ring");
    for shape in &shapes {
        if appearance_diamond(shape).is_some_and(|(at, _, _)| at.distance(center) < 0.01)
            && let egui::Shape::Path(path) = shape
        {
            assert_eq!(path.stroke.color, egui::epaint::ColorMode::Solid(ink), "the native marker keeps the target ring's themed ink");
            assert_eq!(path.stroke.kind, egui::StrokeKind::Middle, "the diamond's stroke is centered on its outline");
        }
    }
    let mut marks: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Circle(circle)
                if circle.center.distance(center) < 0.01 && circle.radius < 5.0 && circle.fill == egui::Color32::TRANSPARENT =>
            {
                Some((circle.radius, false, circle.stroke.width))
            }
            shape => appearance_diamond(shape).filter(|(at, _, _)| at.distance(center) < 0.01).map(|(_, r, width)| (r, true, width)),
        })
        .collect();
    marks.sort_by(|a, b| a.0.total_cmp(&b.0));
    marks
}

/// Retain #8757's historical regression name: the own-appearance diamond leaves the actual inner
/// ring visible, and neither, targeted, styled and both paint four different looks.
#[test]
fn a_targeted_circle_with_an_appearance_shows_both_ring_and_dot() {
    use crate::tests::panel_harness::Panel;
    let (mut app, _, [a, _]) = two_rects();
    name_row(&mut app, a, "A");
    let mut panel = Panel::new(app, show);
    let neither = target_marks_painted(&mut panel, "Target A");
    panel.click("Target A");
    let targeted = target_marks_painted(&mut panel, "Target A");
    panel.app().session.execute("transparency.set", &json!({"ids": [a.0], "opacity": 30})).unwrap();
    panel.frame();
    let both = target_marks_painted(&mut panel, "Target A");
    panel.app().session.execute("select.none", &json!({})).unwrap();
    panel.frame();
    let styled = target_marks_painted(&mut panel, "Target A");
    let ring = both.iter().find(|m| (m.0 - 2.8).abs() < 1e-4 && !m.1).expect("the actual inner ring");
    let mark = both.iter().find(|m| m.1).expect("the actual hollow diamond");
    let outer_extent = mark.0 + mark.2 * std::f32::consts::FRAC_1_SQRT_2;
    assert!(outer_extent < ring.0 - ring.2 / 2.0 - 0.5, "the diamond {mark:?} covers the ring {ring:?}");
    assert!((mark.0 - 1.0).abs() < 1e-4);
    assert_eq!(mark.2, ring.2, "the marker retains the theme's thin stroke");
    let alone = styled.iter().find(|m| m.1).expect("the standalone diamond");
    assert!((alone.0 - 2.5).abs() < 1e-4);
    let looks = [&neither, &targeted, &styled, &both];
    for (i, x) in looks.iter().enumerate() {
        for y in &looks[i + 1..] {
            assert_ne!(x, y, "all four actual cell looks differ");
        }
    }
}

/// Hover and accessibility explain the mark without replacing the contextual row name; the same
/// native cell still targets its art, while selecting other art leaves its own appearance intact.
#[test]
fn appearance_marker_names_its_state_and_keeps_targeting_actions() {
    use crate::tests::panel_harness::Panel;
    struct RestoreLanguage(crate::i18n::Lang);
    impl Drop for RestoreLanguage {
        fn drop(&mut self) {
            crate::i18n::set_current(self.0);
        }
    }
    let _language = RestoreLanguage(crate::i18n::current());
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, _, [a, b]) = two_rects();
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.session.execute("transparency.set", &json!({"ids": [a.0], "opacity": 30})).unwrap();
    let mut panel = Panel::new(app, show);
    let idle = "Target appearance: not targeted, additional appearance or transparency";
    let active = "Target appearance: targeted, additional appearance or transparency";
    assert_eq!(panel.description("Target A").as_deref(), Some(idle));
    assert_eq!(panel.description("Target B").as_deref(), Some("Target appearance: not targeted, basic appearance"));
    assert_eq!(panel.toggled("Target A"), Some(craft::behavior::Mixed::Same(false)));
    let before = {
        let app = panel.app();
        (app.session.active().unwrap().selection.clone(), undo_len(&app))
    };
    panel.hover("Target A");
    panel.advance(2.0);
    panel.frame();
    let (shapes, _) = panel.paint_at(1.0);
    assert!(shapes.iter().any(|s| matches!(s, egui::Shape::Text(t) if t.galley.text() == idle)), "the native tooltip explains the mark");
    {
        let app = panel.app();
        assert_eq!((app.session.active().unwrap().selection.clone(), undo_len(&app)), before, "hover changes no selection or history");
    }
    panel.click("Target A");
    assert_eq!(targeted(&panel.app()), (Some(a), vec![a]));
    assert_eq!(panel.description("Target A").as_deref(), Some(active));
    assert_eq!(panel.toggled("Target A"), Some(craft::behavior::Mixed::Same(true)));
    panel.click("Target B");
    assert_eq!(panel.description("Target A").as_deref(), Some(idle));
    assert_eq!(panel.description("Target B").as_deref(), Some("Target appearance: targeted, basic appearance"));
    assert_eq!(panel.toggled("Target B"), Some(craft::behavior::Mixed::Same(true)));
    assert!(target_marks_painted(&mut panel, "Target A").iter().any(|m| m.1), "the appearance stays after targeting other art");
}

/// The marker's native cell retains appearance move and Alt-copy admission and payloads.
#[test]
fn dragging_a_target_circle_moves_or_copies_the_appearance() {
    use crate::tests::panel_harness::Panel;
    let (mut app, layer, [a, b]) = two_rects();
    name_row(&mut app, layer, "Layer");
    name_row(&mut app, a, "A");
    name_row(&mut app, b, "B");
    app.session.execute("transparency.set", &json!({"ids": [a.0], "opacity": 30})).unwrap();
    let mut panel = Panel::new(app, show);
    let opacity = |app: &VectorcraftApp, id: NodeId| app.session.active().unwrap().doc.node(id).unwrap().opacity;
    panel.drag("Target A", "Target B", egui::Modifiers::ALT);
    {
        let app = panel.app();
        assert!((opacity(&app, a) - 0.3).abs() < 1e-6 && (opacity(&app, b) - 0.3).abs() < 1e-6);
    }
    panel.drag("Target B", "Target Layer", egui::Modifiers::NONE);
    let app = panel.app();
    assert!((opacity(&app, layer) - 0.3).abs() < 1e-6 && opacity(&app, b) == 1.0);
}

/// In isolation mode, Delete Selection with a ruler guide selected and no row highlighted deletes
/// nothing outside the isolated art: the guide and the art stay.
#[test]
fn delete_selection_in_isolation_mode_keeps_a_selected_guide_outside_it() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("guide.add", json!({"vertical": false, "pos": 150, "layer": layer.0})).unwrap();
    let a = NodeId(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let b = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let group = NodeId(app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    let _ = app.run("ui.layerDelete", json!({}));
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.ruler_guides().len(), 1, "the guide outside the isolated group stays");
    assert!([layer, group, a, b].iter().all(|id| doc.node(*id).is_some()), "nothing else is deleted");
}

/// The Layers panel beside the Swatches panel, for comparing their footer icons.
fn layers_and_swatches(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    show(app, ui);
    crate::panels::swatches::show(app, ui);
}

/// The texture of the icon drawn inside `rect`, and the part of it the icon shows: icons share packed atlas pages.
fn icon_texture(shapes: &[egui::Shape], rect: egui::Rect) -> (egui::TextureId, egui::Rect) {
    shapes
        .iter()
        .find_map(|shape| match shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() && rect.contains_rect(mesh.calc_bounds()) => {
                let uv: Vec<egui::Pos2> = mesh.vertices.iter().map(|v| v.uv).collect();
                Some((mesh.texture_id, egui::Rect::from_points(&uv)))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no icon drawn in {rect:?}"))
}

/// Create New Layer shows the icon the other panels' new-item buttons show (here New Swatch), and Create New
/// Sublayer shows a different one, so the generic new-item glyph adds a layer rather than a sublayer. A click on
/// each makes a layer directly above the current one and a sublayer inside it.
#[test]
fn the_new_item_icon_makes_a_layer_and_the_sublayer_button_has_its_own() {
    use crate::tests::panel_harness::Panel;

    let (app, layer, _) = two_rects();
    let mut panel = Panel::new(app, layers_and_swatches);
    let (shapes, _) = panel.paint_at(2.0);
    let new_item = icon_texture(&shapes, panel.rect("New Swatch"));
    let new_layer = icon_texture(&shapes, panel.rect("Create New Layer"));
    let new_sublayer = icon_texture(&shapes, panel.rect("Create New Sublayer"));
    assert_eq!(new_layer, new_item, "Create New Layer shows the new-item icon");
    assert_ne!(new_sublayer, new_item, "Create New Sublayer does not show the new-item icon");

    panel.click("Create New Layer");
    let added = {
        let app = panel.app();
        let doc = &app.session.active().unwrap().doc;
        let ids: Vec<NodeId> = doc.layers.iter().map(|l| l.id).collect();
        assert_eq!(ids.len(), 2, "a top-level layer is added");
        assert_eq!(ids[0], layer, "directly above the current layer");
        assert!(doc.node(layer).unwrap().children().into_iter().flatten().all(|c| !c.is_layer()), "and not inside it");
        ids[1]
    };
    panel.click("Create New Sublayer");
    let app = panel.app();
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(doc.layers.len(), 2, "no top-level layer is added");
    assert!(doc.node(added).unwrap().children().into_iter().flatten().any(|c| c.is_layer()), "a sublayer goes inside the current layer");
}
