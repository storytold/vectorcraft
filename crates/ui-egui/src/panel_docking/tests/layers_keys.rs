//! Which part of the window has the arrow keys, Delete, Enter and F2 after a click in the docked Layers panel, with the
//! preference `arrowKeysNudgeAfterLayersClick` off and on.

use egui::accesskit::Role;
use egui::{Key, Modifiers};
use vectorcraft_doc::NodeId;

use super::layers_locate::all_named;
use super::*;

/// The art of the drawing: A and B on the layer Base, C on the layer Upper above it. The rows are, top down, Upper, C,
/// Base, B and A.
struct Art {
    a: NodeId,
    b: NodeId,
    c: NodeId,
}

/// The Layers panel in front over [`Art`] with both layers open, nothing selected and the preference `on`.
fn scene(on: bool) -> (Harness, Art) {
    let mut h = Harness::new();
    let rect = |h: &mut Harness, name: &str, x: f64| {
        let id = h.app.run("shape.rectangle", json!({"x": x, "y": 40, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        h.app.run("layer.setProps", json!({"ids": [id], "name": name})).unwrap();
        NodeId(id)
    };
    let a = rect(&mut h, "A", 20.0);
    let b = rect(&mut h, "B", 60.0);
    h.app.run("layer.new", json!({"name": "Upper", "top": true})).unwrap();
    let c = rect(&mut h, "C", 100.0);
    let layers: Vec<NodeId> = h.app.session.active().unwrap().doc.layers.iter().map(|layer| layer.id).collect();
    h.app.run("layer.setProps", json!({"ids": [layers[0].0], "name": "Base"})).unwrap();
    for layer in layers {
        h.app.session.active_mut().unwrap().layers_open.set(layer, true);
    }
    h.app.run("select.none", json!({})).unwrap();
    h.app.run("prefs.set", json!({"key": "arrowKeysNudgeAfterLayersClick", "value": on})).unwrap();
    h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    h.frames(6);
    (h, Art { a, b, c })
}

/// Clicks at `at` with `mods` held, then waits until another click there is no double click.
fn click_at(h: &mut Harness, at: Pos2, mods: Modifiers) {
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: mods };
    h.frame(vec![Event::ModifiersChanged(mods), Event::PointerMoved(at)]);
    h.frame(vec![button(true)]);
    h.frame(vec![button(false)]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    h.frames(20);
}

/// Clicks the row named `name` on its name, with `mods` held.
fn click_name(h: &mut Harness, name: &str, mods: Modifiers) {
    let row = all_named(h, name, Role::TreeItem).pop().unwrap_or_else(|| panic!("the panel lists {name}"));
    click_at(h, row.center(), mods);
}

/// Clicks the target circle or the selection square named `name`, with `mods` held.
fn click_cell(h: &mut Harness, name: &str, mods: Modifiers) {
    let cell = all_named(h, name, Role::Button).pop().unwrap_or_else(|| panic!("the panel shows {name}"));
    click_at(h, cell.center(), mods);
}

fn select(h: &mut Harness, ids: &[NodeId]) {
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    h.app.run("select.set", json!({"ids": ids})).unwrap();
    h.frames(2);
}

fn there(h: &Harness, id: NodeId) -> bool {
    h.app.session.active().unwrap().doc.node(id).is_some()
}

/// The top edge of object `id`.
fn top(h: &Harness, id: NodeId) -> f64 {
    h.app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().y0
}

/// Whether object `id` moved down from `from` by `steps` keyboard increments.
fn moved(h: &Harness, id: NodeId, from: f64, steps: f64) -> bool {
    (top(h, id) - from - steps * h.app.session.prefs.keyboard_increment).abs() < 1e-6
}

fn selected(h: &Harness) -> Vec<NodeId> {
    let mut ids = h.app.session.active().unwrap().selection.objects.clone();
    ids.sort_by_key(|id| id.0);
    ids
}

fn highlighted(h: &Harness) -> Vec<NodeId> {
    h.app.session.active().unwrap().highlighted_rows()
}

fn undo_steps(h: &Harness) -> usize {
    h.app.session.active().unwrap().history.undo.len()
}

/// Whether the panel shows the name field of the row named `name`.
fn naming(h: &Harness, name: &str) -> bool {
    h.nodes.iter().any(|(_, n)| n.supports_action(egui::accesskit::Action::SetValue) && n.value() == Some(name))
}

/// A click that selects art, on a selection square, on a target circle or with Alt on a layer's name, leaves the arrow
/// keys with the canvas although the rows had them, and although that layer was the highlighted one: they nudge the
/// art, by ten increments with Shift, and the highlight stays.
#[test]
fn arrow_keys_nudge_the_art_a_click_in_the_panel_selected() {
    type Click = fn(&mut Harness);
    type Chosen = fn(&Art) -> Vec<NodeId>;
    let clicks: [(&str, Click, Chosen); 4] = [
        ("a selection square", |h| click_cell(h, "Select art of A", Modifiers::NONE), |art| vec![art.a]),
        ("a target circle", |h| click_cell(h, "Target A", Modifiers::NONE), |art| vec![art.a]),
        ("Alt on a layer's name", |h| click_name(h, "Base", Modifiers::ALT), |art| vec![art.a, art.b]),
        (
            "a range of selection squares",
            |h| {
                click_cell(h, "Select art of A", Modifiers::NONE);
                click_cell(h, "Select art of B", Modifiers::SHIFT);
            },
            |art| vec![art.a, art.b],
        ),
    ];
    for (what, click, chosen) in clicks {
        let (mut h, art) = scene(false);
        click_name(&mut h, "Base", Modifiers::NONE);
        assert!(h.app.ui.layers_ui.focused, "{what}: the click on a name gives the rows the keys");
        click(&mut h);
        let chosen = chosen(&art);
        assert_eq!(selected(&h), chosen, "{what} selects the art");
        assert!(!h.app.ui.layers_ui.focused, "{what} takes the keys from the rows");
        let (rows, other) = (highlighted(&h), top(&h, art.c));
        let from: Vec<f64> = chosen.iter().map(|id| top(&h, *id)).collect();
        h.press(Key::ArrowDown, Modifiers::NONE);
        for (id, from) in chosen.iter().zip(&from) {
            assert!(moved(&h, *id, *from, 1.0), "{what}: Down nudges {id:?}");
        }
        h.press(Key::ArrowDown, Modifiers::SHIFT);
        for (id, from) in chosen.iter().zip(&from) {
            assert!(moved(&h, *id, *from, 11.0), "{what}: Shift+Down nudges {id:?} ten increments");
        }
        assert!(moved(&h, art.c, other, 0.0), "{what}: the other art stays");
        assert_eq!(highlighted(&h), rows, "{what}: the highlight stays");
    }
}

/// Alt with an arrow after a click on a selection square copies the art, as on the canvas.
#[test]
fn alt_arrow_after_a_selection_square_click_copies_the_art() {
    let (mut h, art) = scene(false);
    click_cell(&mut h, "Select art of A", Modifiers::NONE);
    let (count, from) = (h.app.session.active().unwrap().doc.node_count(), top(&h, art.a));
    h.press(Key::ArrowDown, Modifiers::ALT);
    assert_eq!(h.app.session.active().unwrap().doc.node_count(), count + 1, "Alt+Down makes a copy");
    assert!(moved(&h, art.a, from, 0.0), "the original stays");
}

/// After a click on a name, Down moves the highlight to the next row and the selected art stays; with the preference
/// on it nudges the art and the highlight stays.
#[test]
fn the_preference_decides_what_arrow_keys_do_after_a_click_on_a_name() {
    for on in [false, true] {
        let (mut h, art) = scene(on);
        select(&mut h, &[art.c]);
        click_name(&mut h, "B", Modifiers::NONE);
        assert_eq!((highlighted(&h), selected(&h)), (vec![art.b], vec![art.c]), "on: {on}, a click on a name keeps the selected art");
        assert_eq!(h.app.ui.layers_ui.focused, !on, "on: {on}");
        let from = top(&h, art.c);
        h.press(Key::ArrowDown, Modifiers::NONE);
        assert!(moved(&h, art.c, from, if on { 1.0 } else { 0.0 }), "on: {on}, the selected art");
        assert_eq!(highlighted(&h), [if on { art.b } else { art.a }], "on: {on}, the highlight");
    }
}

/// Delete and Backspace after a click on a name delete the highlighted row and leave other selected art, in one undo
/// step, with the preference off and on.
#[test]
fn delete_after_a_click_on_a_name_deletes_the_highlighted_row_only() {
    for on in [false, true] {
        for key in [Key::Delete, Key::Backspace] {
            let (mut h, art) = scene(on);
            select(&mut h, &[art.c]);
            click_name(&mut h, "B", Modifiers::NONE);
            let undo = undo_steps(&h);
            h.press(key, Modifiers::NONE);
            h.frames(2);
            assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [true, false, true], "on: {on}, {key:?} deletes B alone");
            assert_eq!(undo_steps(&h), undo + 1, "on: {on}, {key:?} is one undo step");
        }
    }
}

/// Delete after a click on the name of a layer that holds art asks the same question with the preference off and on,
/// and deletes nothing before the answer.
#[test]
fn delete_after_a_click_on_a_layers_name_asks_first() {
    let asked = |on: bool| {
        let (mut h, art) = scene(on);
        select(&mut h, &[art.a]);
        click_name(&mut h, "Upper", Modifiers::NONE);
        h.press(Key::Delete, Modifiers::NONE);
        h.frames(2);
        let question = crate::dialogs::confirm::open_question(&h.app).expect("Delete asks about a layer that holds art");
        assert!([art.a, art.b, art.c].iter().all(|id| there(&h, *id)), "on: {on}, nothing goes before the answer");
        answer(&mut h.app, true);
        h.frames(2);
        assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [true, true, false], "on: {on}, the layer and its art go");
        question
    };
    assert_eq!(asked(false), asked(true));
}

/// The last click decides what Delete deletes: after one on a selection square the selected art, with another row
/// highlighted, and after a later one on a name that row.
#[test]
fn the_last_click_in_the_panel_decides_what_delete_deletes() {
    for on in [false, true] {
        let (mut h, art) = scene(on);
        click_name(&mut h, "B", Modifiers::NONE);
        click_cell(&mut h, "Select art of A", Modifiers::NONE);
        h.press(Key::Delete, Modifiers::NONE);
        h.frames(2);
        assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [false, true, true], "on: {on}, the selected art goes");

        let (mut h, art) = scene(on);
        click_cell(&mut h, "Select art of A", Modifiers::NONE);
        click_name(&mut h, "B", Modifiers::NONE);
        h.press(Key::Delete, Modifiers::NONE);
        h.frames(2);
        assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [true, false, true], "on: {on}, the highlighted row goes");
    }
}

