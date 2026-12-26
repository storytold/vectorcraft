//! The Layers panel in the dock scrolls to the row a command asks for and opens the name field on it, docked and
//! floating: the dock runs a panel once to measure it before the run that shows it.

use egui::accesskit::Role;

use super::*;

/// The name of the row the tests look for, the bottom one of the list.
const LOCATED: &str = "Located artwork";
/// More rows than the Layers panel shows at once.
const ROWS: usize = 120;

fn bounds(node: &egui::accesskit::Node) -> Option<Rect> {
    node.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
}

/// The bounds of every node of `role` named `label` in the last frame.
pub(super) fn all_named(h: &Harness, label: &str, role: Role) -> Vec<Rect> {
    h.nodes.iter().filter(|(_, n)| n.role() == role && n.label() == Some(label)).filter_map(|(_, n)| bounds(n)).collect()
}

/// The bounds of the one node of `role` named `label` in the last frame.
#[track_caller]
pub(super) fn one_named(h: &Harness, label: &str, role: Role) -> Rect {
    let found = all_named(h, label, role);
    assert_eq!(found.len(), 1, "one {role:?} is named {label:?}: {found:?}");
    found[0]
}

/// The footer's Locate button, which is named Locate Object or Locate Layer.
fn footer_locate(h: &Harness) -> Rect {
    let found = ["Locate Object", "Locate Layer"].map(|label| all_named(h, label, Role::Button)).concat();
    assert_eq!(found.len(), 1, "the Layers panel's footer has one Locate button: {found:?}");
    found[0]
}

/// Whether the middle of the located row is between the Layers panel's tab and its footer.
fn row_in_view(h: &Harness) -> bool {
    let (tab, footer) = (h.tab("layers").expect("the Layers tab is drawn"), footer_locate(h));
    let shown = |row: Rect| row.right() > tab.left() && row.left() < footer.right() && (tab.bottom()..footer.top()).contains(&row.center().y);
    h.nodes.iter().filter(|(_, n)| n.label() == Some(LOCATED)).filter_map(|(_, n)| bounds(n)).any(shown)
}

/// The Layers panel in front over a layer of [`ROWS`] objects, opened, with the bottom object named [`LOCATED`] and
/// nothing selected; and that object's id.
fn objects() -> (Harness, u64) {
    let mut h = Harness::new();
    let bottom = h.app.run("shape.rectangle", json!({"x": 0, "y": 10, "width": 10, "height": 10})).unwrap();
    let bottom = bottom["id"].as_u64().expect("shape.rectangle answers the new object's id");
    for i in 1..ROWS {
        h.app.run("shape.rectangle", json!({"x": i, "y": 10, "width": 10, "height": 10})).unwrap();
    }
    h.app.run("layer.setProps", json!({"ids": [bottom], "name": LOCATED})).unwrap();
    h.app.run("select.none", json!({})).unwrap();
    let layer = h.app.session.active().unwrap().doc.layers[0].id;
    h.app.session.active_mut().unwrap().layers_open.set(layer, true);
    h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    h.frames(6);
    assert!(!row_in_view(&h), "the bottom row starts outside the list's view");
    (h, bottom)
}

/// Picks `item` from the menu behind the Panel Menu button beside the Layers tab.
fn pick_in_panel_menu(h: &mut Harness, item: &str) {
    let tab = h.tab("layers").expect("the Layers tab is drawn");
    let menu = all_named(h, "Panel Menu", Role::Button)
        .into_iter()
        .filter(|r| r.left() > tab.left() && tab.y_range().contains(r.center().y))
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .expect("the Layers group has a Panel Menu button");
    h.click(menu.center());
    h.frames(2);
    h.click(one_named(h, item, Role::MenuItem).center());
    h.frames(6);
}

/// Locate Object in the panel's menu scrolls the docked list to the selected object's row.
#[test]
fn the_panel_menus_locate_object_scrolls_the_docked_list() {
    let (mut h, bottom) = objects();
    h.app.run("select.set", json!({"ids": [bottom]})).unwrap();
    h.frames(3);
    assert!(!row_in_view(&h), "selecting the object on the canvas scrolls nothing");
    pick_in_panel_menu(&mut h, "Locate Object");
    assert!(row_in_view(&h), "Locate Object shows the selected object's row");
}

/// The panel's menu scrolls the list of a floating Layers panel too.
#[test]
fn the_panel_menus_locate_object_scrolls_a_floating_list() {
    let (mut h, bottom) = objects();
    h.app.run("window.panel.float", json!({"panel": "layers"})).unwrap();
    h.app.run("select.set", json!({"ids": [bottom]})).unwrap();
    h.frames(6);
    assert!(!row_in_view(&h), "the bottom row is outside the floating list's view");
    pick_in_panel_menu(&mut h, "Locate Object");
    assert!(row_in_view(&h), "Locate Object shows the selected object's row");
}

/// The footer's Locate Object button scrolls the docked list, as its menu row does.
#[test]
fn the_footers_locate_object_scrolls_the_docked_list() {
    let (mut h, bottom) = objects();
    h.app.run("select.set", json!({"ids": [bottom]})).unwrap();
    h.frames(3);
    h.click(footer_locate(&h).center());
    h.frames(6);
    assert!(row_in_view(&h), "Locate Object shows the selected object's row");
}

/// With Locate Selected Objects on, a selection made outside the panel scrolls the docked list to its row.
#[test]
fn locate_selected_objects_scrolls_the_docked_list() {
    let (mut h, bottom) = objects();
    h.app.ui.layers_panel.locate_selected = true;
    h.frames(3);
    h.app.run("select.set", json!({"ids": [bottom]})).unwrap();
    h.frames(6);
    assert!(row_in_view(&h), "the list follows the selection");
}

/// With Show Layers Only on, Locate Layer in the panel's menu scrolls the docked list to the selected art's layer.
#[test]
fn the_panel_menus_locate_layer_scrolls_the_docked_list() {
    let mut h = Harness::new();
    let art = h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
    let bottom = h.app.session.active().unwrap().doc.layers[0].id;
    h.app.run("layer.setProps", json!({"ids": [bottom.0], "name": LOCATED})).unwrap();
    for _ in 1..ROWS {
        h.app.run("layer.new", json!({})).unwrap();
    }
    h.app.ui.layers_panel.layers_only = true;
    h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    h.app.run("select.set", json!({"ids": [art]})).unwrap();
    // The new layers are above the first one, which the list may already show for the selection.
    let top = h.app.session.active().unwrap().doc.layers.last().unwrap().id;
    h.app.session.active_mut().unwrap().layers_reveal = Some(vectorcraft_engine::LayersReveal::Row(top));
    h.frames(6);
    assert!(!row_in_view(&h), "the bottom layer is outside the list's view");
    pick_in_panel_menu(&mut h, "Locate Layer");
    assert!(row_in_view(&h), "Locate Layer shows the layer of the selected art");
}

/// Rename (`ui.rename`) opens the name field on the row in the docked list, with the key focus in it.
#[test]
fn rename_opens_the_name_field_in_the_docked_list() {
    let (mut h, bottom) = objects();
    h.app.run("ui.rename", json!({"id": bottom})).unwrap();
    h.frames(6);
    assert!(row_in_view(&h), "the renamed row is in view");
    assert!(h.text_field(LOCATED).is_some(), "the name field is open on the row");
    let focused = h.focused_node().map(|n| (n.role(), n.label()));
    assert_eq!(focused, Some((Role::TextInput, Some(LOCATED))), "typing goes to the name field");
}
