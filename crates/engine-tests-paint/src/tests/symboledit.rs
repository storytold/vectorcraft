//! Symbol editing mode (`symbol.edit`, `symbol.exitEditing`).

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

include!("../../../engine/src/tests/support/symboledit.rs");

/// The bounds of `id` as the document measures them: an instance's by its symbol's art.
fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.bounds_of(&[id], false).expect("bounds")
}

fn close(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() < 1e-6)
}

fn is_instance(s: &Session, id: NodeId) -> bool {
    s.doc().unwrap().doc.node(id).is_some_and(|n| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Box"))
}

/// The objects on the editing layer.
fn layer_art(s: &Session) -> Vec<NodeId> {
    let st = s.doc().unwrap();
    let layer = st.doc.symbol_edit.as_ref().expect("editing a symbol").layer;
    st.doc.node(layer).and_then(|l| l.children()).map(|c| c.iter().map(|n| n.id).collect()).unwrap_or_default()
}

#[test]
fn edit_symbol_edits_the_art_where_the_instance_shows_it_and_every_instance_follows() {
    let (mut s, first, second) = two_instances();
    run(&mut s, "select.set", json!({"ids": [first.0]}));
    let r = run(&mut s, "symbol.edit", json!({}));
    assert_eq!((r["name"].as_str(), r["id"].as_u64()), (Some("Box"), Some(first.0)));
    let layer = NodeId(r["layer"].as_u64().unwrap());
    let st = s.doc().unwrap();
    assert_eq!(st.isolation, Some(layer));
    assert_eq!(st.active_layer, Some(layer));
    // The instance stays linked: editing the symbol doesn't expand it.
    assert!(is_instance(&s, first) && is_instance(&s, second));
    let art = layer_art(&s);
    assert_eq!(art.len(), 1);
    assert!(close(bounds(&s, art[0]), Rect::new(100.0, 50.0, 180.0, 90.0)), "{:?}", bounds(&s, art[0]));
    assert_eq!(s.doc().unwrap().selection.objects, art);
    // An edit of the art reaches both instances at once, each at its own place.
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    assert!(close(bounds(&s, first), Rect::new(110.0, 50.0, 190.0, 90.0)), "{:?}", bounds(&s, first));
    assert!(close(bounds(&s, second), Rect::new(270.0, 180.0, 350.0, 220.0)), "{:?}", bounds(&s, second));
    // New art goes into the symbol.
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 10, "height": 10}));
    assert_eq!(layer_art(&s).len(), 2);
    assert!(close(bounds(&s, second), Rect::new(260.0, 180.0, 350.0, 240.0)), "{:?}", bounds(&s, second));
    let r = run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(r["name"], "Box");
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none());
    assert!(st.doc.node(layer).is_none(), "the editing layer is gone");
    assert_eq!(st.selection.objects, vec![first]);
    assert!(is_instance(&s, first));
    assert!(close(bounds(&s, second), Rect::new(260.0, 180.0, 350.0, 240.0)), "{:?}", bounds(&s, second));
}

#[test]
fn an_instance_transform_places_the_art_and_edits_go_back_through_it() {
    let (mut s, first, second) = two_instances();
    // The second instance twice as large: a 20 pt move there is a 10 pt move of the symbol's art.
    run(&mut s, "select.set", json!({"ids": [second.0]}));
    run(&mut s, "object.scale", json!({"sx": 200, "sy": 200, "origin": [300, 200]}));
    let big = bounds(&s, second);
    assert!(close(big, Rect::new(220.0, 160.0, 380.0, 240.0)), "{big:?}");
    run(&mut s, "symbol.edit", json!({"id": second.0}));
    let art = layer_art(&s);
    assert!(close(bounds(&s, art[0]), big), "{:?}", bounds(&s, art[0]));
    run(&mut s, "object.move", json!({"dx": 20, "dy": 0}));
    assert!(close(bounds(&s, second), Rect::new(240.0, 160.0, 400.0, 240.0)), "{:?}", bounds(&s, second));
    assert!(close(bounds(&s, first), Rect::new(110.0, 50.0, 190.0, 90.0)), "{:?}", bounds(&s, first));
}

#[test]
fn the_symbols_panel_edits_a_symbol_without_an_instance_at_the_artboard_center() {
    let (mut s, first, second) = two_instances();
    run(&mut s, "edit.clear", json!({"ids": [first.0, second.0]}));
    run(&mut s, "select.none", json!({}));
    let r = run(&mut s, "symbol.edit", json!({"name": "Box"}));
    assert!(r.get("id").is_none());
    let art = layer_art(&s);
    assert!(close(bounds(&s, art[0]), Rect::new(160.0, 130.0, 240.0, 170.0)), "{:?}", bounds(&s, art[0]));
    run(&mut s, "object.move", json!({"dx": 0, "dy": 5}));
    run(&mut s, "symbol.exitEditing", json!({}));
    // No instance was added, and a new one shows the edited art.
    let mut instances = 0;
    s.doc().unwrap().doc.walk(|n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!(instances, 0);
    let placed = id(&run(&mut s, "symbol.place", json!({"name": "Box", "x": 200, "y": 150})));
    assert!(close(bounds(&s, placed), Rect::new(160.0, 135.0, 240.0, 175.0)), "{:?}", bounds(&s, placed));
    assert!(s.execute("symbol.edit", &json!({"name": "Nope"})).is_err());
}

#[test]
fn the_symbols_panel_edits_a_symbol_at_the_center_of_the_active_artboard_or_the_view() {
    let (mut s, _, _) = two_instances();
    run(&mut s, "artboard.new", json!({"x": 500, "y": 0, "width": 200, "height": 100}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "symbol.edit", json!({"name": "Box", "artboard": 1}));
    let art = layer_art(&s);
    assert!(close(bounds(&s, art[0]), Rect::new(560.0, 30.0, 640.0, 70.0)), "{:?}", bounds(&s, art[0]));
    run(&mut s, "symbol.exitEditing", json!({}));
    // An artboard the document doesn't have: the first one.
    run(&mut s, "symbol.edit", json!({"name": "Box", "artboard": 7, "viewCenter": [1000, 1000]}));
    let art = layer_art(&s);
    assert!(close(bounds(&s, art[0]), Rect::new(160.0, 130.0, 240.0, 170.0)), "{:?}", bounds(&s, art[0]));
    run(&mut s, "symbol.exitEditing", json!({}));
    // A bad view center is refused also when an artboard gives the place.
    let refused = s.execute("symbol.edit", &json!({"name": "Box", "viewCenter": [1000]}));
    assert!(refused.unwrap_err().to_string().contains("`viewCenter` must be [x, y]"));
    // Without artboards, the view's center.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards.clear();
    run(&mut s, "symbol.edit", json!({"name": "Box", "viewCenter": [1000, 1000]}));
    let art = layer_art(&s);
    assert!(close(bounds(&s, art[0]), Rect::new(960.0, 980.0, 1040.0, 1020.0)), "{:?}", bounds(&s, art[0]));
}

#[test]
fn leaving_without_an_edit_leaves_the_document_and_its_history_as_they_were() {
    let (mut s, first, _) = two_instances();
    let steps = s.doc().unwrap().history.undo.len();
    let art = s.doc().unwrap().doc.symbols[0].art.clone();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    run(&mut s, "object.exitIsolation", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps);
    assert!(std::sync::Arc::ptr_eq(&st.doc.symbols[0].art, &art));
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none());
    // Outside the mode, leaving it does nothing.
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    // A step undone before editing can still be redone after leaving without an edit.
    run(&mut s, "shape.rectangle", json!({"x": 300, "y": 20, "width": 10, "height": 10}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    assert!(s.doc().unwrap().history.redo.is_empty());
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(s.doc().unwrap().history.redo.len(), 1);
    run(&mut s, "edit.redo", json!({}));
    // Leaving after an edit that was undone adds a step, keeping the redo step that holds the
    // editing layer apart from the document outside the mode.
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    let steps = s.doc().unwrap().history.undo.len();
    let (in_mode, isolation) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().isolation);
    assert!(in_mode.symbol_edit.is_some());
    run(&mut s, "symbol.exitEditing", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps + 1);
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none());
    // Its Undo only returns to the mode.
    run(&mut s, "edit.undo", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps);
    assert_eq!((&st.doc, st.isolation), (&in_mode, isolation));
}

#[test]
fn canceling_a_group_that_enters_again_keeps_the_redo_steps_of_the_undone_entry() {
    for leave in [false, true] {
        let (mut s, first, rectangle) = undone_entry_over_a_redo_step();
        run(&mut s, "edit.undoGroup.begin", json!({}));
        run(&mut s, "symbol.edit", json!({"id": first.0}));
        if leave {
            run(&mut s, "symbol.exitEditing", json!({}));
        }
        run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
        assert_redo_goes_through_the_entry(&mut s, &rectangle);
    }
}

#[test]
fn leaving_a_second_entry_without_an_edit_keeps_the_redo_steps_of_the_undone_entry() {
    let (mut s, first, rectangle) = undone_entry_over_a_redo_step();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_redo_goes_through_the_entry(&mut s, &rectangle);
}

/// A script that takes its own edit back makes no step, so the redo steps stay as they were, also
/// when the edit went over the memory budget during the run.
#[test]
fn a_script_that_undoes_its_edit_keeps_the_redo_steps_of_the_undone_entry() {
    for in_second_entry in [false, true] {
        let (mut s, first, rectangle) = undone_entry_over_a_redo_step();
        if in_second_entry {
            run(&mut s, "symbol.edit", json!({"id": first.0}));
        }
        let steps = |s: &Session| (s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len());
        let before = steps(&s);
        let budget = std::mem::replace(&mut s.doc_mut().unwrap().history.byte_budget, 0);
        let source = "vc.run('shape.rectangle', {x: 5, y: 5, width: 5, height: 5}); app.undo();";
        run(&mut s, "script.run", json!({"source": source, "name": "t.js"}));
        assert_eq!(steps(&s), before);
        s.doc_mut().unwrap().history.byte_budget = budget;
        if in_second_entry {
            run(&mut s, "symbol.exitEditing", json!({}));
        }
        assert_redo_goes_through_the_entry(&mut s, &rectangle);
    }
}

#[test]
fn leaving_symbol_editing_a_script_entered_takes_the_scripts_step_back() {
    let (mut s, first, _) = two_instances();
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    let source = format!("vc.run('symbol.edit', {{id: {}}});", first.0);
    run(&mut s, "script.run", json!({"source": source, "name": "t.js"}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_some());
    assert_eq!(st.history.undo.len(), steps + 1);
    run(&mut s, "symbol.exitEditing", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps);
    assert_eq!(*st.doc, *before);
}

#[test]
fn canceling_a_group_that_left_symbol_editing_moves_the_earlier_returns_to_the_replaced_state() {
    let (mut s, first, _) = undone_entry_over_a_redo_step();
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    let spacing = s.prefs.gridline_every + 10.0;
    run(&mut s, "prefs.set", json!({"values": {"gridlineEvery": spacing}}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.redo", json!({}));
    run(&mut s, "shape.rectangle", json!({"x": 5, "y": 5, "width": 5, "height": 5}));
    run(&mut s, "symbol.exitEditing", json!({}));
    run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
    assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "the group's edits are taken back");

    run(&mut s, "symbol.exitEditing", json!({}));
    run(&mut s, "edit.redo", json!({}));
    run(&mut s, "symbol.exitEditing", json!({}));
    let h = &s.doc().unwrap().history;
    assert_eq!((h.undo.len(), h.redo.len()), (steps, 1));
}

#[test]
fn leaving_without_an_edit_keeps_the_current_symbol_picked_while_editing() {
    let (mut s, first, _) = two_instances();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "symbol.new", json!({"name": "Small"}));
    run(&mut s, "symbol.setCurrent", json!({"name": "Box"}));
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    // A click in the Symbols panel while editing: not an undo step.
    run(&mut s, "symbol.setCurrent", json!({"name": "Small"}));
    run(&mut s, "symbol.exitEditing", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps);
    assert_eq!(st.doc.unknown.get("currentSymbol").and_then(Value::as_str), Some("Small"));
}

#[test]
fn leaving_right_after_a_batch_that_only_entered_takes_its_step_back() {
    let (mut s, first, _) = two_instances();
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "command.batch", json!({"commands": [{"command": "symbol.edit", "params": {"id": first.0}}]}));
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    run(&mut s, "symbol.exitEditing", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps);
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none());
}

