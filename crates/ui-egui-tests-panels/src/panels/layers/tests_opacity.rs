//! The Opacity control that Show Opacity in the panel's menu puts under Search All.

use craft::ui::contract::Role;
use egui::Modifiers;

use super::tests::{name_row, rows_of, two_rects, undo_len};
use super::*;
use crate::tests::panel_harness::Panel;

include!("../../../../ui-egui/src/tests/support/panels/layers/tests_columns.rs");

/// [`rig`] with Show Opacity on.
fn opacity_rig(locked: [bool; 3]) -> (Panel, [NodeId; 3]) {
    let (mut panel, rows) = rig(locked);
    panel.app().run("ui.layers.showOpacity", json!({"on": true})).unwrap();
    panel.frame();
    (panel, rows)
}

/// The opacity in percent of each of `rows`.
fn percents(panel: &Panel, rows: [NodeId; 3]) -> [i64; 3] {
    let app = panel.app();
    let doc = &app.session.active().unwrap().doc;
    rows.map(|id| (f64::from(doc.node(id).unwrap().opacity) * 100.0).round() as i64)
}

/// Clicks the row named `first`, then the others with Shift.
fn highlight(panel: &mut Panel, first: &str, others: &[&str]) {
    panel.click_role(first, Role::TREE_ITEM);
    for name in others {
        panel.click_role_with(name, Role::TREE_ITEM, Modifiers::SHIFT);
    }
}

/// The text of the control's number field, empty when it is blank.
fn field(panel: &Panel) -> String {
    panel.value_role("Opacity", Role::SPIN_BUTTON).unwrap_or_default()
}

/// The control is off by default. The menu's command shows it between the Filter button and the rows, and hides it again.
#[test]
fn show_opacity_puts_the_control_between_the_search_and_the_rows() {
    let (mut panel, _) = rig([false; 3]);
    assert!(!panel.shows_role("Opacity", Role::SLIDER));
    let shown = panel.app().run("ui.layers.showOpacity", json!({})).unwrap();
    assert_eq!(shown, json!({"on": true}));
    panel.frame();
    let slider = panel.rect_role("Opacity", Role::SLIDER);
    assert!(panel.rect_role("Filter", Role::BUTTON).bottom() <= slider.top());
    assert!(slider.bottom() <= panel.rect_role("Base", Role::TREE_ITEM).top());
    for bad in [json!({"on": "yes"}), json!({"on": null}), json!({"onn": true}), json!(false), json!([])] {
        let refused = panel.app().run("ui.layers.showOpacity", bad.clone());
        assert!(refused.is_err(), "{bad}");
        assert!(panel.app().ui.layers_panel.show_opacity, "a refused value changes nothing: {bad}");
    }
    panel.app().run("ui.layers.showOpacity", json!(null)).unwrap();
    panel.frame();
    assert!(!panel.shows_role("Opacity", Role::SLIDER));
}

/// A typed value goes to every highlighted row as one undo step, a layer's to the layer and not to its art. The same
/// value again adds no step.
#[test]
fn a_typed_value_sets_the_highlighted_rows_in_one_step() {
    for (first, others, set) in [("Base", &[][..], [40, 100, 100]), ("B", &["A"][..], [100, 40, 40])] {
        let (mut panel, rows) = opacity_rig([false; 3]);
        highlight(&mut panel, first, others);
        assert_eq!(field(&panel), "100%", "{first}");
        let steps = undo_len(&panel.app());
        panel.type_into("Opacity", "40");
        assert_eq!(percents(&panel, rows), set, "{first}");
        assert_eq!(undo_len(&panel.app()), steps + 1, "{first}: one undo step");
        panel.type_into("Opacity", "40");
        assert_eq!(undo_len(&panel.app()), steps + 1, "{first}: the value it has adds no step");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(percents(&panel, rows), [100; 3], "{first}");
    }
}

/// Clicking another row commits the typed value to the row that was highlighted when it was typed.
#[test]
fn clicking_another_row_commits_opacity_to_the_previous_row() {
    let (mut panel, rows) = opacity_rig([false; 3]);
    highlight(&mut panel, "A", &[]);
    let steps = undo_len(&panel.app());
    panel.click_at(panel.rect_role("Opacity", Role::SPIN_BUTTON).center());
    panel.key(egui::Key::A, Modifiers::COMMAND);
    panel.type_text("40");
    assert_eq!(undo_len(&panel.app()), steps);
    panel.click_role("B", Role::TREE_ITEM);
    assert_eq!(percents(&panel, rows), [100, 100, 40]);
    assert_eq!(undo_len(&panel.app()), steps + 1);
    assert_eq!(rows_of(&panel.app()), vec![rows[1]]);
}