/// A click on the target circle of a locked row, or with Ctrl/Cmd on its selection square, selects nothing, so Delete
/// stays with the row clicked before it and leaves the art selected elsewhere.
#[test]
fn a_click_that_finds_no_art_leaves_delete_where_it_was() {
    for on in [false, true] {
        for (cell, mods) in [("Target A", Modifiers::NONE), ("Select art of A", Modifiers::COMMAND)] {
            let (mut h, art) = scene(on);
            h.app.run("layer.setProps", json!({"ids": [art.a.0], "locked": true})).unwrap();
            select(&mut h, &[art.c]);
            click_name(&mut h, "B", Modifiers::NONE);
            click_cell(&mut h, cell, mods);
            assert_eq!(selected(&h), [art.c], "on: {on}, {cell} selects nothing");
            h.press(Key::Delete, Modifiers::NONE);
            h.frames(2);
            assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [true, false, true], "on: {on}, {cell}: B goes");
        }
    }
}

/// After a click on a selection square, a click on the target circle of a locked row, or with Ctrl/Cmd on its selection
/// square, leaves the arrow keys and Delete with the canvas: they nudge and delete the art selected before it. F2 names
/// the locked row.
#[test]
fn a_click_that_finds_no_art_leaves_the_keys_with_the_canvas() {
    for on in [false, true] {
        for (cell, mods) in [("Target A", Modifiers::NONE), ("Select art of A", Modifiers::COMMAND)] {
            let (mut h, art) = scene(on);
            h.app.run("layer.setProps", json!({"ids": [art.a.0], "locked": true})).unwrap();
            h.frames(2);
            click_name(&mut h, "B", Modifiers::NONE);
            click_cell(&mut h, "Select art of C", Modifiers::NONE);
            click_cell(&mut h, cell, mods);
            assert_eq!(selected(&h), [art.c], "on: {on}, {cell} selects nothing");
            let from = top(&h, art.c);
            h.press(Key::ArrowDown, Modifiers::NONE);
            assert!(moved(&h, art.c, from, 1.0), "on: {on}, {cell}: Down nudges C");
            assert_eq!(highlighted(&h), [art.b], "on: {on}, {cell}: the highlight stays");
            h.press(Key::Delete, Modifiers::NONE);
            h.frames(2);
            assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [true, true, false], "on: {on}, {cell}: the selected C goes");
            h.press(Key::F2, Modifiers::NONE);
            h.frames(2);
            assert!(naming(&h, "A"), "on: {on}, {cell}: F2 names the row clicked last");
        }
    }
}