#[test]
fn leaving_right_after_a_batch_that_edited_and_entered_keeps_its_edits() {
    let (mut s, first, second) = two_instances();
    let steps = s.doc().unwrap().history.undo.len();
    // A batch named like the entering step that moves an instance before entering: leaving keeps
    // the move and adds a step of its own.
    let moved = Rect::new(310.0, 180.0, 390.0, 220.0);
    let commands = json!([
        {"command": "select.set", "params": {"ids": [second.0]}},
        {"command": "object.move", "params": {"dx": 50, "dy": 0}},
        {"command": "symbol.edit", "params": {"id": first.0}},
    ]);
    run(&mut s, "command.batch", json!({"label": "Edit Symbol", "commands": commands}));
    assert!(close(bounds(&s, second), moved), "{:?}", bounds(&s, second));
    run(&mut s, "symbol.exitEditing", json!({}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none());
    assert_eq!(st.history.undo.len(), steps + 2);
    assert!(close(bounds(&s, second), moved), "{:?}", bounds(&s, second));
    // Undo takes back the exit, then the batch's move and entry together.
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    run(&mut s, "edit.undo", json!({}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none());
    assert!(close(bounds(&s, second), Rect::new(260.0, 180.0, 340.0, 220.0)), "{:?}", bounds(&s, second));
}

/// Leaving without an edit of the symbol keeps the step of a batch that entered and then changed other
/// art. It takes the step back when the batch gave other art the fill it had, made another symbol current,
/// which is no undo step, or changed the color of the editing layer, which goes with the mode.
#[test]
fn leaving_keeps_a_batch_that_entered_only_when_it_changed_other_art() {
    let cases = [
        ("the same fill", "#ff0000", 0),
        ("another current symbol", "#ff0000", 0),
        ("another color of the editing layer", "#ff0000", 0),
        ("a new fill", "#00ff00", 2),
    ];
    for (then, color, steps_added) in cases {
        let (mut s, first, square) = instance_and_red_square();
        run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
        run(&mut s, "symbol.new", json!({"name": "Small"}));
        run(&mut s, "symbol.setCurrent", json!({"name": "Box"}));
        let steps = s.doc().unwrap().history.undo.len();
        let second = match then {
            "another current symbol" => json!({"command": "symbol.setCurrent", "params": {"name": "Small"}}),
            "another color of the editing layer" => json!({"command": "layer.setProps", "params": {"color": "#123456"}}),
            _ => json!({"command": "paint.setFill", "params": {"ids": [square.0], "color": color}}),
        };
        run(&mut s, "command.batch", json!({"commands": [{"command": "symbol.edit", "params": {"id": first.0}}, second]}));
        run(&mut s, "symbol.exitEditing", json!({}));
        let st = s.doc().unwrap();
        assert!(st.doc.symbol_edit.is_none(), "{then}");
        assert_eq!(st.history.undo.len(), steps + steps_added, "{then}");
        assert_eq!(fill_of(&s, square), color, "{then}");
    }
}

/// A new fill and then the old one again leave nothing of a batch that entered, so leaving takes its step
/// back. An undo group keeps its step for each edit made in it, also for one that a later edit takes back.
#[test]
fn leaving_counts_canceling_edits_in_an_undo_group_but_not_in_a_batch() {
    for (batch, steps_added) in [(true, 0), (false, 2)] {
        let (mut s, first, square) = instance_and_red_square();
        let steps = s.doc().unwrap().history.undo.len();
        let commands = [
            ("symbol.edit", json!({"id": first.0})),
            ("paint.setFill", json!({"ids": [square.0], "color": "#00ff00"})),
            ("paint.setFill", json!({"ids": [square.0], "color": "#ff0000"})),
        ];
        if batch {
            let commands = commands.map(|(command, params)| json!({"command": command, "params": params}));
            run(&mut s, "command.batch", json!({"commands": commands}));
        } else {
            run(&mut s, "edit.undoGroup.begin", json!({}));
            for (command, params) in commands {
                run(&mut s, command, params);
            }
            run(&mut s, "edit.undoGroup.end", json!({}));
        }
        run(&mut s, "symbol.exitEditing", json!({}));
        let st = s.doc().unwrap();
        assert!(st.doc.symbol_edit.is_none(), "batch: {batch}");
        assert_eq!(st.history.undo.len(), steps + steps_added, "batch: {batch}");
        assert_eq!(fill_of(&s, square), "#ff0000", "batch: {batch}");
    }
}

/// Leaving in the undo group that entered and changed other art keeps the change in the group's one step.
#[test]
fn leaving_in_the_group_that_entered_keeps_other_art_changed_in_it() {
    let (mut s, first, square) = instance_and_red_square();
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "edit.undoGroup.begin", json!({}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "paint.setFill", json!({"ids": [square.0], "color": "#00ff00"}));
    run(&mut s, "symbol.exitEditing", json!({}));
    run(&mut s, "edit.undoGroup.end", json!({}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none());
    assert_eq!(st.history.undo.len(), steps + 1);
    assert_eq!(fill_of(&s, square), "#00ff00");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc, before);
}

/// A batch that changes other art and then leaves the mode that an earlier step entered keeps the change, as the two
/// commands on their own do. The change is one undo step with the leaving: undoing it takes the change back and returns
/// to the mode, and the Undo after that gives the document from before the mode.
#[test]
fn a_batch_that_changes_other_art_and_leaves_keeps_the_change() {
    for leave in ["symbol.exitEditing", "object.exitIsolation"] {
        for in_batch in [true, false] {
            let (mut s, first, square) = instance_and_red_square();
            let before = s.doc().unwrap().doc.clone();
            run(&mut s, "symbol.edit", json!({"id": first.0}));
            let fill = json!({"ids": [square.0], "color": "#00ff00"});
            if in_batch {
                let commands = json!([{"command": "paint.setFill", "params": fill}, {"command": leave, "params": {}}]);
                run(&mut s, "command.batch", json!({"commands": commands}));
            } else {
                run(&mut s, "paint.setFill", fill);
                run(&mut s, leave, json!({}));
            }
            let left = s.doc().unwrap().doc.clone();
            assert!(left.symbol_edit.is_none(), "{leave}, in a batch: {in_batch}");
            assert_eq!(fill_of(&s, square), "#00ff00", "{leave}, in a batch: {in_batch}");
            run(&mut s, "edit.undo", json!({}));
            assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "{leave}, in a batch: {in_batch}: the first Undo");
            assert_eq!(fill_of(&s, square), "#ff0000", "{leave}, in a batch: {in_batch}: the first Undo");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc, before, "{leave}, in a batch: {in_batch}: the second Undo");
            run(&mut s, "edit.redo", json!({}));
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(s.doc().unwrap().doc, left, "{leave}, in a batch: {in_batch}: Redo");
        }
    }
}

/// A preview can leave the mode. Once it is canceled, also after another preview, leaving without an edit gives back the
/// redo steps from before entering.
#[test]
fn a_canceled_preview_that_left_the_mode_keeps_the_redo_steps_from_before_entering() {
    for later_preview in [false, true] {
        let (mut s, first, square) = instance_and_red_square();
        run(&mut s, "paint.setFill", json!({"ids": [square.0], "color": "#0000ff"}));
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "symbol.edit", json!({"id": first.0}));
        let fill = json!({"command": "paint.setFill", "params": {"ids": [square.0], "color": "#00ff00"}});
        s.begin_interaction("Preview").unwrap();
        s.preview("command.batch", &json!({"commands": [fill, {"command": "symbol.exitEditing", "params": {}}]})).unwrap();
        assert!(s.doc().unwrap().doc.symbol_edit.is_none(), "another preview: {later_preview}");
        if later_preview {
            s.preview("command.batch", &json!({"commands": [fill]})).unwrap();
        }
        s.cancel_interaction().unwrap();
        assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "another preview: {later_preview}: Cancel");
        run(&mut s, "symbol.exitEditing", json!({}));
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(fill_of(&s, square), "#0000ff", "another preview: {later_preview}: Redo");
    }
}