/// Rows with different opacities leave the field blank, and a value gives them all the same one.
#[test]
fn rows_that_differ_leave_the_field_blank() {
    let (mut panel, rows) = opacity_rig([false; 3]);
    panel.app().run("transparency.set", json!({"ids": [rows[1].0], "opacity": 30})).unwrap();
    highlight(&mut panel, "B", &[]);
    assert_eq!(field(&panel), "30%");
    highlight(&mut panel, "B", &["A"]);
    assert_eq!(field(&panel), "");
    panel.type_into("Opacity", "60");
    assert_eq!(percents(&panel, rows), [100, 60, 60]);
    assert_eq!(field(&panel), "60%");
}

/// A drag of the slider shows on the art before the release, and the whole drag is one undo step.
#[test]
fn a_slider_drag_is_one_undo_step() {
    let (mut panel, rows) = opacity_rig([false; 3]);
    highlight(&mut panel, "A", &[]);
    let steps = undo_len(&panel.app());
    panel.drag_hold_role("Opacity", Role::SLIDER, egui::vec2(-10.0, 0.0));
    let held = percents(&panel, rows);
    assert!(held[2] < 100, "the drag shows on the art: {held:?}");
    assert_eq!(undo_len(&panel.app()), steps, "the drag is not over");
    panel.release();
    assert_eq!(percents(&panel, rows), held);
    assert_eq!(undo_len(&panel.app()), steps + 1);
}

/// A locked or hidden row alone dims the control. Beside an editable one it keeps its value.
#[test]
fn locked_and_hidden_rows_keep_their_opacity() {
    for locked in [true, false] {
        let (mut panel, rows) = opacity_rig([false, locked, false]);
        if !locked {
            panel.app().session.execute("layer.setProps", &json!({"ids": [rows[1].0], "visible": false})).unwrap();
        }
        highlight(&mut panel, "B", &[]);
        assert_eq!(rows_of(&panel.app()), vec![rows[1]]);
        assert!(!panel.enabled_role("Opacity", Role::SLIDER), "locked={locked}");
        highlight(&mut panel, "B", &["A"]);
        let highlighted = rows_of(&panel.app());
        assert!(highlighted.len() == 2 && rows[1..].iter().all(|id| highlighted.contains(id)), "locked={locked}");
        assert!(panel.enabled_role("Opacity", Role::SLIDER), "locked={locked}");
        panel.type_into("Opacity", "20");
        assert_eq!(percents(&panel, rows), [100, 100, 20], "locked={locked}");
    }
}

/// With Show Opacity on, Search All keeps typing and Backspace in the filter.
#[test]
fn search_keeps_the_keys_with_show_opacity_on() {
    let (mut panel, [_, b, a]) = opacity_rig([false; 3]);
    name_row(&mut panel.app(), b, "Birch");
    name_row(&mut panel.app(), a, "Bishop");
    highlight(&mut panel, "Birch", &["Bishop"]);
    let highlighted = rows_of(&panel.app());
    assert!(highlighted.len() == 2 && highlighted.contains(&b) && highlighted.contains(&a));
    let before = panel.app().session.active().unwrap().doc.clone();

    let check = |panel: &Panel, text: &str, bishop_listed: bool| {
        let app = panel.app();
        assert_eq!(app.ui.layers_ui.filter.name, text);
        assert_eq!(rows_of(&app), highlighted);
        assert!(app.session.active().unwrap().doc == before);
        assert!(panel.shows_role("Birch", Role::TREE_ITEM));
        assert_eq!(panel.shows_role("Bishop", Role::TREE_ITEM), bishop_listed);
    };
    panel.click_role("Search layers", Role::TEXT_INPUT);
    panel.type_text("Bir");
    check(&panel, "Bir", false);
    panel.key(egui::Key::Backspace, Modifiers::NONE);
    check(&panel, "Bi", true);
}

/// With no row highlighted the control sets the selected or targeted art, and with none of it the current layer.
/// Highlighted rows come before both.
#[test]
fn with_no_row_highlighted_the_control_sets_the_selection_or_the_current_layer() {
    let (mut panel, rows) = opacity_rig([false; 3]);
    let [base, b, a] = rows;
    let mut set = [100; 3];
    for (command, params, row) in [
        ("layer.highlight", json!({"ids": []}), 0),
        ("select.set", json!({"ids": [a.0]}), 2),
        ("layer.target", json!({"id": base.0}), 0),
        ("layer.highlight", json!({"ids": [b.0]}), 1),
    ] {
        panel.app().run(command, params).unwrap();
        set[row] -= 10;
        panel.type_into("Opacity", &set[row].to_string());
        assert_eq!(percents(&panel, rows), set, "{command}");
    }
}

