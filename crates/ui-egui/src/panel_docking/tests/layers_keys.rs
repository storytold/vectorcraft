//! Which part of the window has the arrow keys, Delete, Enter and F2 after a click in the docked Layers panel, with the
//! preference `arrowKeysNudgeAfterLayersClick` off and on.

use egui::accesskit::Role;
use egui::{Key, Modifiers};
use vectorcraft_doc::NodeId;

use super::layers_locate::one_named;
use super::*;

include!("../../tests/support/panel_docking/tests/layers_keys.rs");

/// A press on a panel that floats over the Layers panel is a press outside it: Delete goes back to the selected art.
#[test]
fn a_press_on_a_panel_over_the_layers_panel_ends_the_rows_delete() {
    let (mut h, art) = scene(true);
    let float_at = |h: &mut Harness, x: f32, y: f32| {
        h.app.run("window.panel.float", json!({"panel": "color", "x": x, "y": y, "width": 260, "height": 200})).unwrap();
        h.frames(6);
    };
    float_at(&mut h, 300.0, 300.0);
    click_name(&mut h, "B", Modifiers::NONE);
    let rows = one_named(&h, "Upper", Role::TreeItem).union(one_named(&h, "A", Role::TreeItem));
    float_at(&mut h, rows.left(), rows.top());
    assert_eq!(h.app.ui.layers_ui.handed(), Some(true), "Delete is the rows'");
    let tab = h.tab("color").expect("the floating Color panel shows its tab");
    assert!(rows.contains(tab.center()), "the Color panel's tab {tab:?} is over the rows {rows:?}");
    click_at(&mut h, tab.center(), Modifiers::NONE);
    assert_eq!(h.app.ui.layers_ui.handed(), None, "Delete is the canvas's again");
    select(&mut h, &[art.a]);
    h.press(Key::Delete, Modifiers::NONE);
    h.frames(2);
    assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [false, true, true]);
}

/// While type is edited, a press on the canvas ends what a click on a name gave Delete, although typing has the keys.
#[test]
fn a_press_on_the_canvas_during_a_type_edit_ends_the_rows_delete() {
    let (mut h, _) = scene(true);
    let text = h.app.run("text.create", json!({"x": 100, "y": 200, "text": "HHHH", "size": 36})).unwrap()["id"].as_u64().unwrap();
    select(&mut h, &[NodeId(text)]);
    h.app.select_tool("type");
    h.frames(2);
    click_name(&mut h, "B", Modifiers::NONE);
    h.app.session.set_tool_option("textSelection", &json!({"editing": text, "anchor": 4, "caret": 4}));
    h.frames(6);
    assert!(h.app.session.tool_wants_text(), "the type is being edited");
    assert_eq!(h.app.ui.layers_ui.handed(), Some(true), "Delete is the rows' until a press outside the panel");
    let at = h.app.canvas_view().expect("the canvas was drawn").to_screen(craft_geom::Point::new(120.0, 190.0));
    click_at(&mut h, at, Modifiers::NONE);
    assert_eq!(h.app.ui.layers_ui.handed(), None);
}

/// After a click on a selection square, Delete and Backspace delete the selected art until Tab gives the rows the
/// keys: then they delete the highlighted row and leave the art selected elsewhere. The art is on the highlighted row's
/// layer, as selecting art on another layer makes that layer current and ends the highlight.
#[test]
fn tab_into_the_rows_gives_them_delete_after_a_click_that_selected_art() {
    for on in [false, true] {
        for key in [Key::Delete, Key::Backspace] {
            for tab in [false, true] {
                let (mut h, art) = scene(on);
                click_name(&mut h, "B", Modifiers::NONE);
                click_cell(&mut h, "Select art of B", Modifiers::NONE);
                select(&mut h, &[art.a]);
                assert_eq!(h.app.ui.layers_ui.handed(), Some(false), "on: {on}, the click leaves {key:?} to the selected art");
                if tab {
                    tab_into_the_rows(&mut h);
                    assert_eq!(h.app.ui.layers_ui.handed(), None, "on: {on}, Tab ends what the click decided");
                }
                assert_eq!((highlighted(&h), selected(&h)), (vec![art.b], vec![art.a]), "on: {on}, tab: {tab}, the highlight and the art stay");
                h.press(key, Modifiers::NONE);
                h.frames(2);
                assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [tab, !tab, true], "on: {on}, tab: {tab}, {key:?}");
            }
        }
    }
}