/// A batch that leaves after an earlier symbol edit has its own undo step, with or without a drawing step.
#[test]
fn a_batch_that_leaves_is_one_undo_step_apart_from_the_edit_before_it() {
    for command in ["symbol.exitEditing", "object.exitIsolation", "symbol.update", "symbol.delete"] {
        for draws in [false, true] {
            let (mut s, first, square) = instance_and_red_square();
            run(&mut s, "symbol.edit", json!({"id": first.0}));
            run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
            let st = s.doc().unwrap();
            let before = st.doc.clone();
            let steps = st.history.undo.len();
            let params = match command {
                "symbol.update" => json!({"name": "Box", "ids": [square.0]}),
                "symbol.delete" => json!({"name": "Box"}),
                _ => json!({}),
            };
            let mut commands = vec![json!({"command": command, "params": params})];
            if draws {
                commands.push(json!({"command": "shape.rectangle", "params": {"x": 300, "y": 20, "width": 10, "height": 10}}));
            }
            run(&mut s, "command.batch", json!({"commands": commands}));
            let st = s.doc().unwrap();
            let after = st.doc.clone();
            assert!(after.symbol_edit.is_none(), "{command}, draws: {draws}");
            assert_eq!(st.history.undo.len(), steps + 1, "{command}, draws: {draws}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc, before, "{command}, draws: {draws}, Undo");
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(s.doc().unwrap().doc, after, "{command}, draws: {draws}, Redo");
        }
    }
}

/// A batch that gives other art the fill it already has and then leaves made no edit, so leaving takes the entering
/// step back.
#[test]
fn a_batch_that_leaves_without_an_edit_takes_the_entering_step_back() {
    let (mut s, first, square) = instance_and_red_square();
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let commands = json!([
        {"command": "paint.setFill", "params": {"ids": [square.0], "color": "#ff0000"}},
        {"command": "symbol.exitEditing", "params": {}},
    ]);
    run(&mut s, "command.batch", json!({"commands": commands}));
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps);
    assert_eq!(st.doc, before);
}

/// A batch that leaves a symbol that was only entered and then makes an edit takes the entering step back first. Its
/// Undo gives the document from before the mode.
#[test]
fn undoing_a_batch_that_left_an_unedited_symbol_gives_the_document_from_before_the_mode() {
    let (mut s, first, _) = two_instances();
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let commands = json!([
        {"command": "symbol.exitEditing", "params": {}},
        {"command": "shape.rectangle", "params": {"x": 300, "y": 20, "width": 10, "height": 10}},
    ]);
    run(&mut s, "command.batch", json!({"commands": commands}));
    let st = s.doc().unwrap();
    assert_eq!(st.history.undo.len(), steps + 1);
    assert!(st.doc.symbol_edit.is_none());
    assert_ne!(st.doc, before);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc, before);
}

/// A batch that only enters the mode and leaves it again makes no undo step, so the steps that Redo brings back stay.
#[test]
fn a_batch_that_only_enters_and_leaves_keeps_the_redo_steps() {
    for leave in ["symbol.exitEditing", "object.exitIsolation"] {
        let (mut s, first, square) = instance_and_red_square();
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        run(&mut s, "paint.setFill", json!({"ids": [square.0], "color": "#00ff00"}));
        let green = s.doc().unwrap().doc.clone();
        run(&mut s, "edit.undo", json!({}));
        let selection = s.doc().unwrap().selection.clone();
        let commands = json!([{"command": "symbol.edit", "params": {"id": first.0}}, {"command": leave, "params": {}}]);
        run(&mut s, "command.batch", json!({"commands": commands}));
        assert_eq!(s.doc().unwrap().doc, before, "{leave}");
        assert_eq!(s.doc().unwrap().selection, selection, "{leave}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{leave}");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.doc().unwrap().doc, green, "{leave}: Redo");
    }
}

/// A batch that enters the mode, changes other art or the symbol and leaves again keeps the change and adds one undo
/// step, whose Undo gives the document from before the batch. What it draws after leaving is part of that step too.
#[test]
fn a_batch_that_enters_changes_other_art_and_leaves_keeps_the_change() {
    for leave in ["symbol.exitEditing", "object.exitIsolation"] {
        for (edited, x, fill) in [("the symbol", 110.0, "#ff0000"), ("other art", 100.0, "#00ff00")] {
            let (mut s, first, square) = instance_and_red_square();
            let before = s.doc().unwrap().doc.clone();
            let steps = s.doc().unwrap().history.undo.len();
            let change = if edited == "the symbol" {
                json!({"command": "object.move", "params": {"dx": 10, "dy": 0}})
            } else {
                json!({"command": "paint.setFill", "params": {"ids": [square.0], "color": fill}})
            };
            let commands = json!([
                {"command": "symbol.edit", "params": {"id": first.0}},
                change,
                {"command": leave, "params": {}},
                {"command": "shape.rectangle", "params": {"x": 300, "y": 20, "width": 10, "height": 10}},
            ]);
            run(&mut s, "command.batch", json!({"commands": commands}));
            let left = s.doc().unwrap().doc.clone();
            assert!(left.symbol_edit.is_none(), "{leave}, {edited}");
            assert!(close(bounds(&s, first), Rect::new(x, 50.0, x + 80.0, 90.0)), "{leave}, {edited}: {:?}", bounds(&s, first));
            assert_eq!(fill_of(&s, square), fill, "{leave}, {edited}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{leave}, {edited}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc, before, "{leave}, {edited}: Undo");
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(s.doc().unwrap().doc, left, "{leave}, {edited}: Redo");
        }
    }
}

/// Redefine Symbol and Delete Symbol leave the mode of the symbol being edited. A batch that entered the mode is one undo
/// step then, whether or not it changed other art before. Its Undo gives the document from before the batch.
#[test]
fn a_batch_that_enters_and_redefines_or_deletes_the_symbol_is_one_undo_step() {
    for (command, symbol_stays) in [("symbol.update", true), ("symbol.delete", false)] {
        for changes_other_art in [true, false] {
            let (mut s, first, square) = instance_and_red_square();
            let before = s.doc().unwrap().doc.clone();
            let steps = s.doc().unwrap().history.undo.len();
            let mut commands = vec![json!({"command": "symbol.edit", "params": {"id": first.0}})];
            if changes_other_art {
                commands.push(json!({"command": "paint.setFill", "params": {"ids": [square.0], "color": "#00ff00"}}));
            }
            let params = if command == "symbol.update" { json!({"name": "Box", "ids": [square.0]}) } else { json!({"name": "Box"}) };
            commands.push(json!({"command": command, "params": params}));
            run(&mut s, "command.batch", json!({"commands": commands}));
            let left = s.doc().unwrap().doc.clone();
            assert!(left.symbol_edit.is_none(), "{command}, other art: {changes_other_art}");
            assert_eq!(left.symbols.iter().any(|x| x.name == "Box"), symbol_stays, "{command}, other art: {changes_other_art}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{command}, other art: {changes_other_art}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc, before, "{command}, other art: {changes_other_art}: Undo");
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(s.doc().unwrap().doc, left, "{command}, other art: {changes_other_art}: Redo");
        }
    }
}

/// A 400 × 300 document with the symbol "Box" made from a group of two squares and a third square beside it. → the
/// session and the symbol's instance.
fn instance_with_a_group() -> (Session, NodeId) {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let [a, b, c] = [100, 150, 200].map(|x| id(&run(&mut s, "shape.rectangle", json!({"x": x, "y": 50, "width": 40, "height": 40}))).0);
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    let group = id(&run(&mut s, "object.group", json!({})));
    run(&mut s, "select.set", json!({"ids": [group.0, c]}));
    let instance = id(&run(&mut s, "symbol.new", json!({"name": "Box"})));
    (s, instance)
}

/// A batch that edits the symbol's art, isolates a group in it, edits the group and leaves is one undo step, whether the
/// batch entered the mode or the mode was open before it. Its Undo gives the document from before the batch.
#[test]
fn a_batch_that_isolates_a_group_in_the_art_is_one_undo_step() {
    for enters in [true, false] {
        for leave in [&["symbol.exitEditing"][..], &["object.exitIsolation", "object.exitIsolation"]] {
            let (mut s, instance) = instance_with_a_group();
            let mut commands = vec![
                json!({"command": "object.move", "params": {"dx": -10, "dy": 0}}),
                json!({"command": "object.isolate"}),
                json!({"command": "select.all"}),
                json!({"command": "object.move", "params": {"dx": -10, "dy": 0}}),
            ];
            commands.extend(leave.iter().map(|command| json!({"command": command})));
            if enters {
                commands.insert(0, json!({"command": "symbol.edit", "params": {"id": instance.0}}));
            } else {
                run(&mut s, "symbol.edit", json!({"id": instance.0}));
            }
            let st = s.doc().unwrap();
            let (before, steps) = (st.doc.clone(), st.history.undo.len());
            run(&mut s, "command.batch", json!({"commands": commands}));
            let st = s.doc().unwrap();
            let after = st.doc.clone();
            assert!(after.symbol_edit.is_none() && st.isolation.is_none(), "enters: {enters}, {leave:?}");
            assert_eq!(st.history.undo.len(), steps + 1, "enters: {enters}, {leave:?}");
            // The group is 20 further left and the square beside it 10.
            assert!(close(bounds(&s, instance), Rect::new(80.0, 50.0, 230.0, 90.0)), "enters: {enters}, {leave:?}: {:?}", bounds(&s, instance));
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.doc().unwrap().doc, before, "enters: {enters}, {leave:?}: Undo");
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(s.doc().unwrap().doc, after, "enters: {enters}, {leave:?}: Redo");
        }
    }
}

/// A batch that isolates a group in the symbol's art and leaves without an edit adds no undo step. When the mode was open
/// before the batch and the symbol only entered, leaving takes the entering step back.
#[test]
fn a_batch_that_isolates_a_group_in_the_art_without_an_edit_adds_no_undo_step() {
    for enters in [true, false] {
        for leave in [&["symbol.exitEditing"][..], &["object.exitIsolation", "object.exitIsolation"]] {
            let (mut s, instance) = instance_with_a_group();
            let st = s.doc().unwrap();
            let (before, steps) = (st.doc.clone(), st.history.undo.len());
            let mut commands = vec![json!({"command": "object.isolate"})];
            commands.extend(leave.iter().map(|command| json!({"command": command})));
            if enters {
                commands.insert(0, json!({"command": "symbol.edit", "params": {"id": instance.0}}));
            } else {
                run(&mut s, "symbol.edit", json!({"id": instance.0}));
            }
            run(&mut s, "command.batch", json!({"commands": commands}));
            let st = s.doc().unwrap();
            assert_eq!((st.history.undo.len(), st.isolation), (steps, None), "enters: {enters}, {leave:?}");
            assert_eq!(st.doc, before, "enters: {enters}, {leave:?}");
        }
    }
}

/// A batch that edits a symbol from an instance in an isolated group, leaves the mode and then leaves that group or
/// isolates another object is one undo step. Its Undo gives the document from before the batch.
#[test]
fn a_batch_that_leaves_the_mode_and_the_isolated_group_around_it_is_one_undo_step() {
    for isolates_another in [false, true] {
        let (mut s, first, square) = instance_and_red_square();
        let beside = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 100, "width": 20, "height": 20})));
        run(&mut s, "select.set", json!({"ids": [first.0, beside.0]}));
        let group = id(&run(&mut s, "object.group", json!({})));
        run(&mut s, "object.isolate", json!({"id": group.0}));
        let st = s.doc().unwrap();
        let (before, steps) = (st.doc.clone(), st.history.undo.len());
        let last = if isolates_another {
            json!({"command": "object.isolate", "params": {"id": square.0}})
        } else {
            json!({"command": "object.exitIsolation"})
        };
        let commands = json!([
            {"command": "symbol.edit", "params": {"id": first.0}},
            {"command": "object.move", "params": {"dx": 10, "dy": 0}},
            {"command": "symbol.exitEditing"},
            last,
        ]);
        run(&mut s, "command.batch", json!({"commands": commands}));
        let st = s.doc().unwrap();
        let after = st.doc.clone();
        assert_eq!(st.isolation, isolates_another.then_some(square));
        assert_eq!(st.history.undo.len(), steps + 1, "isolates another: {isolates_another}");
        assert!(close(bounds(&s, first), Rect::new(110.0, 50.0, 190.0, 90.0)), "isolates another: {isolates_another}: {:?}", bounds(&s, first));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before, "isolates another: {isolates_another}: Undo");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.doc().unwrap().doc, after, "isolates another: {isolates_another}: Redo");
    }
}