/// With only a ruler guide selected and no row highlighted, the opacity control is dimmed.
#[test]
fn a_selected_ruler_guide_dims_the_opacity_control() {
    let (mut panel, _) = opacity_rig([false; 3]);
    panel.app().run("guide.add", json!({"vertical": false, "pos": 150})).unwrap();
    panel.app().run("layer.highlight", json!({"ids": []})).unwrap();
    panel.frame();
    assert!(rows_of(&panel.app()).is_empty());
    assert!(panel.enabled_role("Opacity", Role::SLIDER));

    let selected = panel.app().run("guide.select", json!({"indexes": [0]})).unwrap();
    assert_eq!(selected, json!({"selected": [0]}));
    assert!(rows_of(&panel.app()).is_empty());
    assert!(panel.app().session.active().unwrap().selection.subjects().is_empty());
    panel.frame();
    assert!(!panel.enabled_role("Opacity", Role::SLIDER));
}

/// While an opacity mask is edited the control sets the masked object, as the Transparency panel does, until a row of
/// the mask's art is highlighted. The entry that stands for the mask is not such a row.
#[test]
fn mask_editing_sets_the_masked_object_or_the_highlighted_mask_art() {
    let (mut app, base, [a, _]) = two_rects();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.run("transparency.makeOpacityMask", json!({})).unwrap();
    let art = app.run("shape.ellipse", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();
    let art = NodeId(art["id"].as_u64().unwrap());
    let mask = app.session.active().unwrap().doc.mask_edit.expect("the mask is edited");
    app.run("ui.layers.showOpacity", json!({"on": true})).unwrap();
    let mut panel = Panel::new(app, show);
    let rows = [base, a, art];
    for (row, typed, set) in [(a, "70", [100, 70, 100]), (mask.layer, "60", [100, 60, 100]), (art, "50", [100, 60, 50])] {
        panel.app().run("layer.highlight", json!({"ids": [row.0]})).unwrap();
        panel.type_into("Opacity", typed);
        assert_eq!(percents(&panel, rows), set, "{row:?}");
    }
    // The masked object locked: only the mask's art takes a value.
    panel.app().session.execute("layer.setProps", &json!({"ids": [a.0], "locked": true})).unwrap();
    panel.frame();
    assert!(panel.enabled_role("Opacity", Role::SLIDER));
    panel.app().run("layer.highlight", json!({"ids": []})).unwrap();
    panel.frame();
    assert!(!panel.enabled_role("Opacity", Role::SLIDER));
}

#[test]
fn mask_editing_shows_and_sets_the_opacity_of_a_compound_path_member() {
    let (mut app, _, [member, other]) = two_rects();
    app.run("select.set", json!({"ids": [member.0, other.0]})).unwrap();
    let compound = app.run("object.compoundPath.make", json!({})).unwrap();
    let compound = NodeId(compound["id"].as_u64().unwrap());
    app.run("object.setProps", json!({"ids": [member.0], "opacity": 70})).unwrap();
    app.run("transparency.makeOpacityMask", json!({"ids": [member.0]})).unwrap();
    let art = app.run("shape.ellipse", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();
    let art = NodeId(art["id"].as_u64().unwrap());
    app.run("layer.highlight", json!({"ids": []})).unwrap();
    app.run("appearance.setActiveItem", json!({"index": 0})).unwrap();
    app.run("ui.layers.showOpacity", json!({"on": true})).unwrap();
    let mut panel = Panel::new(app, show);
    let rows = [compound, member, art];
    assert_eq!(field(&panel), "70%");
    panel.type_into("Opacity", "40");
    assert_eq!(field(&panel), "40%");
    assert_eq!(percents(&panel, rows), [100, 40, 100]);
}

/// A typed value keeps two decimals, so one under half a percent does not become 0.
#[test]
fn a_typed_value_keeps_its_decimals() {
    let (mut panel, rows) = opacity_rig([false; 3]);
    highlight(&mut panel, "A", &[]);
    panel.type_into("Opacity", "0.4");
    let opacity = panel.app().session.transparency_info_of(&[rows[2]]).opacity;
    assert_eq!(opacity, Some(0.4));
}

/// A field cleared before Enter sets nothing, also where it shows a rounded value or rows that differ.
#[test]
fn a_cleared_field_sets_nothing() {
    let (mut panel, rows) = opacity_rig([false; 3]);
    panel.app().run("transparency.set", json!({"ids": [rows[1].0], "opacity": 33.333})).unwrap();
    let before = panel.app().session.active().unwrap().doc.clone();
    let steps = undo_len(&panel.app());
    for others in [&[][..], &["A"][..]] {
        highlight(&mut panel, "B", others);
        panel.click_at(panel.rect_role("Opacity", Role::SPIN_BUTTON).center());
        panel.key(egui::Key::A, Modifiers::COMMAND);
        panel.type_text("5");
        panel.key(egui::Key::Backspace, Modifiers::NONE);
        panel.key(egui::Key::Enter, Modifiers::NONE);
        assert_eq!(undo_len(&panel.app()), steps, "{others:?}");
        assert!(panel.app().session.active().unwrap().doc == before, "{others:?}");
    }
}

/// Art that a graph draws from a design dims the control, as `transparency.set` leaves it out.
#[test]
fn art_drawn_from_a_graph_design_dims_the_control() {
    let (mut app, base, [a, _]) = two_rects();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.run("graph.design", json!({"new": "Frame"})).unwrap();
    let data = json!({"type": "column", "x": 20, "y": 20, "width": 100, "height": 80, "csv": ",2024\nQ1,3\nQ2,5"});
    let graph = app.run("graph.create", data).unwrap()["id"].clone();
    app.run("graph.column", json!({"id": graph, "seriesIndexes": [0], "design": "Frame"})).unwrap();
    let mut art = None;
    let doc = app.session.active().unwrap().doc.clone();
    doc.walk(|n| {
        if art.is_none() && doc.is_graph_design_art(n.id) {
            art = Some(n.id);
        }
    });
    let art = art.expect("the graph draws the design");
    app.run("ui.layers.showOpacity", json!({"on": true})).unwrap();
    app.run("layer.highlight", json!({"ids": [art.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.enabled_role("Opacity", Role::SLIDER));
    panel.app().run("layer.highlight", json!({"ids": [art.0, base.0]})).unwrap();
    panel.type_into("Opacity", "40");
    assert_eq!(field(&panel), "40%", "it shows the row it set");
}

/// The control sets the picked points of a highlighted gradient mesh, also with another object selected, and shows
/// their opacity as the pick changes.
#[test]
fn picked_points_of_a_highlighted_mesh_take_the_opacity() {
    let (mut app, _, [mesh, other]) = two_rects();
    app.run("select.set", json!({"ids": [mesh.0]})).unwrap();
    app.run("object.mesh.create", json!({"rows": 2, "cols": 2})).unwrap();
    app.run("object.mesh.setPointColor", json!({"id": mesh.0, "index": 1, "opacity": 0.3})).unwrap();
    app.run("select.set", json!({"ids": [mesh.0, other.0]})).unwrap();
    app.session.select_tool("eyedropper", vectorcraft_engine::ViewInfo::default()).unwrap();
    app.run("layer.highlight", json!({"ids": [mesh.0]})).unwrap();
    app.run("ui.layers.showOpacity", json!({"on": true})).unwrap();
    let mut panel = Panel::new(app, show);
    for (index, before, typed) in [(0, "100%", "25"), (1, "30%", "60")] {
        panel.app().session.set_tool_option("meshPoints", &json!([{"id": mesh.0, "index": index}]));
        panel.frame();
        assert_eq!(field(&panel), before, "point {index}");
        panel.type_into("Opacity", typed);
        assert_eq!(field(&panel), format!("{typed}%"), "point {index}");
    }
    let whole = panel.app().session.active().unwrap().doc.node(mesh).unwrap().opacity;
    assert_eq!(whole, 1.0, "the mesh keeps its own opacity");
}

/// With a mesh and a rectangle highlighted, the control sets both objects and leaves the picked points alone.
#[test]
fn a_highlighted_rectangle_and_mesh_take_whole_object_opacity() {
    let (mut app, base, [mesh, other]) = two_rects();
    app.run("select.set", json!({"ids": [mesh.0]})).unwrap();
    app.run("object.mesh.create", json!({"rows": 2, "cols": 2})).unwrap();
    app.run("object.mesh.setPointColor", json!({"id": mesh.0, "index": 1, "opacity": 0.3})).unwrap();
    app.session.select_tool("eyedropper", vectorcraft_engine::ViewInfo::default()).unwrap();
    app.run("layer.highlight", json!({"ids": [mesh.0, other.0]})).unwrap();
    app.session.set_tool_option("meshPoints", &json!([{"id": mesh.0, "index": 0}, {"id": mesh.0, "index": 1}]));
    assert_eq!(app.session.mesh_points_picked_on(&[mesh]), Some(vec![(mesh, vec![0, 1])]));
    app.run("ui.layers.showOpacity", json!({"on": true})).unwrap();
    let mut panel = Panel::new(app, show);
    assert_eq!(field(&panel), "100%");
    panel.type_into("Opacity", "40");
    assert_eq!(percents(&panel, [base, mesh, other]), [100, 40, 40]);
    let app = panel.app();
    let node = app.session.active().unwrap().doc.node(mesh).unwrap();
    let vectorcraft_doc::NodeKind::Mesh(grid) = &node.kind else { panic!("expected a gradient mesh") };
    assert_eq!([grid.points[0].opacity, grid.points[1].opacity], [1.0, 0.3]);
}