/// A Shift-click whose range of squares or circles holds only empty layers selects nothing, so Delete stays with the
/// row clicked before it. A range that ends on a locked row and holds art above it selects that art, and Delete
/// deletes it.
#[test]
fn a_range_takes_delete_only_when_one_of_its_rows_gives_art() {
    for on in [false, true] {
        for cell in ["Select art of", "Target"] {
            let (mut h, art) = scene(on);
            for name in ["Empty 1", "Empty 2"] {
                h.app.run("layer.new", json!({"name": name, "top": true})).unwrap();
            }
            h.frames(6);
            click_cell(&mut h, &format!("{cell} Empty 1"), Modifiers::NONE);
            click_name(&mut h, "C", Modifiers::NONE);
            click_cell(&mut h, &format!("{cell} Empty 2"), Modifiers::SHIFT);
            assert!(selected(&h).is_empty(), "on: {on}, {cell}: the empty layers give no art");
            h.press(Key::Delete, Modifiers::NONE);
            h.frames(2);
            assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [true, true, false], "on: {on}, {cell}: the highlighted C goes");

            let (mut h, art) = scene(on);
            h.app.run("layer.setProps", json!({"ids": [art.a.0], "locked": true})).unwrap();
            h.frames(2);
            click_cell(&mut h, &format!("{cell} C"), Modifiers::NONE);
            click_name(&mut h, "Upper", Modifiers::NONE);
            click_cell(&mut h, &format!("{cell} A"), Modifiers::SHIFT);
            assert_eq!(selected(&h), [art.b, art.c], "on: {on}, {cell}: the range selects B and C");
            h.press(Key::Delete, Modifiers::NONE);
            h.frames(2);
            assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [true, false, false], "on: {on}, {cell}: the selected art goes");
        }
    }
}