/// A batch that goes on to edit another symbol is one undo step. Its Undo gives the document from before the batch, or
/// the one from before the first symbol was entered when that symbol was only entered.
#[test]
fn a_batch_that_goes_on_to_edit_another_symbol_is_one_undo_step() {
    for edited in [true, false] {
        let (mut s, first, square) = instance_and_red_square();
        run(&mut s, "select.set", json!({"ids": [square.0]}));
        let dot = id(&run(&mut s, "symbol.new", json!({"name": "Dot"})));
        let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let (mut before, mut steps) = state(&s);
        run(&mut s, "symbol.edit", json!({"id": first.0}));
        if edited {
            run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
            (before, steps) = state(&s);
        }
        let commands = json!([
            {"command": "symbol.edit", "params": {"id": dot.0}},
            {"command": "object.move", "params": {"dx": 0, "dy": 20}},
            {"command": "symbol.exitEditing"},
        ]);
        run(&mut s, "command.batch", json!({"commands": commands}));
        let (after, steps_after) = state(&s);
        assert!(after.symbol_edit.is_none(), "edited: {edited}");
        assert!(close(bounds(&s, dot), Rect::new(20.0, 220.0, 60.0, 260.0)), "edited: {edited}: {:?}", bounds(&s, dot));
        assert_eq!(steps_after, steps + 1, "edited: {edited}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before, "edited: {edited}: Undo");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.doc().unwrap().doc, after, "edited: {edited}: Redo");
    }
}

/// Leaving keeps the entering group's step when a joined scope commits a fill change or when
/// canceling the scope restores a fill the group changed before the scope began.
#[test]
fn leaving_keeps_the_edits_of_a_joined_undo_scope_unless_it_is_canceled() {
    let [red, green] = ["#ff0000", "#00ff00"];
    for (before_scope, in_scope, canceled, color, steps_added) in
        [(red, green, false, green, 2), (red, green, true, red, 0), (green, red, true, green, 2)]
    {
        let (mut s, first, square) = instance_and_red_square();
        let steps = s.doc().unwrap().history.undo.len();
        run(&mut s, "edit.undoGroup.begin", json!({}));
        run(&mut s, "symbol.edit", json!({"id": first.0}));
        if before_scope != red {
            run(&mut s, "paint.setFill", json!({"ids": [square.0], "color": before_scope}));
        }
        let scope = s.begin_undo_scope().unwrap();
        run(&mut s, "paint.setFill", json!({"ids": [square.0], "color": in_scope}));
        s.end_undo_scope(scope, canceled);
        assert_eq!(fill_of(&s, square), color, "{before_scope}, canceled: {canceled}");
        run(&mut s, "edit.undoGroup.end", json!({}));
        run(&mut s, "symbol.exitEditing", json!({}));
        assert_eq!(fill_of(&s, square), color, "{before_scope}, canceled: {canceled}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + steps_added, "{before_scope}, canceled: {canceled}");
    }
}

/// Undoing a group that entered and changed other art, then entering again and leaving without an edit,
/// keeps the group's change for Redo and for leaving after it.
#[test]
fn leaving_after_redoing_a_group_that_entered_keeps_other_art_changed_in_it() {
    let (mut s, first, square) = instance_and_red_square();
    run(&mut s, "edit.undoGroup.begin", json!({}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "paint.setFill", json!({"ids": [square.0], "color": "#00ff00"}));
    run(&mut s, "edit.undoGroup.end", json!({}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(fill_of(&s, square), "#ff0000", "the group is still undone");
    run(&mut s, "edit.redo", json!({}));
    run(&mut s, "symbol.exitEditing", json!({}));
    assert!(s.doc().unwrap().doc.symbol_edit.is_none());
    assert_eq!(fill_of(&s, square), "#00ff00");
}

/// While a symbol is edited, `symbol.place` with `parent`, and a script's `symbolItems.add()` on
/// another layer, put an instance of that symbol on the layer they name, and the symbol's art and
/// the editing layer stay as they were.
#[test]
fn an_instance_goes_on_a_named_layer_while_its_symbol_is_edited() {
    let (mut s, first, _) = two_instances();
    let home = s.doc().unwrap().doc.layer_containing(first).unwrap();
    run(&mut s, "layer.setProps", json!({"id": home.0, "name": "Home"}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let (symbols, art) = (format!("{:?}", s.doc().unwrap().doc.symbols), layer_art(&s));
    let e = s.execute("symbol.place", &json!({"name": "Box"})).unwrap_err().to_string();
    assert!(e.contains("can't hold an instance of itself"), "{e}");
    let placed = id(&run(&mut s, "symbol.place", json!({"name": "Box", "parent": home.0})));
    assert_eq!(s.doc().unwrap().doc.parent_of(placed), Some(home));
    let script = "var d = app.activeDocument, L = d.layers.getByName('Home'), n = L.symbolItems.length, i = L.symbolItems.add(d.symbols[0]);\
                  vc.log([L.symbolItems.length - n, L.pageItems[0] === i]);";
    let out = run(&mut s, "script.run", json!({"source": script, "name": "t.js"}));
    assert_eq!(out["log"], json!([[1, true]]));
    // `layer_art` reads the editing layer, so the symbol is still being edited.
    assert_eq!((format!("{:?}", s.doc().unwrap().doc.symbols), layer_art(&s)), (symbols, art));
}

/// While a symbol is edited, a shape command with `parent` puts its path on top of the layer it
/// names, and the symbol's art and the editing layer stay as they were.
#[test]
fn a_shape_goes_on_a_named_layer_while_a_symbol_is_edited() {
    let (mut s, first, _) = two_instances();
    let home = s.doc().unwrap().doc.layer_containing(first).unwrap();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let (symbols, art) = (format!("{:?}", s.doc().unwrap().doc.symbols), layer_art(&s));
    let isolation = s.doc().unwrap().isolation;
    for (cmd, params) in [
        ("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20, "parent": home.0})),
        ("shape.ellipse", json!({"x": 10, "y": 10, "width": 20, "height": 20, "parent": home.0})),
        ("shape.polygon", json!({"cx": 30, "cy": 30, "radius": 10, "parent": home.0})),
        ("shape.star", json!({"cx": 30, "cy": 30, "radius1": 10, "parent": home.0})),
        ("path.create", json!({"d": "M0 0 L9 0 L9 9 Z", "parent": home.0})),
    ] {
        let steps = s.doc().unwrap().history.undo.len();
        let made = id(&run(&mut s, cmd, params));
        let st = s.doc().unwrap();
        assert_eq!(st.doc.node(home).unwrap().children().unwrap().last().map(|n| n.id), Some(made), "{cmd}");
        assert_eq!(st.history.undo.len(), steps + 1, "{cmd}");
        assert_eq!(st.isolation, isolation, "{cmd}");
        assert_eq!((format!("{:?}", st.doc.symbols), layer_art(&s)), (symbols.clone(), art.clone()), "{cmd}");
    }
}

/// While a symbol is edited, the paths and the type a script makes in another layer, or in a group
/// there, are made in it, and the symbol's art stays as it was. The editing layer is locked, so art
/// made on it first would be refused.
#[test]
fn a_script_makes_art_in_another_container_while_the_editing_layer_is_locked() {
    let (mut s, first, _) = two_instances();
    let home = s.doc().unwrap().doc.layer_containing(first).unwrap();
    run(&mut s, "layer.setProps", json!({"id": home.0, "name": "Home"}));
    let group = id(&run(&mut s, "object.newGroup", json!({"parent": home.0})));
    run(&mut s, "object.setProps", json!({"ids": [group.0], "name": "G"}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().layer;
    run(&mut s, "layer.setProps", json!({"id": layer.0, "locked": true}));
    let (symbols, art) = (format!("{:?}", s.doc().unwrap().doc.symbols), layer_art(&s));
    let steps = s.doc().unwrap().history.undo.len();
    let script = "var d = app.activeDocument, L = d.layers.getByName('Home'), G = d.groupItems.getByName('G'), out = [];\
                  function made(c, o) { out.push(c.pageItems[0] === o); return o; }\
                  var cs = [L, G];\
                  for (var i = 0; i < cs.length; i++) { var c = cs[i];\
                  made(c, c.pathItems.add()); made(c, c.pathItems.rectangle(90, 10, 20, 20));\
                  made(c, c.pathItems.roundedRectangle(90, 10, 20, 20, 5, 5)); made(c, c.pathItems.ellipse(90, 10, 20, 20));\
                  made(c, c.pathItems.polygon(30, 30, 10, 6)); made(c, c.pathItems.star(30, 30, 10, 5, 5));\
                  made(c, c.textFrames.areaText(c.pathItems.rectangle(200, 10, 80, 60)));\
                  made(c, c.textFrames.pathText(c.pathItems.rectangle(200, 100, 80, 60))); }\
                  vc.log(out.length); vc.log(out.join()); vc.log([G.pathItems.length, G.textFrames.length]);";
    let out = run(&mut s, "script.run", json!({"source": script, "name": "t.js"}));
    assert_eq!(out["log"], json!([16, vec!["true"; 16].join(","), [6, 2]]));
    // `layer_art` reads the editing layer, so the symbol is still being edited.
    let st = s.doc().unwrap();
    assert_eq!((format!("{:?}", st.doc.symbols), layer_art(&s)), (symbols, art));
    assert_eq!(st.history.undo.len(), steps + 1);
}

/// While a symbol made from a compound path, a compound shape or a clip group is edited, the paths a
/// script makes in that object go into it, and the object stays the symbol's art instead of being
/// put in a group. A second, locked artboard is in the document, so the group is one the script
/// takes past `parent`.
#[test]
fn a_symbol_keeps_the_object_it_is_made_of_when_a_script_adds_paths_to_it() {
    fn kind(n: &Node) -> &'static str {
        match &n.kind {
            NodeKind::Compound { .. } => "object.compoundPath.make",
            NodeKind::Group { clip: true, .. } => "object.clippingMask.make",
            NodeKind::Group { .. } if n.is_compound_shape() => "object.compoundShape.make",
            _ => "other",
        }
    }
    for make in ["object.compoundPath.make", "object.compoundShape.make", "object.clippingMask.make"] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 300}));
        run(&mut s, "artboard.new", json!({"x": 1000, "y": 0, "width": 400, "height": 300}));
        run(&mut s, "artboard.setProps", json!({"index": 1, "locked": true}));
        let a = id(&run(&mut s, "shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})));
        let b = id(&run(&mut s, "shape.rectangle", json!({"x": 110, "y": 60, "width": 20, "height": 10})));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut s, make, json!({}));
        let made = s.doc().unwrap().doc.parent_of(a).unwrap();
        let instance = id(&run(&mut s, "symbol.new", json!({"name": "Box", "ids": [made.0]})));
        run(&mut s, "symbol.edit", json!({"id": instance.0}));
        let on_layer = layer_art(&s);
        assert_eq!(on_layer.len(), 1, "{make}");
        let art = |s: &Session| s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Box").unwrap().art.clone();
        assert_eq!((kind(&art(&s)), art(&s).children().unwrap().len()), (make, 2));
        let steps = s.doc().unwrap().history.undo.len();
        let script = "var o = app.activeDocument.activeLayer.pageItems[0], c = o.pathItems, n = c.length, b = o.geometricBounds;\
                      c.rectangle(b[1], b[0], 10, 10); c.ellipse(b[1], b[0], 10, 10, true); c.add(); vc.log(c.length - n);";
        let out = run(&mut s, "script.run", json!({"source": script, "name": "t.js"}));
        assert_eq!(out["log"], json!([3]), "{make}");
        assert_eq!((kind(&art(&s)), art(&s).children().unwrap().len()), (make, 5));
        assert_eq!(layer_art(&s), on_layer, "{make}");
        let st = s.doc().unwrap();
        assert!(!st.doc.symbol_edit.as_ref().unwrap().group, "{make}");
        assert_eq!(st.history.undo.len(), steps + 1, "{make}");
    }
}

#[test]
fn redefining_the_symbol_being_edited_leaves_symbol_editing_mode_in_the_same_step() {
    let (mut s, first, second) = two_instances();
    let other = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 200, "width": 30, "height": 30})));
    let layer = NodeId(run(&mut s, "symbol.edit", json!({"id": first.0}))["layer"].as_u64().unwrap());
    // The art on the editing layer can't redefine the symbol.
    let e = s.execute("symbol.update", &json!({"name": "Box"})).unwrap_err().to_string();
    assert!(e.contains("can't hold an instance of itself"), "{e}");
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "symbol.update", json!({"name": "Box", "ids": [other.0]}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none() && st.doc.node(layer).is_none());
    assert_eq!(st.history.undo.len(), steps + 1);
    // Every instance shows the new 30 × 30 art, and a later edit can't bring the old art back.
    assert!(close(bounds(&s, second), Rect::new(285.0, 185.0, 315.0, 215.0)), "{:?}", bounds(&s, second));
    run(&mut s, "shape.rectangle", json!({"x": 300, "y": 10, "width": 10, "height": 10}));
    assert!(close(bounds(&s, second), Rect::new(285.0, 185.0, 315.0, 215.0)), "{:?}", bounds(&s, second));
    // Undo goes back into the edit as it was.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    let st = s.doc().unwrap();
    assert_eq!(st.isolation, Some(layer));
    assert!(st.doc.symbol_edit.is_some());
}

#[test]
fn redefining_with_locked_art_keeps_the_text_edit_open() {
    let (mut s, first, _) = two_instances();
    let other = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 200, "width": 30, "height": 30})));
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(other).unwrap().locked = true;
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let text = id(&run(&mut s, "text.create", json!({"x": 200, "y": 200, "text": "Label", "size": 12})));
    assert!(layer_art(&s).contains(&text));
    s.select_tool("type", ViewInfo::default()).unwrap();
    run(&mut s, "select.set", json!({"ids": [text.0]}));
    s.set_tool_option("textSelection", &json!({"editing": text.0, "anchor": 0, "caret": 0}));
    assert!(s.tool_wants_text());

    let before = s.doc().unwrap().doc.clone();
    let error = s.execute("symbol.update", &json!({"name": "Box", "ids": [other.0]})).unwrap_err().to_string();
    assert!(error.contains("hidden or locked"), "{error}");
    assert!(s.tool_wants_text());
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Redefining a symbol while another symbol that holds an instance of it is edited scales that instance
/// once, on the editing layer and in the stored art, also after the mode is left.
#[test]
fn redefining_a_symbol_in_the_art_being_edited_scales_its_instance_once() {
    let (mut s, first, _) = two_instances();
    let plain = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 200, "width": 30, "height": 30})));
    let wide = id(&run(&mut s, "shape.rectangle", json!({"x": 100, "y": 220, "width": 120, "height": 20})));
    let card = id(&run(&mut s, "symbol.new", json!({"name": "Card", "ids": [first.0, plain.0]})));
    // The transform of the instance of Box in `nodes`.
    let nested = |nodes: &[std::sync::Arc<Node>]| {
        nodes.iter().find_map(|n| match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } if symbol == "Box" => Some(*xf),
            _ => None,
        })
    };
    let stored = |s: &Session| nested(s.doc().unwrap().doc.symbol("Card").unwrap().art.children().unwrap()).unwrap();
    let near = |a: craft_geom::Affine, b: craft_geom::Affine| a.as_coeffs().iter().zip(b.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-9);
    let was = stored(&s);
    run(&mut s, "symbol.edit", json!({"id": card.0}));

    run(&mut s, "symbol.update", json!({"name": "Box", "ids": [wide.0], "keepArt": true}));
    // Box was 80 × 40, and its new art is 120 × 20.
    let scaled = was * craft_geom::Affine::scale_non_uniform(1.5, 0.5);
    let d = &s.doc().unwrap().doc;
    let edit = d.symbol_edit.as_ref().expect("Card is still edited");
    let on_layer = nested(d.node(edit.layer).unwrap().children().unwrap()).unwrap();
    assert!(near(on_layer, edit.xf * scaled), "{on_layer:?} for {scaled:?}");
    assert!(near(stored(&s), scaled), "{:?} for {scaled:?}", stored(&s));
    run(&mut s, "symbol.exitEditing", json!({}));
    assert!(near(stored(&s), scaled), "{:?} for {scaled:?} after the edit", stored(&s));
}

/// Redefining the symbol being edited with `keepArt: true` also leaves symbol editing mode in the
/// same step; the art outside the editing layer stays ordinary art and stays selected, and the
/// art on the editing layer still can't redefine it.
#[test]
fn redefining_the_symbol_being_edited_with_keep_art_leaves_the_art_and_the_mode() {
    let (mut s, first, second) = two_instances();
    let other = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 200, "width": 30, "height": 30})));
    let layer = NodeId(run(&mut s, "symbol.edit", json!({"id": first.0}))["layer"].as_u64().unwrap());
    let e = s.execute("symbol.update", &json!({"name": "Box", "keepArt": true})).unwrap_err().to_string();
    assert!(e.contains("can't hold an instance of itself"), "{e}");
    let steps = s.doc().unwrap().history.undo.len();
    let r = run(&mut s, "symbol.update", json!({"name": "Box", "ids": [other.0], "keepArt": true}));
    assert!(r["id"].is_null(), "{r}");
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none() && st.doc.node(layer).is_none());
    assert_eq!(st.history.undo.len(), steps + 1);
    assert!(matches!(st.doc.node(other).map(|n| &n.kind), Some(NodeKind::Path { .. })), "the art stays ordinary art");
    assert_eq!(st.selection.objects, vec![other], "the art stays selected");
    assert!(is_instance(&s, first), "the instance editing was entered from is still an instance");
    assert!(close(bounds(&s, second), Rect::new(285.0, 185.0, 315.0, 215.0)), "{:?}", bounds(&s, second));
}

#[test]
fn leaving_goes_back_to_the_isolation_before_and_undo_keeps_a_group_isolated_inside() {
    let (mut s, first, _) = two_instances();
    // The instance in an isolated group.
    let other = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 200, "width": 20, "height": 20})));
    run(&mut s, "select.set", json!({"ids": [first.0, other.0]}));
    let group = id(&run(&mut s, "object.group", json!({})));
    run(&mut s, "object.isolate", json!({"id": group.0}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(s.doc().unwrap().isolation, Some(group));
    // A group isolated inside the symbol's art stays isolated through an undo.
    let layer = NodeId(run(&mut s, "symbol.edit", json!({"id": first.0}))["layer"].as_u64().unwrap());
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 10, "height": 10}));
    let art: Vec<u64> = layer_art(&s).iter().map(|i| i.0).collect();
    run(&mut s, "select.set", json!({ "ids": art }));
    let inner = id(&run(&mut s, "object.group", json!({})));
    run(&mut s, "object.isolate", json!({"id": inner.0}));
    run(&mut s, "select.all", json!({}));
    run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().isolation, Some(inner));
    run(&mut s, "object.exitIsolation", json!({}));
    assert_eq!(s.doc().unwrap().isolation, Some(layer));
    run(&mut s, "object.exitIsolation", json!({}));
    assert_eq!(s.doc().unwrap().isolation, Some(group));
    // Deleting the editing layer goes back there too.
    let layer = NodeId(run(&mut s, "symbol.edit", json!({"id": first.0}))["layer"].as_u64().unwrap());
    run(&mut s, "layer.delete", json!({"ids": [layer.0]}));
    assert_eq!(s.doc().unwrap().isolation, Some(group));
}

#[test]
fn leaving_after_a_save_keeps_the_document_saved() {
    let (mut s, first, _) = two_instances();
    for edit in [false, true] {
        run(&mut s, "symbol.edit", json!({"id": first.0}));
        if edit {
            run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
        }
        // The save leaves the editing layer out of the file.
        s.doc_mut().unwrap().mark_saved();
        run(&mut s, "symbol.exitEditing", json!({}));
        let st = s.doc().unwrap();
        assert!(!st.is_dirty(), "edit: {edit}");
        assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none(), "edit: {edit}");
    }
}