/// With the preference on, Delete after a click on a name leaves a highlighted row the panel does not list (here in a
/// closed layer), and a second Delete with no chosen row left deletes neither the current layer nor the selected art.
#[test]
fn delete_after_a_click_on_a_name_deletes_listed_rows_only() {
    let (mut h, art) = scene(true);
    select(&mut h, &[art.a]);
    let upper = h.app.session.active().unwrap().doc.parent_of(art.c).expect("C is on Upper");
    h.app.run("layer.highlight", json!({"ids": [art.c.0], "mode": "set"})).unwrap();
    // The panel reveals C, which opens Upper, before Upper closes.
    h.frames(2);
    h.app.session.active_mut().unwrap().layers_open.set(upper, false);
    h.frames(6);
    click_name(&mut h, "B", Modifiers::COMMAND);
    assert!(highlighted(&h).contains(&art.b) && highlighted(&h).contains(&art.c), "B joins C: {:?}", highlighted(&h));
    let layers = h.app.session.active().unwrap().doc.layers.len();
    for times in ["once", "twice"] {
        h.press(Key::Delete, Modifiers::NONE);
        h.frames(2);
        assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [true, false, true], "Delete {times}");
        assert!(!h.app.any_dialog_open(), "Delete {times} asks nothing");
        assert_eq!(h.app.session.active().unwrap().doc.layers.len(), layers, "Delete {times} keeps the layers");
    }
}