#[test]
fn deleting_the_editing_layer_leaves_symbol_editing_mode() {
    let (mut s, first, _) = two_instances();
    let layer = NodeId(run(&mut s, "symbol.edit", json!({"id": first.0}))["layer"].as_u64().unwrap());
    run(&mut s, "layer.delete", json!({"ids": [layer.0]}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.doc.node(layer).is_none());
    assert_eq!(st.isolation, None);
    assert!(st.active_layer.is_some_and(|l| st.doc.node(l).is_some()));
    assert!(is_instance(&s, first));
}

/// Leaving after an edit is part of that edit's undo step: one Undo takes the edit back and returns to the mode, and
/// Redo makes the edit again and leaves. The edits before it keep their own steps.
#[test]
fn undo_and_redo_restore_the_art_every_instance_shows_and_the_mode() {
    let (mut s, first, second) = two_instances();
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().layer;
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
    let name = s.doc().unwrap().history.undo.last().unwrap().described();
    run(&mut s, "symbol.exitEditing", json!({}));
    let undo = &s.doc().unwrap().history.undo;
    assert_eq!(undo.len(), steps + 3, "entering and the two moves");
    assert_eq!(undo.last().unwrap().described(), name);
    for (command, x, editing) in [
        ("edit.undo", 270.0, true),
        ("edit.undo", 260.0, true),
        ("edit.undo", 260.0, false),
        ("edit.redo", 260.0, true),
        ("edit.redo", 270.0, true),
        ("edit.redo", 275.0, false),
    ] {
        run(&mut s, command, json!({}));
        assert!(close(bounds(&s, second), Rect::new(x, 180.0, x + 80.0, 220.0)), "{command} to {x}: {:?}", bounds(&s, second));
        let st = s.doc().unwrap();
        assert_eq!((st.doc.symbol_edit.is_some(), st.isolation), (editing, editing.then_some(layer)), "{command} to {x}");
    }
}

/// Leaving after the last edit was undone joins the step of the edit before it. The undone edit is gone from Redo.
#[test]
fn leaving_after_undoing_the_second_edit_joins_the_step_of_the_first() {
    let (mut s, first, second) = two_instances();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "symbol.exitEditing", json!({}));
    let h = &s.doc().unwrap().history;
    assert_eq!((h.undo.len(), h.redo.len()), (steps, 0));
    for (command, x, editing) in [("edit.undo", 260.0, true), ("edit.redo", 270.0, false)] {
        run(&mut s, command, json!({}));
        assert!(close(bounds(&s, second), Rect::new(x, 180.0, x + 80.0, 220.0)), "{command}: {:?}", bounds(&s, second));
        assert_eq!(s.doc().unwrap().doc.symbol_edit.is_some(), editing, "{command}");
    }
}

/// An undo group or a batch can enter the mode and edit the symbol in one undo step. Leaving after it joins that step,
/// so one Undo gives the document from before it.
#[test]
fn leaving_after_a_step_that_entered_and_edited_the_symbol_joins_it() {
    for entered_by in ["undo group", "batch"] {
        let (mut s, first, _) = two_instances();
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        let (entry, by) = (json!({"id": first.0}), json!({"dx": 10, "dy": 0}));
        if entered_by == "batch" {
            let commands = json!([{"command": "symbol.edit", "params": entry}, {"command": "object.move", "params": by}]);
            run(&mut s, "command.batch", json!({"commands": commands}));
        } else {
            run(&mut s, "edit.undoGroup.begin", json!({}));
            run(&mut s, "symbol.edit", entry);
            run(&mut s, "object.move", by);
            run(&mut s, "edit.undoGroup.end", json!({}));
        }
        assert!(s.doc().unwrap().doc.symbol_edit.is_some(), "{entered_by}");
        run(&mut s, "symbol.exitEditing", json!({}));
        let left = s.doc().unwrap().doc.clone();
        assert!(left.symbol_edit.is_none(), "{entered_by}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{entered_by}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before, "{entered_by}: Undo");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.doc().unwrap().doc, left, "{entered_by}: Redo");
    }
}

/// A symbol picked in the Symbols panel after the last edit makes no undo step: Undo after leaving takes the edit back
/// and keeps the picked symbol current.
#[test]
fn undoing_the_last_edit_after_leaving_keeps_the_symbol_picked_after_it() {
    let (mut s, first, second) = two_instances();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "symbol.new", json!({"name": "Small"}));
    run(&mut s, "symbol.setCurrent", json!({"name": "Box"}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "symbol.setCurrent", json!({"name": "Small"}));
    run(&mut s, "symbol.exitEditing", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(close(bounds(&s, second), Rect::new(260.0, 180.0, 340.0, 220.0)), "{:?}", bounds(&s, second));
    assert_eq!(s.doc().unwrap().doc.unknown.get("currentSymbol").and_then(Value::as_str), Some("Small"));
}

#[test]
fn instances_of_one_symbol_only_and_no_instance_of_itself() {
    let (mut s, first, _) = two_instances();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    let other = id(&run(&mut s, "symbol.new", json!({"name": "Small"})));
    run(&mut s, "select.set", json!({"ids": [first.0, other.0]}));
    let e = s.execute("symbol.edit", &json!({})).unwrap_err().to_string();
    assert!(e.contains("select instances of one symbol"), "{e}");
    let e = s.execute("symbol.edit", &json!({"ids": [first.0, other.0]})).unwrap_err().to_string();
    assert!(e.contains("select instances of one symbol"), "{e}");
    assert!(s.execute("symbol.edit", &json!({"ids": [first.0, 999_999]})).is_err());
    assert!(s.doc().unwrap().doc.symbol_edit.is_none());
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let e = s.execute("symbol.place", &json!({"name": "Box"})).unwrap_err().to_string();
    assert!(e.contains("can't hold an instance of itself"), "{e}");
    assert_eq!(layer_art(&s).len(), 1);
    // An instance of another symbol may go in.
    run(&mut s, "symbol.place", json!({"name": "Small"}));
    assert_eq!(layer_art(&s).len(), 2);
}

#[test]
fn other_editing_modes_and_symbol_editing_do_not_overlap() {
    let (mut s, first, second) = two_instances();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    assert!(s.execute("object.pattern.make", &json!({})).is_err());
    assert!(s.execute("transparency.editOpacityMask", &json!({})).is_err());
    // Editing another symbol from the panel ends this edit first.
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "symbol.exitEditing", json!({}));
    run(&mut s, "select.set", json!({"ids": [second.0]}));
    run(&mut s, "symbol.edit", json!({}));
    run(&mut s, "symbol.edit", json!({"name": "Box", "x": 50, "y": 50}));
    assert_eq!(s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().instance, None);
    assert_eq!(s.doc().unwrap().doc.layers.iter().filter(|l| l.name.as_deref() == Some("Box")).count(), 1);
}

/// Editing another symbol at a place off the canvas fails and keeps the current edit open.
#[test]
fn a_switch_to_another_symbol_that_fails_keeps_the_current_edit() {
    let (mut s, first, _) = two_instances();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 200, "width": 20, "height": 20}));
    run(&mut s, "symbol.new", json!({"name": "Dot"}));
    let layer = NodeId(run(&mut s, "symbol.edit", json!({"id": first.0}))["layer"].as_u64().unwrap());
    let e = s.execute("symbol.edit", &json!({"name": "Dot", "x": 1e300})).unwrap_err().to_string();
    assert!(e.contains("exceed the canvas"), "{e}");
    let st = s.doc().unwrap();
    assert_eq!(st.doc.symbol_edit.as_ref().map(|e| (e.symbol.as_str(), e.layer)), Some(("Box", layer)));
    assert_eq!((st.isolation, st.active_layer), (Some(layer), Some(layer)));
    assert!(st.doc.node(layer).is_some());
}

/// While a symbol is edited, art outside the editing layer is not isolated, so leaving isolation
/// mode leaves symbol editing mode.
#[test]
fn art_outside_the_editing_layer_is_not_isolated_while_a_symbol_is_edited() {
    let (mut s, first, _) = two_instances();
    let other = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 200, "width": 20, "height": 20})));
    run(&mut s, "select.set", json!({"ids": [first.0]}));
    let layer = NodeId(run(&mut s, "symbol.edit", json!({"id": first.0}))["layer"].as_u64().unwrap());
    let e = s.execute("object.isolate", &json!({"id": other.0})).unwrap_err().to_string();
    assert!(e.contains("outside the isolated group"), "{e}");
    assert_eq!(s.doc().unwrap().isolation, Some(layer));
    // Isolation that names art outside the layer (a stale state) still leaves the mode.
    s.doc_mut().unwrap().isolation = Some(other);
    run(&mut s, "object.exitIsolation", json!({}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.doc.node(layer).is_none());
    assert_eq!(st.isolation, None);
    assert_eq!(st.selection.objects, vec![first]);
}

#[test]
fn renaming_deleting_and_saving_while_a_symbol_is_edited() {
    let (mut s, first, _) = two_instances();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().layer;
    // Saving leaves the editing layer out; the symbol already holds the edit.
    let saved = s.doc().unwrap().doc.without_edit_modes().into_owned();
    assert!(saved.symbol_edit.is_none() && saved.node(layer).is_none());
    assert!(saved.symbols[0].art.geometric_bounds().is_some());
    run(&mut s, "symbol.options", json!({"name": "Box", "newName": "Crate"}));
    let st = s.doc().unwrap();
    assert_eq!(st.doc.symbol_edit.as_ref().unwrap().symbol, "Crate");
    assert_eq!(st.doc.node(layer).and_then(|l| l.name.clone()).as_deref(), Some("Crate"));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    // Deleting the symbol being edited leaves the mode in the same step.
    run(&mut s, "symbol.delete", json!({"name": "Crate"}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none() && st.doc.node(layer).is_none());
    assert!(st.doc.symbols.is_empty());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().isolation, Some(layer));
}

/// Deleting several symbols, the one being edited among them, leaves the mode in the same step.
#[test]
fn deleting_several_symbols_with_the_edited_one_leaves_the_mode() {
    let (mut s, first, _) = two_instances();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 200, "width": 20, "height": 20}));
    run(&mut s, "symbol.new", json!({"name": "Dot"}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().layer;
    run(&mut s, "symbol.delete", json!({"names": ["Dot", "Box"]}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.isolation.is_none() && st.doc.node(layer).is_none());
    assert!(st.doc.symbols.is_empty());
}

/// Editing a dynamic symbol keeps each instance's appearance changes to the objects its art still
/// has, and drops the changes to an object the edit deleted.
#[test]
fn editing_a_dynamic_symbol_keeps_the_instances_changes_to_the_objects_still_there() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let a = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})));
    let b = id(&run(&mut s, "shape.rectangle", json!({"x": 60, "y": 10, "width": 40, "height": 40})));
    let inst = id(&run(&mut s, "symbol.new", json!({"name": "Pair", "ids": [a.0, b.0], "type": "dynamic"})));
    run(&mut s, "symbol.instance.setAppearance", json!({"id": inst.0, "path": [0], "fill": "#00ff00"}));
    run(&mut s, "symbol.instance.setAppearance", json!({"id": inst.0, "path": [1], "fill": "#ff0000"}));
    // Each change by the path it names and the color it paints.
    let changes = |s: &Session| -> Vec<(Vec<u32>, String)> {
        let n = s.doc().unwrap().doc.node(inst).unwrap().clone();
        n.extras().symbol_overrides.iter().map(|o| (o.path.clone(), o.fill.as_ref().and_then(|p| p.color()).unwrap().to_hex())).collect()
    };
    let other = id(&run(&mut s, "symbol.place", json!({"name": "Pair", "x": 200, "y": 200})));
    run(&mut s, "symbol.edit", json!({"id": other.0}));
    let art = layer_art(&s);
    assert_eq!(art.len(), 2);
    // Deleting the first object: the change to the second follows it to the first place.
    run(&mut s, "select.set", json!({"ids": [art[0].0]}));
    run(&mut s, "edit.clear", json!({}));
    assert_eq!(changes(&s), vec![(vec![0], "#ff0000".to_string())], "the change to the deleted object goes");
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(changes(&s), vec![(vec![0], "#ff0000".to_string())]);
    assert!(s.doc().unwrap().doc.node(inst).is_some_and(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })));
}

/// The stored art of the symbol "Box".
fn box_art(s: &Session) -> std::sync::Arc<Node> {
    s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Box").expect("the symbol").art.clone()
}

/// Puts the edited symbol's one object on a new sublayer of the editing layer → (the object, the
/// sublayer).
fn art_on_a_sublayer(s: &mut Session) -> (NodeId, NodeId) {
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().expect("editing a symbol").layer;
    let art = layer_art(s)[0];
    let sub = id(&run(s, "layer.newSublayer", json!({"parent": layer.0})));
    s.edit("Move to Sublayer", |d, _| {
        let object = d.remove(art)?;
        d.insert(Some(sub), usize::MAX, (*object).clone())?;
        Ok(())
    })
    .unwrap();
    (art, sub)
}

fn holds_a_ruler_guide(n: &Node) -> bool {
    let mut found = false;
    n.walk(&mut |c| found |= c.is_ruler_guide());
    found
}

/// A ruler guide on a sublayer of the editing layer is not the symbol's art, as one directly on the
/// layer is not: adding it is no edit of the symbol, the symbol never holds it, and it stays in the
/// document once when the mode ends and when the symbol is edited again.
#[test]
fn a_ruler_guide_on_a_sublayer_of_the_editing_layer_is_not_the_symbols_art() {
    let (mut s, first, _) = two_instances();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let (art, sub) = art_on_a_sublayer(&mut s);
    let stored = box_art(&s);
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 120, "layer": sub.0}));
    assert!(std::sync::Arc::ptr_eq(&stored, &box_art(&s)), "adding a guide leaves the symbol's art alone");

    run(&mut s, "select.set", json!({"ids": [art.0]}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    let moved = box_art(&s);
    assert!(!std::sync::Arc::ptr_eq(&stored, &moved), "the move is an edit of the symbol");
    assert!(!holds_a_ruler_guide(&moved), "the symbol's art is stored without the guide");
    let guides = |s: &Session| s.doc().unwrap().doc.ruler_guides();
    assert_eq!(guides(&s).iter().map(|g| g.layer).collect::<Vec<_>>(), [Some(sub)], "the guide stays on the sublayer");

    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(guides(&s).len(), 1, "the guide stays in the document");
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    assert_eq!(guides(&s).len(), 1, "editing the symbol again brings no second guide");
    // Now the symbol has the sublayer from the start.
    let sub = layer_art(&s)[0];
    run(&mut s, "guide.add", json!({"vertical": false, "pos": 60, "layer": sub.0}));
    assert!(!s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().changed, "a guide on that sublayer is no edit of the symbol");
}

/// Leaving without an edit of the symbol's art keeps a ruler guide added to a sublayer of the
/// editing layer in the undo group that entered the mode.
#[test]
fn leaving_after_a_group_that_entered_and_added_a_guide_keeps_the_guide() {
    let (mut s, first, _) = two_instances();
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    art_on_a_sublayer(&mut s);
    run(&mut s, "symbol.exitEditing", json!({}));

    run(&mut s, "edit.undoGroup.begin", json!({}));
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    let sub = layer_art(&s)[0];
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 120, "layer": sub.0}));
    run(&mut s, "edit.undoGroup.end", json!({}));
    run(&mut s, "symbol.exitEditing", json!({}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none());
    assert_eq!(st.doc.ruler_guides().iter().map(|g| g.pos).collect::<Vec<_>>(), [120.0], "the guide stays in the document");
}

/// The editing layer of a pixel-aligned symbol takes the snapped art back and keeps the ruler
/// guides on its sublayers.
#[test]
fn snapped_symbol_art_keeps_the_ruler_guides_on_the_sublayers_shown() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let instance = id(&run(&mut s, "symbol.new", json!({"name": "Box", "alignToPixelGrid": true})));
    run(&mut s, "symbol.edit", json!({"id": instance.0}));
    let (art, sub) = art_on_a_sublayer(&mut s);
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 120, "layer": sub.0}));
    run(&mut s, "select.set", json!({"ids": [art.0]}));
    run(&mut s, "object.move", json!({"dx": 3.4, "dy": 0}));
    let at = bounds(&s, art);
    assert!(close(at, Rect::new(103.0, 50.0, 183.0, 90.0)), "the layer shows the snapped art: {at:?}");
    assert_eq!(s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.layer).collect::<Vec<_>>(), [Some(sub)], "the guide stays on the sublayer");
    assert!(!holds_a_ruler_guide(&box_art(&s)), "the symbol's art is stored without the guide");
}

/// An instance of the edited dynamic symbol inside another symbol's art keeps its appearance
/// changes on the same objects when the edit reorders them, and drops the change to an object the
/// edit deleted.
#[test]
fn an_instance_inside_another_symbols_art_follows_an_edit_of_its_dynamic_symbol() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let a = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})));
    let b = id(&run(&mut s, "shape.rectangle", json!({"x": 60, "y": 10, "width": 40, "height": 40})));
    let inst = id(&run(&mut s, "symbol.new", json!({"name": "Pair", "ids": [a.0, b.0], "type": "dynamic"})));
    run(&mut s, "symbol.instance.setAppearance", json!({"id": inst.0, "path": [0], "fill": "#00ff00"}));
    run(&mut s, "symbol.instance.setAppearance", json!({"id": inst.0, "path": [1], "fill": "#ff0000"}));
    run(&mut s, "symbol.new", json!({"name": "Outer", "ids": [inst.0]}));
    // The changes of the instance of "Pair" in the art of "Outer", by path and color.
    let nested = |s: &Session| -> Vec<(Vec<u32>, String)> {
        let d = &s.doc().unwrap().doc;
        let outer = d.symbols.iter().find(|x| x.name == "Outer").expect("Outer");
        let mut out = vec![];
        outer.art.walk(&mut |n| {
            if matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Pair") {
                out.extend(n.extras().symbol_overrides.iter().map(|o| (o.path.clone(), o.fill.as_ref().and_then(|p| p.color()).unwrap().to_hex())));
            }
        });
        out
    };
    let start = vec![(vec![0], "#00ff00".to_string()), (vec![1], "#ff0000".to_string())];
    assert_eq!(nested(&s), start);
    let other = id(&run(&mut s, "symbol.place", json!({"name": "Pair", "x": 200, "y": 200})));
    run(&mut s, "symbol.edit", json!({"id": other.0}));
    let art = layer_art(&s);
    assert_eq!(art.len(), 2);
    // Sending the second object to the back: each change follows its object.
    run(&mut s, "select.set", json!({"ids": [art[1].0]}));
    run(&mut s, "object.arrange.sendToBack", json!({}));
    assert_eq!(layer_art(&s), vec![art[1], art[0]]);
    assert_eq!(nested(&s), vec![(vec![1], "#00ff00".to_string()), (vec![0], "#ff0000".to_string())]);
    // Deleting the first object: the change to it goes.
    run(&mut s, "select.set", json!({"ids": [art[0].0]}));
    run(&mut s, "edit.clear", json!({}));
    assert_eq!(nested(&s), vec![(vec![0], "#ff0000".to_string())]);
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(nested(&s), vec![(vec![0], "#ff0000".to_string())]);
}