/// With the preference on, a click outside the panel ends what a click on a name gave Delete: it deletes the art
/// selected since.
#[test]
fn a_click_on_the_canvas_gives_delete_back_to_the_selected_art() {
    let (mut h, art) = scene(true);
    click_name(&mut h, "B", Modifiers::NONE);
    let empty = h.canvas().center();
    click_at(&mut h, empty, Modifiers::NONE);
    select(&mut h, &[art.a]);
    h.press(Key::Delete, Modifiers::NONE);
    h.frames(2);
    assert_eq!([art.a, art.b, art.c].map(|id| there(&h, id)), [false, true, true]);
}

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
    let row = |h: &Harness, name: &str| all_named(h, name, Role::TreeItem).pop().unwrap_or_else(|| panic!("the panel lists {name}"));
    let rows = row(&h, "Upper").union(row(&h, "A"));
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

/// Enter opens the options of the row clicked, and F2 and Rename without an id open its name field, with other art
/// selected and with the preference off and on.
#[test]
fn enter_f2_and_rename_act_on_the_row_clicked() {
    for on in [false, true] {
        let clicked = || {
            let (mut h, art) = scene(on);
            select(&mut h, &[art.a]);
            click_name(&mut h, "Upper", Modifiers::NONE);
            assert!(!h.app.any_dialog_open() && !naming(&h, "Upper"), "on: {on}, the click opens nothing");
            h
        };
        let mut h = clicked();
        h.press(Key::Enter, Modifiers::NONE);
        h.frames(2);
        assert!(h.app.any_dialog_open(), "on: {on}, Enter opens Layer Options");

        let mut h = clicked();
        h.press(Key::F2, Modifiers::NONE);
        h.frames(2);
        assert!(naming(&h, "Upper"), "on: {on}, F2 opens the name field");

        let mut h = clicked();
        h.app.run("ui.rename", json!({})).unwrap();
        h.frames(3);
        assert!(naming(&h, "Upper"), "on: {on}, Rename names the row");
    }
}

/// Copy, Paste and Select All after a click on a name act on the art, with the preference off and on: Copy takes the
/// selected object, Paste adds it again and Select All selects every object.
#[test]
fn copy_paste_and_select_all_act_on_the_art_after_a_click_on_a_name() {
    for on in [false, true] {
        let (mut h, art) = scene(on);
        select(&mut h, &[art.a]);
        click_name(&mut h, "B", Modifiers::NONE);
        h.press(Key::A, Modifiers::COMMAND);
        h.frames(2);
        assert_eq!(selected(&h), [art.a, art.b, art.c], "on: {on}, Select All selects the art");

        select(&mut h, &[art.a]);
        click_name(&mut h, "B", Modifiers::NONE);
        let count = h.app.session.active().unwrap().doc.node_count();
        assert!(h.app.session.clipboard.is_empty(), "on: {on}, nothing is copied yet");
        h.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::Copy]);
        h.frames(2);
        assert!(!h.app.session.clipboard.is_empty(), "on: {on}, Copy copies the art");
        h.app.run("edit.paste", json!({})).unwrap();
        h.frames(2);
        assert_eq!(h.app.session.active().unwrap().doc.node_count(), count + 1, "on: {on}, Paste adds the one object copied");
    }
}

/// Tab from the panel's search field reaches the rows, and the arrow keys then move the highlight, whatever the
/// preference and the click before.
#[test]
fn tab_into_the_rows_gives_them_the_arrow_keys() {
    for on in [false, true] {
        let (mut h, art) = scene(on);
        select(&mut h, &[art.c]);
        click_name(&mut h, "B", Modifiers::NONE);
        tab_into_the_rows(&mut h);
        let from = top(&h, art.c);
        let before = highlighted(&h);
        h.press(Key::ArrowDown, Modifiers::NONE);
        assert!(moved(&h, art.c, from, 0.0), "on: {on}, the selected art stays");
        assert_ne!(highlighted(&h), before, "on: {on}, the highlight moves");
    }
}

/// Clicks the panel's search field, then presses Tab until the rows have the keys.
fn tab_into_the_rows(h: &mut Harness) {
    let search = h.text_field("Search layers").expect("the panel has a search field");
    h.click(search);
    assert!(!h.app.ui.layers_ui.focused, "the search field has the keys");
    for _ in 0..40 {
        if h.app.ui.layers_ui.focused {
            break;
        }
        h.press(Key::Tab, Modifiers::NONE);
    }
    assert!(h.app.ui.layers_ui.focused, "Tab reaches the rows");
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