/// Instances of the edited dynamic symbol in a pattern tile, a graph design and an art brush keep
/// their appearance changes on the same objects when the edit reorders them, and drop the change
/// to an object the edit deleted.
#[test]
fn instances_in_pattern_tiles_graph_designs_and_brushes_follow_an_edit_of_their_dynamic_symbol() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let a = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})));
    let b = id(&run(&mut s, "shape.rectangle", json!({"x": 60, "y": 10, "width": 40, "height": 40})));
    let inst = id(&run(&mut s, "symbol.new", json!({"name": "Pair", "ids": [a.0, b.0], "type": "dynamic"})));
    run(&mut s, "symbol.instance.setAppearance", json!({"id": inst.0, "path": [0], "fill": "#00ff00"}));
    run(&mut s, "symbol.instance.setAppearance", json!({"id": inst.0, "path": [1], "fill": "#ff0000"}));
    run(&mut s, "object.pattern.make", json!({"ids": [inst.0], "name": "Tile", "edit": false}));
    run(&mut s, "select.set", json!({"ids": [inst.0]}));
    run(&mut s, "graph.design", json!({"new": "Pairs"}));
    run(&mut s, "brush.new", json!({"type": "art", "name": "Pair Band", "ids": [inst.0]}));
    // A stored entry that does not parse, and a field the brush definition does not read, are kept.
    let junk = json!({"name": "Unreadable", "kind": 7});
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(Value::Array(entries)) = doc.unknown.get_mut(vectorcraft_brush::DOC_KEY) else { panic!("no stored brushes") };
    entries.iter_mut().filter(|e| e["name"] == "Pair Band").for_each(|e| e["note"] = json!("kept"));
    entries.push(junk.clone());
    // The changes of each instance of "Pair" in `n`, by path and color.
    fn changes(n: &Node, out: &mut Vec<(Vec<u32>, String)>) {
        n.walk(&mut |n| {
            if matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Pair") {
                out.extend(n.extras().symbol_overrides.iter().map(|o| (o.path.clone(), o.fill.as_ref().and_then(|p| p.color()).unwrap().to_hex())));
            }
        });
    }
    // The changes in the tile, the graph design and the brush.
    let held = |s: &Session| -> [Vec<(Vec<u32>, String)>; 3] {
        let d = &s.doc().unwrap().doc;
        let mut out: [Vec<(Vec<u32>, String)>; 3] = Default::default();
        d.patterns.iter().filter(|p| p.name == "Tile").flat_map(|p| &p.art).for_each(|n| changes(n, &mut out[0]));
        d.graph_designs.iter().for_each(|g| changes(&g.art, &mut out[1]));
        let brush = vectorcraft_brush::find(d, "Pair Band").expect("the brush");
        brush.art().into_iter().for_each(|n| changes(n, &mut out[2]));
        out
    };
    let start = vec![(vec![0], "#00ff00".to_string()), (vec![1], "#ff0000".to_string())];
    assert_eq!(held(&s), [start.clone(), start.clone(), start]);
    let other = id(&run(&mut s, "symbol.place", json!({"name": "Pair", "x": 200, "y": 200})));
    run(&mut s, "symbol.edit", json!({"id": other.0}));
    let art = layer_art(&s);
    assert_eq!(art.len(), 2);
    // Sending the second object to the back: each change follows its object.
    run(&mut s, "select.set", json!({"ids": [art[1].0]}));
    run(&mut s, "object.arrange.sendToBack", json!({}));
    let swapped = vec![(vec![1], "#00ff00".to_string()), (vec![0], "#ff0000".to_string())];
    assert_eq!(held(&s), [swapped.clone(), swapped.clone(), swapped]);
    // Deleting the first object: the change to it goes.
    run(&mut s, "select.set", json!({"ids": [art[0].0]}));
    run(&mut s, "edit.clear", json!({}));
    let left = vec![(vec![0], "#ff0000".to_string())];
    assert_eq!(held(&s), [left.clone(), left.clone(), left.clone()]);
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(held(&s), [left.clone(), left.clone(), left]);
    let stored = &s.doc().unwrap().doc.unknown[vectorcraft_brush::DOC_KEY];
    assert!(stored.as_array().is_some_and(|a| a.contains(&junk)), "{stored}");
    assert!(stored.as_array().is_some_and(|a| a.iter().any(|e| e["name"] == "Pair Band" && e["note"] == "kept")), "{stored}");
}

/// An instance of a dynamic symbol that is the opacity mask of an object on a layer keeps its
/// appearance changes on the same objects when the edit reorders them, and drops the change to an
/// object the edit deleted.
#[test]
fn an_instance_in_an_opacity_mask_follows_an_edit_of_its_dynamic_symbol() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let a = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})));
    let b = id(&run(&mut s, "shape.rectangle", json!({"x": 60, "y": 10, "width": 40, "height": 40})));
    let inst = id(&run(&mut s, "symbol.new", json!({"name": "Pair", "ids": [a.0, b.0], "type": "dynamic"})));
    run(&mut s, "symbol.instance.setAppearance", json!({"id": inst.0, "path": [0], "fill": "#00ff00"}));
    run(&mut s, "symbol.instance.setAppearance", json!({"id": inst.0, "path": [1], "fill": "#ff0000"}));
    let masked = id(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 120, "height": 60})));
    run(&mut s, "select.set", json!({"ids": [inst.0]}));
    run(&mut s, "object.arrange.bringToFront", json!({}));
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [masked.0, inst.0]}));
    // The changes of the instance of "Pair" in the masked object's mask, by path and color.
    let held = |s: &Session| -> Vec<(Vec<u32>, String)> {
        let d = &s.doc().unwrap().doc;
        let mask = d.node(masked).and_then(|n| n.extras().mask.clone()).expect("the opacity mask");
        let mut out = vec![];
        vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |n| {
            if matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Pair") {
                out.extend(n.extras().symbol_overrides.iter().map(|o| (o.path.clone(), o.fill.as_ref().and_then(|p| p.color()).unwrap().to_hex())));
            }
        });
        out
    };
    assert_eq!(held(&s), vec![(vec![0], "#00ff00".to_string()), (vec![1], "#ff0000".to_string())]);
    let other = id(&run(&mut s, "symbol.place", json!({"name": "Pair", "x": 200, "y": 200})));
    run(&mut s, "symbol.edit", json!({"id": other.0}));
    let art = layer_art(&s);
    assert_eq!(art.len(), 2);
    // Sending the second object to the back: each change follows its object.
    run(&mut s, "select.set", json!({"ids": [art[1].0]}));
    run(&mut s, "object.arrange.sendToBack", json!({}));
    assert_eq!(held(&s), vec![(vec![1], "#00ff00".to_string()), (vec![0], "#ff0000".to_string())]);
    // Deleting the first object: the change to it goes.
    run(&mut s, "select.set", json!({"ids": [art[0].0]}));
    run(&mut s, "edit.clear", json!({}));
    assert_eq!(held(&s), vec![(vec![0], "#ff0000".to_string())]);
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(held(&s), vec![(vec![0], "#ff0000".to_string())]);
}

#[test]
fn undo_back_into_an_earlier_edit_leaves_it_to_its_own_isolation() {
    let (mut s, first, second) = two_instances();
    let other = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 200, "width": 20, "height": 20})));
    run(&mut s, "select.set", json!({"ids": [second.0, other.0]}));
    let group = id(&run(&mut s, "object.group", json!({})));
    // The first edit is entered with nothing isolated.
    run(&mut s, "symbol.edit", json!({"id": first.0}));
    run(&mut s, "object.move", json!({"dx": 10, "dy": 0}));
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(s.doc().unwrap().isolation, None);
    // The second edit is entered with the group isolated.
    run(&mut s, "object.isolate", json!({"id": group.0}));
    run(&mut s, "symbol.edit", json!({"id": second.0}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().isolation, Some(group));
    // Back in the first edit, leaving it goes back to what it was entered from.
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(s.doc().unwrap().isolation, None);
}

#[test]
fn undoing_entry_with_a_group_isolated_inside_the_art_goes_back_to_before() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let a = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})));
    let b = id(&run(&mut s, "shape.rectangle", json!({"x": 40, "y": 10, "width": 20, "height": 20})));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let inner = id(&run(&mut s, "object.group", json!({})));
    let c = id(&run(&mut s, "shape.rectangle", json!({"x": 10, "y": 40, "width": 20, "height": 20})));
    run(&mut s, "select.set", json!({"ids": [inner.0, c.0]}));
    let instance = id(&run(&mut s, "symbol.new", json!({"name": "Pair"})));
    let before = s.doc().unwrap().active_layer;
    assert!(before.is_some());
    run(&mut s, "symbol.edit", json!({"id": instance.0}));
    let layer = s.doc().unwrap().doc.symbol_edit.as_ref().unwrap().layer;
    let group = {
        let st = s.doc().unwrap();
        layer_art(&s).into_iter().find(|i| st.doc.node(*i).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. }))).expect("a group")
    };
    run(&mut s, "object.isolate", json!({"id": group.0}));
    assert_eq!(s.doc().unwrap().isolation, Some(group));
    run(&mut s, "edit.undo", json!({}));
    let st = s.doc().unwrap();
    assert!(st.doc.symbol_edit.is_none() && st.doc.node(layer).is_none());
    assert_eq!(st.isolation, None);
    assert_eq!(st.active_layer, before);
}

/// The text wrap of the area type in `n`.
fn wrap_in(n: &Node) -> Vec<vectorcraft_doc::WrapShape> {
    let mut wrap = None;
    n.walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            wrap = Some(t.wrap.clone());
        }
    });
    wrap.expect("area type")
}

#[test]
fn moving_a_wrap_object_in_the_edit_gives_the_symbol_the_new_text_wrap() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    let text = "word ".repeat(200);
    let t = id(&run(&mut s, "text.create", json!({"x": 0, "y": 0, "text": text, "size": 12, "area": {"width": 400, "height": 400}})));
    let r = id(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 50, "width": 200, "height": 100})));
    run(&mut s, "select.set", json!({"ids": [r.0]}));
    run(&mut s, "object.textWrap.make", json!({}));
    run(&mut s, "select.set", json!({"ids": [t.0, r.0]}));
    let instance = id(&run(&mut s, "symbol.new", json!({"name": "Wrapped"})));
    fn definition(s: &Session) -> &Node {
        &s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Wrapped").expect("the symbol").art
    }
    fn check_moved_wrap(art: &Node, original_x: f64) -> Vec<vectorcraft_doc::WrapShape> {
        let children = art.children().expect("the frame and wrap object");
        let text = children
            .iter()
            .find_map(|n| match &n.kind {
                NodeKind::Text(t) => Some(t),
                _ => None,
            })
            .expect("area text");
        let (shape, wrap) = children.iter().find_map(|n| Some((n, n.extras().wrap?))).expect("the wrap object");
        let mut path = vectorcraft_doc::text::wrap_outline(shape);
        path.transform(text.xf.inverse());
        let actual = wrap_in(art);
        assert_eq!(actual, [vectorcraft_doc::WrapShape { member_ends: Vec::new(), path, wrap }]);
        assert!(actual[0].path.bounds().unwrap().x0 > original_x + 100.0, "the wrap moved with the object");
        actual
    }
    let original_x = wrap_in(definition(&s))[0].path.bounds().unwrap().x0;
    run(&mut s, "symbol.edit", json!({"id": instance.0}));
    let (layer, rect) = {
        let st = s.doc().unwrap();
        let layer = st.doc.symbol_edit.as_ref().unwrap().layer;
        let rect = layer_art(&s).into_iter().find(|i| st.doc.node(*i).is_some_and(|n| n.extras().wrap.is_some())).expect("the wrap object");
        (layer, rect)
    };
    run(&mut s, "select.set", json!({"ids": [rect.0]}));
    run(&mut s, "object.move", json!({"dx": 150, "dy": 0}));
    // The placed layer and the definition compute their wrap outlines in their own coordinates.
    check_moved_wrap(s.doc().unwrap().doc.node(layer).unwrap(), original_x);
    let stored = check_moved_wrap(definition(&s), original_x);
    run(&mut s, "symbol.exitEditing", json!({}));
    assert_eq!(wrap_in(definition(&s)), stored);
}
