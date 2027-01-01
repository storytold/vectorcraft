//! The Layers panel's commands: rows at every depth (layers, sublayers, groups, objects) are
//! clickable, highlighted and targeted; their art is selected through the selection column; rows
//! move, copy and reparent with validation; and the panel menu's operations (merge, flatten,
//! release to layers, reverse, template, others/all) are single undo steps.

use serde_json::{Value, json};
use vectorcraft_doc::{Effect, LayerColor, Node, NodeId, NodeKind};

use crate::*;

include!("../../../engine/src/tests/support/layers.rs");

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn ids(v: &Value) -> Vec<NodeId> {
    v["ids"].as_array().unwrap().iter().map(|i| NodeId(i.as_u64().unwrap())).collect()
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    id(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn parent(s: &Session, id: NodeId) -> Option<NodeId> {
    s.doc().unwrap().doc.parent_of(id)
}

fn children(s: &Session, id: NodeId) -> Vec<NodeId> {
    node(s, id).children().unwrap().iter().map(|c| c.id).collect()
}

fn undos(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Layer 1 holding a sublayer `sub` with a rectangle `a` and a group `g` of rectangle `b`, plus a
/// rectangle `c` on Layer 1 itself → (layer, sub, a, g, b, c). Nothing selected.
fn tree(s: &mut Session) -> (NodeId, NodeId, NodeId, NodeId, NodeId, NodeId) {
    let layer = s.doc().unwrap().doc.layers[0].id;
    let c = rect(s, 300.0);
    let sub = id(&run(s, "layer.newSublayer", json!({"name": "Sub"})));
    let a = rect(s, 0.0);
    let b = rect(s, 100.0);
    run(s, "select.set", json!({"ids": [b.0]}));
    let g = id(&run(s, "object.group", json!({})));
    run(s, "select.none", json!({}));
    (layer, sub, a, g, b, c)
}

#[test]
fn art_in_a_sublayer_is_selected_as_objects_not_the_sublayer() {
    let mut s = session();
    let (_, sub, a, g, _, c) = tree(&mut s);
    assert_eq!(parent(&s, a), Some(sub), "new art went into the current sublayer");
    let n = run(&mut s, "select.all", json!({}))["count"].as_u64().unwrap();
    assert_eq!(n, 3);
    let sel = s.doc().unwrap().selection.objects.clone();
    assert!(sel.contains(&a) && sel.contains(&g) && sel.contains(&c) && !sel.contains(&sub), "{sel:?}");
    // The Selection tool's click takes the object in the sublayer.
    let h = vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, craft_geom::Point::new(10.0, 10.0), Default::default()).unwrap();
    assert_eq!(h.top_object(None), a);
    // Deleting it works (layers were skipped by Clear before).
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "edit.clear", json!({}));
    assert!(s.doc().unwrap().doc.node(a).is_none());
}

/// #1002: with no layer shown and unlocked, new art is refused (the document unchanged) rather
/// than put on a hidden or locked layer; another layer that takes art still gets it.
#[test]
fn new_art_is_refused_when_no_layer_is_shown_and_unlocked() {
    for prop in ["visible", "locked"] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let copied = rect(&mut s, 0.0);
        run(&mut s, "select.set", json!({"ids": [copied.0]}));
        run(&mut s, "edit.copy", json!({}));
        run(&mut s, "select.none", json!({}));
        run(&mut s, "layer.setProps", json!({"ids": [layer.0], prop: prop == "locked"}));
        let before = s.doc().unwrap().doc.clone();
        for (cmd, p) in [
            ("shape.ellipse", json!({"x": 10, "y": 10, "width": 20, "height": 20})),
            ("shape.polarGrid", json!({"x": 10, "y": 10, "width": 20, "height": 20})),
            ("text.create", json!({"x": 10, "y": 40, "text": "A"})),
            ("edit.paste", json!({})),
        ] {
            let e = s.execute(cmd, &p).unwrap_err();
            assert_eq!(e.to_string(), "the target layer is locked or hidden", "{prop} {cmd}");
        }
        assert_eq!(s.doc().unwrap().doc.layers, before.layers, "{prop}: nothing was added");
        let other = id(&run(&mut s, "layer.new", json!({})));
        run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
        let n = rect(&mut s, 50.0);
        assert_eq!(parent(&s, n), Some(other), "{prop}");
    }
}

/// Send to Current Layer fails with the error that new art gets (#1002) when the current layer is
/// hidden or locked, or is inside a hidden or locked layer: the objects stay where they were and stay
/// selected, and no undo step is recorded. Once the layer is shown and unlocked again, the command
/// moves them.
#[test]
fn send_to_current_layer_refuses_a_hidden_or_locked_current_layer() {
    for prop in ["visible", "locked"] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let a = rect(&mut s, 0.0);
        let other = id(&run(&mut s, "layer.new", json!({})));
        let sub = id(&run(&mut s, "layer.newSublayer", json!({})));
        assert_eq!(parent(&s, sub), Some(other), "the sublayer is in the new layer");
        run(&mut s, "layer.setProps", json!({"ids": [other.0], prop: prop == "locked"}));
        run(&mut s, "select.set", json!({"ids": [a.0]}));
        for current in [other, sub] {
            // A click on the layer's row makes that layer current and keeps the selection.
            run(&mut s, "layer.setCurrent", json!({"id": current.0}));
            let (before, undo) = (s.doc().unwrap().doc.clone(), undos(&s));
            let e = s.execute("object.arrange.sendToCurrentLayer", &json!({})).unwrap_err();
            assert_eq!(e.to_string(), "the target layer is locked or hidden", "{prop} {current:?}");
            assert_eq!(s.doc().unwrap().doc.layers, before.layers, "{prop} {current:?}: nothing moved");
            assert_eq!(parent(&s, a), Some(layer), "{prop} {current:?}");
            assert_eq!(undos(&s), undo, "{prop} {current:?}: no undo step");
            assert_eq!(s.doc().unwrap().selection.objects, vec![a], "{prop} {current:?}");
        }
        run(&mut s, "layer.setProps", json!({"ids": [other.0], prop: prop != "locked"}));
        run(&mut s, "object.arrange.sendToCurrentLayer", json!({}));
        assert_eq!(parent(&s, a), Some(sub), "{prop}");
    }
}

#[test]
fn clicking_rows_at_any_depth_highlights_them_and_sets_the_current_layer() {
    let mut s = session();
    let (layer, sub, a, g, b, c) = tree(&mut s);
    let before = undos(&s);
    for (row, current) in [(layer, layer), (sub, sub), (g, sub), (b, sub), (a, sub), (c, layer)] {
        let r = run(&mut s, "layer.setCurrent", json!({"id": row.0}));
        assert_eq!(NodeId(r["layer"].as_u64().unwrap()), current);
        let st = s.doc().unwrap();
        assert_eq!((st.highlighted_rows(), st.current_layer()), (vec![row], Some(current)));
    }
    assert_eq!(undos(&s), before, "clicking rows is not an undo step");
    // New art goes into the current sublayer.
    run(&mut s, "layer.setCurrent", json!({"id": a.0}));
    let n = rect(&mut s, 50.0);
    assert_eq!(parent(&s, n), Some(sub));
    assert!(s.execute("layer.setCurrent", &json!({"id": 9999})).is_err());
    // `keepRows` makes the layer current and leaves the highlighted rows.
    run(&mut s, "layer.setCurrent", json!({"id": b.0}));
    run(&mut s, "layer.setCurrent", json!({"id": c.0, "keepRows": true}));
    let st = s.doc().unwrap();
    assert_eq!((st.highlighted_rows(), st.current_layer()), (vec![b], Some(layer)));
    assert!(s.execute("layer.setCurrent", &json!({"id": a.0, "keepRows": 1})).is_err());
    assert_eq!(s.doc().unwrap().current_layer(), Some(layer), "a bad keepRows changes nothing");
    // Shift/Ctrl: several rows.
    run(&mut s, "layer.highlight", json!({"ids": [a.0, g.0], "mode": "set"}));
    run(&mut s, "layer.highlight", json!({"ids": [c.0], "mode": "add"}));
    run(&mut s, "layer.highlight", json!({"ids": [a.0], "mode": "toggle"}));
    let st = s.doc().unwrap();
    assert_eq!((st.highlighted_rows(), st.current_layer()), (vec![g, c], Some(layer)));
    assert!(s.execute("layer.highlight", &json!({"ids": [a.0], "mode": "nope"})).is_err());
    assert_eq!(document_rows(&s), vec![g.0, c.0], "document.inspect lists the rows");
}

/// Run `layer.highlight` with `ids` and `mode` → (the rows it returned, the current layer), after
/// checking that the call counted one revision and left the rows it returned highlighted.
fn highlight_rows(s: &mut Session, ids: &[NodeId], mode: &str) -> (Vec<NodeId>, Option<NodeId>) {
    let revision = s.doc().unwrap().revision;
    let r = run(s, "layer.highlight", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "mode": mode}));
    let st = s.doc().unwrap();
    assert_eq!(st.revision, revision + 1, "{mode} {ids:?}");
    let rows: Vec<NodeId> = r["rows"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    assert_eq!(rows, st.layer_rows, "{mode} {ids:?}");
    (rows, st.active_layer)
}

/// `layer.highlight` keeps the rows in highlight order: `set` and `add` take a repeated id once,
/// `toggle` takes an id listed twice off and on again (or on and off, and its layer becomes the
/// current one), unknown ids and ids after the first 100,000 are dropped, rows highlighted twice
/// stay as they are on `add`, and `toggle` takes every copy off.
#[test]
fn highlighting_rows_keeps_their_order_with_repeated_unknown_and_excess_ids() {
    let mut s = session();
    let (layer, sub, a, g, b, c) = tree(&mut s);
    let unknown = NodeId(9999);
    assert_eq!(highlight_rows(&mut s, &[a, g, a, unknown, c], "set"), (vec![a, g, c], Some(layer)));
    assert_eq!(highlight_rows(&mut s, &[g, b, a, b], "add"), (vec![a, g, c, b], Some(sub)));
    assert_eq!(highlight_rows(&mut s, &[c, c], "toggle"), (vec![a, g, b, c], Some(layer)));
    // `sub` goes on and off again; it was the last row added, so its layer is the current one.
    assert_eq!(highlight_rows(&mut s, &[sub, sub], "toggle"), (vec![a, g, b, c], Some(sub)));
    assert_eq!(highlight_rows(&mut s, &[a, unknown], "toggle"), (vec![g, b, c], Some(layer)));
    assert_eq!(highlight_rows(&mut s, &[], "add"), (vec![g, b, c], Some(layer)));
    assert_eq!(highlight_rows(&mut s, &[], "toggle"), (vec![g, b, c], Some(layer)));
    s.doc_mut().unwrap().active_layer = Some(sub);
    assert_eq!(highlight_rows(&mut s, &[], "set"), (vec![], Some(sub)), "no rows: the current layer stays");
    let mut excess = vec![unknown; 100_000];
    excess.push(a);
    assert_eq!(highlight_rows(&mut s, &excess, "set"), (vec![], Some(sub)), "only the first 100,000 ids count");
    s.doc_mut().unwrap().layer_rows = vec![a, a, g];
    assert_eq!(highlight_rows(&mut s, &[a, c], "add"), (vec![a, a, g, c], Some(layer)));
    assert_eq!(highlight_rows(&mut s, &[a], "toggle"), (vec![g, c], Some(layer)));
    // The same with more than 8 ids.
    s.doc_mut().unwrap().layer_rows = vec![a, a, g];
    assert_eq!(highlight_rows(&mut s, &[a, c, c, c, c, c, c, c, c], "add"), (vec![a, a, g, c], Some(layer)));
    s.doc_mut().unwrap().layer_rows = vec![a, a, g];
    assert_eq!(highlight_rows(&mut s, &[a, b, b, b, b, b, b, b, b], "toggle"), (vec![g], Some(sub)), "`b` goes on and off 4 times");
    assert_eq!(highlight_rows(&mut s, &[c, g, sub, g, sub, a, unknown, a, c, layer], "toggle"), (vec![g, layer], Some(layer)));
    let revision = s.doc().unwrap().revision;
    assert!(s.execute("layer.highlight", &json!({"ids": [b.0], "mode": "nope"})).is_err());
    let st = s.doc().unwrap();
    assert_eq!((st.revision, st.layer_rows.clone()), (revision, vec![g, layer]), "a bad mode changes nothing");
}

fn document_rows(s: &Session) -> Vec<u64> {
    crate::inspect::document(s)["layerRows"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect()
}

#[test]
fn selecting_art_makes_its_layer_current() {
    let mut s = session();
    let (layer, sub, a, _, _, c) = tree(&mut s);
    run(&mut s, "select.set", json!({"ids": [c.0]}));
    assert_eq!(s.doc().unwrap().current_layer(), Some(layer));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    assert_eq!(s.doc().unwrap().current_layer(), Some(sub));
    let n = rect(&mut s, 200.0);
    assert_eq!(parent(&s, n), Some(sub));
    // A locked sublayer takes no new art: it goes to the top layer.
    run(&mut s, "select.none", json!({}));
    run(&mut s, "layer.setProps", json!({"id": sub.0, "locked": true}));
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    let n = rect(&mut s, 200.0);
    assert_eq!(parent(&s, n), Some(layer));
}

#[test]
fn the_selection_column_selects_a_rows_art_and_shift_adds_or_removes_it() {
    let mut s = session();
    let (layer, sub, a, g, _, c) = tree(&mut s);
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    let sel = |s: &Session| s.doc().unwrap().selection.objects.clone();
    run(&mut s, "layer.selectAll", json!({"id": layer.0}));
    assert_eq!(sel(&s), vec![c, a, g], "the layer's art, its sublayer's too");
    run(&mut s, "layer.selectAll", json!({"id": sub.0}));
    assert_eq!(sel(&s), vec![a, g]);
    run(&mut s, "layer.selectAll", json!({"id": c.0, "add": true}));
    assert_eq!(sel(&s), vec![a, g, c]);
    run(&mut s, "layer.selectAll", json!({"id": sub.0, "add": true}));
    assert_eq!(sel(&s), vec![c], "all selected already: removed");
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![sub], "the highlighted row stays");
    // Locked rows select nothing.
    run(&mut s, "layer.setProps", json!({"id": sub.0, "locked": true}));
    run(&mut s, "layer.selectAll", json!({"id": a.0}));
    assert!(sel(&s).is_empty());
    // Targeting a layer selects its sublayers' art too.
    run(&mut s, "layer.setProps", json!({"id": sub.0, "locked": false}));
    assert_eq!(ids_sel(&run(&mut s, "layer.target", json!({"id": layer.0}))), vec![c, a, g]);
}

/// The selection as a sorted list.
fn sorted_sel(s: &Session) -> Vec<NodeId> {
    let mut ids = s.doc().unwrap().selection.objects.clone();
    ids.sort();
    ids
}

/// The art the selection squares of `rows` select, each clicked alone, put together and sorted.
/// Leaves nothing selected.
fn each_rows_art(s: &mut Session, rows: &[NodeId]) -> Vec<NodeId> {
    run(s, "select.none", json!({}));
    let mut art = vec![];
    for row in rows {
        art.extend(ids_sel(&run(s, "layer.selectAll", json!({"id": row.0}))));
    }
    art.sort();
    art.dedup();
    run(s, "select.none", json!({}));
    art
}

/// `layer.selectAll` with `range` (a Shift-click from the last selection square clicked) selects
/// the art of every row in the range, across the sublayer and the group, as each row's square
/// selects it; hidden and locked rows are left out, and `add` adds to the selection. The
/// highlighted rows stay, and no undo step is recorded.
#[test]
fn the_selection_column_selects_the_art_of_a_range_of_rows() {
    let mut s = session();
    let (layer, sub, a, g, b, c) = tree(&mut s);
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    let undo = undos(&s);
    // The rows top down: the layer, the sublayer, the group, its rectangle, then a and c.
    let range = [g, b, a, c];
    let want = each_rows_art(&mut s, &range);
    let reply = run(&mut s, "layer.selectAll", json!({"range": range.map(|r| r.0)}));
    assert_eq!(sorted_sel(&s), want, "the group, its member's row, the sublayer's rectangle and the top layer's rectangle");
    assert!(want.contains(&a) && want.contains(&c), "{want:?}");
    assert_eq!(ids_sel(&reply).len(), s.doc().unwrap().selection.objects.len());
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![sub], "the highlighted row stays");
    assert_eq!(undos(&s), undo, "a selection change is not an undo step");
    // A range given bottom up selects the same art.
    run(&mut s, "layer.selectAll", json!({"range": [c.0, a.0, b.0, g.0]}));
    assert_eq!(sorted_sel(&s), want);
    // `add` keeps what was selected.
    run(&mut s, "select.set", json!({"ids": [c.0]}));
    run(&mut s, "layer.selectAll", json!({"range": [a.0], "add": true}));
    let got = sorted_sel(&s);
    assert!(got.len() == 2 && got.contains(&a) && got.contains(&c), "{got:?}");
    // A range holding a layer row takes that layer's art, its sublayer's too.
    run(&mut s, "layer.selectAll", json!({"range": [layer.0, sub.0]}));
    assert_eq!(sorted_sel(&s), each_rows_art(&mut s, &[layer]));
    // Locked and hidden rows are left out.
    run(&mut s, "layer.setProps", json!({"ids": [a.0], "locked": true}));
    run(&mut s, "layer.setProps", json!({"ids": [c.0], "visible": false}));
    run(&mut s, "layer.selectAll", json!({"range": range.map(|r| r.0)}));
    let got = sorted_sel(&s);
    assert!(!got.is_empty() && !got.contains(&a) && !got.contains(&c), "{got:?}");
    // A range of only hidden and locked rows changes nothing and says why.
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    assert!(s.execute("layer.selectAll", &json!({"range": [a.0, c.0]})).is_err());
    assert_eq!(sorted_sel(&s), vec![g]);
}

/// `layer.selectHighlighted` selects the art of the highlighted rows, as their selection squares
/// do, leaving out hidden and locked rows; `add` adds it. The highlighted rows stay, no undo step is
/// recorded, and with no row highlighted it is an error.
#[test]
fn select_highlighted_selects_the_art_of_the_highlighted_rows() {
    let mut s = session();
    let (_, _, a, g, _, c) = tree(&mut s);
    let want = each_rows_art(&mut s, &[g, c]);
    run(&mut s, "layer.highlight", json!({"ids": [g.0, c.0], "mode": "set"}));
    let rows = s.doc().unwrap().highlighted_rows();
    let undo = undos(&s);
    run(&mut s, "layer.selectHighlighted", json!({}));
    assert_eq!(sorted_sel(&s), want);
    assert_eq!(s.doc().unwrap().highlighted_rows(), rows, "the highlighted rows stay");
    assert_eq!(undos(&s), undo, "a selection change is not an undo step");
    // `add` keeps what was selected.
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    // Selecting art in another layer let go of the highlighted rows.
    run(&mut s, "layer.highlight", json!({"ids": [g.0, c.0], "mode": "set"}));
    run(&mut s, "layer.selectHighlighted", json!({"add": true}));
    let mut with_a = want.clone();
    with_a.push(a);
    with_a.sort();
    assert_eq!(sorted_sel(&s), with_a);
    // A hidden row is left out.
    run(&mut s, "layer.setProps", json!({"ids": [c.0], "visible": false}));
    run(&mut s, "layer.highlight", json!({"ids": [g.0, c.0], "mode": "set"}));
    run(&mut s, "layer.selectHighlighted", json!({}));
    assert!(!sorted_sel(&s).contains(&c));
    // With no row highlighted, nothing changes.
    run(&mut s, "layer.highlight", json!({"ids": [], "mode": "set"}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    assert!(s.execute("layer.selectHighlighted", &json!({})).is_err());
    assert_eq!(sorted_sel(&s), vec![a]);
}

/// The rows of [`column_start`]: [`tree`]'s, plus a rectangle `o` on a second layer and an empty
/// third layer `e`.
#[derive(Clone, Copy)]
struct Column {
    layer: NodeId,
    sub: NodeId,
    a: NodeId,
    g: NodeId,
    b: NodeId,
    c: NodeId,
    o: NodeId,
    e: NodeId,
}

fn column_start() -> (Session, Column) {
    let mut s = session();
    let (layer, sub, a, g, b, c) = tree(&mut s);
    run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
    let other = id(&run(&mut s, "layer.new", json!({})));
    let o = rect(&mut s, 200.0);
    let e = id(&run(&mut s, "layer.new", json!({})));
    run(&mut s, "select.none", json!({}));
    let top: Vec<NodeId> = s.doc().unwrap().doc.layers.iter().map(|l| l.id).collect();
    assert!(top.contains(&other) && top.contains(&e) && parent(&s, o) == Some(other), "{top:?}");
    (s, Column { layer, sub, a, g, b, c, o, e })
}

type Prep = dyn Fn(&mut Session, Column);

/// A Shift-click in the selection column of `row` (whose art is `art`) after `prep` gives the
/// same selection, reply, current layer, highlighted rows and revision as removing or adding each
/// id of `art` one at a time. Returns the session the click ran in.
fn shift_column_matches_each_id(prep: &Prep, row: impl Fn(Column) -> NodeId, art: impl Fn(Column) -> Vec<NodeId>) -> (Session, Column) {
    let (mut new, t) = column_start();
    prep(&mut new, t);
    let row = row(t);
    let before = new.doc().unwrap().selection.clone();
    let reply = run(&mut new, "layer.selectAll", json!({"id": row.0, "add": true}));
    let (mut old, t) = column_start();
    prep(&mut old, t);
    let ids = art(t);
    let st = old.doc().unwrap();
    let all_selected = !ids.is_empty() && ids.iter().all(|i| st.selection.contains(*i));
    let rows = st.layer_rows.clone();
    old.select(|_, sel| {
        for i in &ids {
            if all_selected { sel.remove(*i) } else { sel.add(*i) }
        }
    })
    .unwrap();
    old.doc_mut().unwrap().layer_rows = rows;
    let (n, o) = (new.doc().unwrap(), old.doc().unwrap());
    assert_eq!(n.selection, o.selection, "row {row:?} from {before:?}");
    assert_eq!(ids_sel(&reply), o.selection.objects);
    assert_eq!(n.active_layer, o.active_layer);
    assert_eq!(n.highlighted_rows(), o.highlighted_rows());
    assert_eq!(n.revision, o.revision);
    assert_eq!(undos(&new), undos(&old));
    (new, t)
}

#[test]
fn a_shift_click_in_the_selection_column_matches_adding_or_removing_each_id() {
    // `o` outside the layer is selected first and is the key object and the target; `a` is
    // selected by one anchor, which is the key anchor.
    let partly: &Prep = &|s, t| {
        run(s, "layer.setCurrent", json!({"id": t.sub.0}));
        let sel = &mut s.doc_mut().unwrap().selection;
        sel.objects = vec![t.o, t.a];
        sel.anchors.insert(t.a, [(0, 1)].into());
        sel.key = Some(t.o);
        sel.key_anchor = Some((t.a, (0, 1)));
        sel.target = Some(t.o);
    };
    let layer_art = |t: Column| vec![t.c, t.a, t.g];
    // Some of the layer's art is selected: the rest is added after what was selected.
    let (s, t) = shift_column_matches_each_id(partly, |t| t.layer, layer_art);
    let sel = &s.doc().unwrap().selection;
    assert_eq!(sel.objects, vec![t.o, t.a, t.c, t.g]);
    assert_eq!(sel.anchors.len(), 1, "the picked anchor stays picked");
    assert!(sel.target.is_none());
    // All of it is selected, `a` as the key object: it is removed, with its anchors, key and key
    // anchor.
    let all: &Prep = &|s, t| {
        partly(s, t);
        let sel = &mut s.doc_mut().unwrap().selection;
        sel.objects.extend([t.c, t.g]);
        sel.key = Some(t.a);
    };
    let (s, t) = shift_column_matches_each_id(all, |t| t.layer, layer_art);
    let sel = &s.doc().unwrap().selection;
    assert_eq!(sel.objects, vec![t.o]);
    assert!(sel.anchors.is_empty() && sel.key.is_none() && sel.key_anchor.is_none());
    // An object row, a group row and an empty layer's row.
    shift_column_matches_each_id(all, |t| t.c, |t| vec![t.c]);
    shift_column_matches_each_id(partly, |t| t.g, |t| vec![t.g]);
    shift_column_matches_each_id(partly, |t| t.e, |_| vec![]);
    // A locked sublayer's row, and rows outside and inside the isolated group.
    let locked: &Prep = &|s, t| {
        partly(s, t);
        run(s, "layer.setProps", json!({"id": t.sub.0, "locked": true}));
    };
    shift_column_matches_each_id(locked, |t| t.sub, |_| vec![]);
    let isolated: &Prep = &|s, t| {
        partly(s, t);
        s.doc_mut().unwrap().isolation = Some(t.g);
    };
    shift_column_matches_each_id(isolated, |t| t.c, |_| vec![]);
    shift_column_matches_each_id(isolated, |t| t.b, |t| vec![t.b]);
}

fn ids_sel(v: &Value) -> Vec<NodeId> {
    v["selected"].as_array().unwrap().iter().map(|i| NodeId(i.as_u64().unwrap())).collect()
}

#[test]
fn visibility_and_lock_per_row_are_undoable() {
    let mut s = session();
    let (_, sub, a, g, b, _) = tree(&mut s);
    run(&mut s, "select.set", json!({"ids": [a.0, g.0]}));
    let before = undos(&s);
    run(&mut s, "layer.setProps", json!({"ids": [b.0, sub.0], "visible": false}));
    assert!(!node(&s, b).visible && !node(&s, sub).visible);
    assert!(s.doc().unwrap().selection.is_empty(), "hidden art is deselected");
    assert_eq!(undos(&s), before + 1, "one step for several rows");
    run(&mut s, "edit.undo", json!({}));
    assert!(node(&s, b).visible && node(&s, sub).visible);
    run(&mut s, "layer.setProps", json!({"id": a.0, "locked": true, "name": "Box"}));
    assert!(node(&s, a).locked);
    assert_eq!(node(&s, a).display_name(), "Box");
    run(&mut s, "layer.setProps", json!({"id": a.0, "name": ""}));
    assert_eq!(node(&s, a).display_name(), "<Rectangle>", "an empty name goes back to the generated one");
    run(&mut s, "layer.setProps", json!({"id": sub.0, "name": ""}));
    assert_eq!(node(&s, sub).display_name(), "Sub", "a layer keeps its name");
}

/// Preferences › Units › Identify Objects By › XML ID (#394): `layer.setProps` takes a valid XML
/// id and stores the object name; Object Name (the default) keeps free text. The Layers label is
/// the XML id when that preference is on.
#[test]
fn identify_objects_by_xml_id_names_layers() {
    let mut s = session();
    let a = rect(&mut s, 0.0);
    run(&mut s, "layer.setProps", json!({"id": a.0, "name": "My Rect #2"}));
    assert_eq!(node(&s, a).display_name(), "My Rect #2");
    assert_eq!(node(&s, a).identify_label(true), "My_Rect__x23_2");
    run(&mut s, "prefs.set", json!({"key": "identifyObjectsBy", "value": "xmlId"}));
    for name in ["My Rect", " My_Rect", "My_Rect ", "\tMy_Rect", "My_Rect\n", "\u{a0}My_Rect"] {
        assert!(s.execute("layer.setProps", &json!({"id": a.0, "name": name})).is_err(), "whitespace is refused: {name:?}");
        assert_eq!(node(&s, a).display_name(), "My Rect #2");
    }
    for name in ["", " \t"] {
        run(&mut s, "layer.setProps", json!({"id": a.0, "name": "_My_Rect_x20_"}));
        assert_eq!(node(&s, a).display_name(), " My Rect ", "escaped whitespace is still valid");
        run(&mut s, "layer.setProps", json!({"id": a.0, "name": name}));
        assert_eq!(node(&s, a).display_name(), "<Rectangle>", "blank input still resets the object name");
    }
    run(&mut s, "layer.setProps", json!({"id": a.0, "name": "My_Rect__x23_2"}));
    assert_eq!(node(&s, a).display_name(), "My Rect #2", "the XML id is stored as the object name");
    run(&mut s, "prefs.set", json!({"key": "identifyObjectsBy", "value": "objectName"}));
    run(&mut s, "layer.setProps", json!({"id": a.0, "name": "My Rect"}));
    assert_eq!(node(&s, a).display_name(), "My Rect");
}

#[test]
fn object_set_props_deselects_the_objects_it_hides_or_locks() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
    for (prop, value) in [("visible", false), ("locked", true)] {
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut s, "select.key", json!({"id": b.0}));
        let mut p = json!({"ids": [b.0]});
        p[prop] = json!(value);
        run(&mut s, "object.setProps", p);
        assert!(!s.doc().unwrap().doc.is_editable(b));
        let sel = s.doc().unwrap().selection.clone();
        assert_eq!((sel.objects, sel.key), (vec![a], None), "{prop}: {value} deselects the key object");
        run(&mut s, "edit.undo", json!({}));
        assert!(s.doc().unwrap().doc.is_editable(b));
        let sel = s.doc().unwrap().selection.clone();
        assert_eq!((sel.objects, sel.key), (vec![a, b], Some(b)), "undoing {prop}: {value} selects it again as the key");
    }
}

#[test]
fn object_set_props_deselects_the_objects_inside_a_group_or_layer_it_hides_or_locks() {
    let mut s = session();
    let (_, sub, a, g, b, c) = tree(&mut s);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0, c.0]}));
    run(&mut s, "object.setProps", json!({"ids": [g.0], "locked": true}));
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, c], "b is in the locked group");
    run(&mut s, "select.key", json!({"id": a.0}));
    assert_eq!(s.doc().unwrap().selection.key, Some(a));
    run(&mut s, "object.setProps", json!({"ids": [sub.0], "visible": false}));
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.key), (vec![c], None), "a, the key object, is in the hidden sublayer");
}

#[test]
fn object_set_props_that_hides_or_locks_nothing_keeps_the_selection() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let x = rect(&mut s, 0.0);
    run(&mut s, "select.set", json!({"ids": [x.0]}));
    run(&mut s, "object.lock", json!({}));
    run(&mut s, "layer.setProps", json!({"id": layer.0, "locked": true}));
    run(&mut s, "object.unlockAll", json!({}));
    let st = s.doc().unwrap();
    assert!(st.selection.objects == vec![x] && !st.doc.is_editable(x), "Unlock All selects x, and its layer still locks it");
    for p in [json!({"opacity": 50}), json!({"visible": true, "locked": false})] {
        run(&mut s, "object.setProps", p.clone());
        assert_eq!(s.doc().unwrap().selection.objects, vec![x], "{p} keeps x selected");
    }
    assert_eq!(node(&s, x).opacity, 0.5);
}

#[test]
fn object_set_props_that_hides_or_locks_deselects_objects_hidden_or_locked_before() {
    let mut s = session();
    let (x, y, z) = (rect(&mut s, 0.0), rect(&mut s, 100.0), rect(&mut s, 200.0));
    run(&mut s, "object.setProps", json!({"ids": [x.0], "visible": false}));
    run(&mut s, "select.set", json!({"ids": [x.0, y.0, z.0]}));
    assert_eq!(s.doc().unwrap().selection.objects, vec![x, y, z], "select.set selects the hidden x");
    run(&mut s, "object.setProps", json!({"ids": [y.0], "locked": true}));
    assert_eq!(s.doc().unwrap().selection.objects, vec![z], "locking y deselects x, hidden before the call, too");
}

#[test]
fn object_set_props_that_changes_nothing_deselects_what_it_leaves_hidden_or_locked() {
    let mut s = session();
    let (x, y) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
    for (prop, value) in [("visible", false), ("locked", true)] {
        let mut p = json!({"ids": [x.0]});
        p[prop] = json!(value);
        run(&mut s, "object.setProps", p.clone());
        run(&mut s, "select.set", json!({"ids": [x.0, y.0]}));
        run(&mut s, "select.key", json!({"id": x.0}));
        let before = undos(&s);
        run(&mut s, "object.setProps", p);
        assert_eq!(undos(&s), before, "{prop}: {value} again records no undo step");
        let sel = s.doc().unwrap().selection.clone();
        assert_eq!((sel.objects, sel.key), (vec![y], None), "{prop}: {value} again deselects x, the key object");
        run(&mut s, "edit.undo", json!({}));
        assert!(s.doc().unwrap().doc.is_editable(x));
    }
}

/// Layer Options that leave every row as it is change nothing and record no undo step; one that
/// changes a row records one.
#[test]
fn layer_options_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    let (layer, sub, a, ..) = tree(&mut s);
    run(&mut s, "layer.setProps", json!({"id": sub.0, "name": "Sub", "color": "red"}));
    let before = (s.doc().unwrap().doc.clone(), undos(&s));
    for p in [
        json!({}),
        json!({"id": layer.0, "visible": true, "locked": false, "template": false, "printable": true, "preview": true, "dimImages": false}),
        json!({"id": sub.0, "name": "Sub", "color": "red"}),
        json!({"id": sub.0, "name": " "}),
        json!({"ids": [a.0, sub.0], "visible": true}),
    ] {
        run(&mut s, "layer.setProps", p.clone());
        let after = (s.doc().unwrap().doc.clone(), undos(&s));
        assert!(after.0 == before.0 && after.1 == before.1, "{p} changes nothing");
    }
    run(&mut s, "layer.setProps", json!({"id": sub.0, "locked": true}));
    assert_eq!(undos(&s), before.1 + 1, "locking the sublayer is one undo step");
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    let undo = undos(&s);
    run(&mut s, "layer.setProps", json!({"id": sub.0, "locked": true}));
    assert_eq!(undos(&s), undo, "locking it again records no undo step");
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the art of the locked sublayer is deselected");
}

#[test]
fn layer_options_validate_and_template_locks_and_dims() {
    let mut s = session();
    let (layer, ..) = tree(&mut s);
    for bad in [json!({"color": 27}), json!({"color": "#zz"}), json!({"color": [1]}), json!({"locked": "yes"}), json!({"dimImages": "half"})] {
        let mut p = bad.clone();
        p["id"] = json!(layer.0);
        assert!(s.execute("layer.setProps", &p).is_err(), "{bad}");
    }
    // A 32-bit build read color 2^32 + 4 as preset 4.
    assert!(s.execute("layer.setProps", &json!({"id": layer.0, "color": (1u64 << 32) + 4})).is_err());
    let color = |s: &Session| match node(s, layer).kind {
        NodeKind::Layer { color, .. } => color,
        _ => panic!("not a layer"),
    };
    run(&mut s, "layer.setProps", json!({"id": layer.0, "color": "red"}));
    assert_eq!(color(&s), LayerColor::Preset(1));
    run(&mut s, "layer.setProps", json!({"id": layer.0, "color": "#123456"}));
    assert_eq!(color(&s), LayerColor::Custom([0x12, 0x34, 0x56]));
    run(&mut s, "layer.setProps", json!({"id": layer.0, "color": 4}));
    assert_eq!(color(&s), LayerColor::Preset(4));
    run(&mut s, "layer.template", json!({"ids": [layer.0]}));
    let n = node(&s, layer);
    assert!(n.is_template() && n.locked);
    assert!(matches!(n.kind, NodeKind::Layer { dim_images: Some(50), .. }));
    run(&mut s, "layer.template", json!({"ids": [layer.0]}));
    let n = node(&s, layer);
    assert!(!n.is_template() && !n.locked);
    assert!(matches!(n.kind, NodeKind::Layer { dim_images: None, .. }));
    run(&mut s, "layer.setProps", json!({"id": layer.0, "preview": false, "dimImages": 30, "printable": false}));
    assert!(matches!(node(&s, layer).kind, NodeKind::Layer { preview: false, dim_images: Some(30), dim_all_art: false, printable: false, .. }));
    let raw_off = serde_json::to_value(&node(&s, layer).kind).unwrap();
    assert!(raw_off.get("dim_all_art").is_none(), "dim_all_art omitted when false: {raw_off}");
    run(&mut s, "layer.setProps", json!({"id": layer.0, "dimAllArt": true}));
    assert!(matches!(node(&s, layer).kind, NodeKind::Layer { dim_all_art: true, .. }));
    let raw_on = serde_json::to_value(&node(&s, layer).kind).unwrap();
    assert_eq!(raw_on["dim_all_art"], json!(true));
    let summary = &crate::inspect::document(&s)["layers"][0];
    assert_eq!((summary["preview"].clone(), summary["dimImages"].clone()), (json!(false), json!(30)));
}

/// A layer color with an alpha part (`#rrggbbaa` or `#rgba`) is refused by Layer Options, New
/// Layer and New Sublayer and changes nothing; `#rrggbb` and a preset name still set it.
#[test]
fn a_layer_color_with_an_alpha_part_is_refused() {
    let mut s = session();
    let (layer, ..) = tree(&mut s);
    let color = |s: &Session| match node(s, layer).kind {
        NodeKind::Layer { color, .. } => color,
        _ => panic!("not a layer"),
    };
    let before = (color(&s), undos(&s));
    for bad in ["#ff000080", "ff000080", " #FF000080 ", "#f008"] {
        let err = s.execute("layer.setProps", &json!({"id": layer.0, "color": bad})).unwrap_err().to_string();
        assert!(err.contains(&format!("`{bad}` is not a colour (#rrggbb or a preset name)")), "{bad}: {err}");
        assert!(s.execute("layer.new", &json!({"color": bad})).is_err(), "{bad}");
        assert!(s.execute("layer.newSublayer", &json!({"parent": layer.0, "color": bad})).is_err(), "{bad}");
    }
    assert_eq!((color(&s), undos(&s)), before);
    run(&mut s, "layer.setProps", json!({"id": layer.0, "color": "#ff0000"}));
    assert_eq!(color(&s), LayerColor::Custom([0xff, 0, 0]));
    run(&mut s, "layer.setProps", json!({"id": layer.0, "color": "Green"}));
    assert_eq!(color(&s), LayerColor::Preset(2));
    let new = id(&run(&mut s, "layer.new", json!({"color": "#00ff00"})));
    assert!(matches!(node(&s, new).kind, NodeKind::Layer { color: LayerColor::Custom([0, 0xff, 0]), .. }));
}

#[test]
fn new_layers_go_above_the_current_one_at_its_level() {
    let mut s = session();
    let (layer, sub, _, g, ..) = tree(&mut s);
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    let n = id(&run(&mut s, "layer.new", json!({})));
    assert_eq!(parent(&s, n), Some(layer), "a sublayer beside the current sublayer");
    assert_eq!(children(&s, layer).iter().position(|c| *c == n), children(&s, layer).iter().position(|c| *c == sub).map(|i| i + 1));
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![n]);
    let top = id(&run(&mut s, "layer.new", json!({"top": true, "name": "Top", "color": "green", "locked": true})));
    let st = s.doc().unwrap();
    assert_eq!(st.doc.layers.last().unwrap().id, top);
    assert!(st.doc.layers.last().unwrap().locked);
    // Sublayers only go into layers.
    assert!(s.execute("layer.newSublayer", &json!({"parent": g.0})).is_err());
    let inner = id(&run(&mut s, "layer.newSublayer", json!({"parent": sub.0})));
    assert_eq!(parent(&s, inner), Some(sub));
    // Names count sublayers: no two layers share one.
    let mut names = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if n.is_layer() {
            names.push(n.display_name());
        }
    });
    let unique: std::collections::HashSet<&String> = names.iter().collect();
    assert_eq!(unique.len(), names.len(), "{names:?}");
}

/// `below` puts a new layer directly below the current layer, at its level, and `bottom` puts a
/// new sublayer under the parent's contents, each in one undo step.
#[test]
fn new_layers_go_below_the_current_one_and_sublayers_under_the_contents() {
    let mut s = session();
    let (layer, sub, a, g, _, c) = tree(&mut s);
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    let before = undos(&s);
    let n = id(&run(&mut s, "layer.new", json!({"below": true})));
    assert_eq!(children(&s, layer), vec![c, n, sub], "a sublayer directly below the current sublayer");
    assert_eq!(undos(&s), before + 1);
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![n]);
    assert_eq!(s.doc().unwrap().current_layer(), Some(n));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(children(&s, layer), vec![c, sub]);
    // At the top level: below the current layer, above the layers under it.
    let top = id(&run(&mut s, "layer.new", json!({"top": true, "name": "Top"})));
    let middle = id(&run(&mut s, "layer.new", json!({"below": true, "name": "Middle", "locked": true})));
    let order = s.doc().unwrap().doc.layers.iter().map(|l| l.id).collect::<Vec<_>>();
    assert_eq!(order, vec![layer, middle, top]);
    assert!(node(&s, middle).locked, "options as without `below`");
    run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
    let bottom = id(&run(&mut s, "layer.new", json!({"below": true})));
    assert_eq!(s.doc().unwrap().doc.layers[0].id, bottom, "below the bottom layer");
    // Sublayers: on top of the parent's contents, or under them with `bottom`.
    let before = undos(&s);
    let under = id(&run(&mut s, "layer.newSublayer", json!({"parent": sub.0, "bottom": true})));
    assert_eq!(children(&s, sub), vec![under, a, g]);
    assert_eq!(undos(&s), before + 1);
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![under]);
    let over = id(&run(&mut s, "layer.newSublayer", json!({"parent": sub.0, "bottom": false})));
    assert_eq!(children(&s, sub), vec![under, a, g, over]);
    // Bad values change nothing.
    let count = s.doc().unwrap().doc.node_count();
    for (cmd, p) in [
        ("layer.new", json!({"below": true, "top": true})),
        ("layer.new", json!({"below": "yes"})),
        ("layer.newSublayer", json!({"parent": sub.0, "bottom": 1})),
    ] {
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
    }
    assert_eq!(s.doc().unwrap().doc.node_count(), count);
    // In a clipping layer a sublayer goes under the clipping path too, which still clips.
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let (back, front) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
    run(&mut s, "layer.clippingMask.toggle", json!({"id": layer.0}));
    assert_eq!(children(&s, layer), vec![back, front], "the top object clips, on top");
    let under = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0, "bottom": true})));
    assert_eq!(children(&s, layer), vec![under, back, front]);
    assert_eq!(s.doc().unwrap().doc.node(layer).unwrap().clipping_path().map(|c| c.id), Some(front));
}

#[test]
fn clearing_a_layers_clipping_path_releases_its_mask_with_or_without_art_in_sublayers() {
    for with_art in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let mask = rect(&mut s, 0.0);
        run(&mut s, "layer.clippingMask.toggle", json!({"id": layer.0}));
        let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
        let nested = id(&run(&mut s, "layer.newSublayer", json!({"parent": sub.0})));
        run(&mut s, "layer.setCurrent", json!({"id": nested.0}));
        run(&mut s, "guide.add", json!({"vertical": true, "pos": 120}));
        if with_art {
            let art = rect(&mut s, 40.0);
            assert_eq!(parent(&s, art), Some(nested));
        }
        run(&mut s, "edit.clear", json!({"ids": [mask.0]}));
        assert_eq!(children(&s, layer), vec![sub]);
        assert_eq!(children(&s, sub), vec![nested]);
        assert!(children(&s, nested).iter().any(|&id| node(&s, id).is_ruler_guide()));
        assert!(!node(&s, layer).clips(), "with art {with_art}: the sublayer does not clip in its place");
    }
}

/// In Draw Behind a new layer goes directly below the current layer, at its level, in one undo
/// step; `top` and `below` keep their meaning, Draw Inside and Draw Normal keep it above, and new
/// sublayers are not affected.
#[test]
fn new_layers_go_below_the_current_one_in_draw_behind() {
    let mut s = session();
    let (layer, sub, a, g, _, c) = tree(&mut s);
    run(&mut s, "view.drawMode", json!({"mode": "behind"}));
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    let before = undos(&s);
    let n = id(&run(&mut s, "layer.new", json!({})));
    assert_eq!(children(&s, layer), vec![c, n, sub], "a sublayer directly below the current sublayer");
    assert_eq!(undos(&s), before + 1);
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![n]);
    assert_eq!(s.doc().unwrap().current_layer(), Some(n));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(children(&s, layer), vec![c, sub]);
    // The Create New Layer button sends `top: false` for a plain click: still below.
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    let n = id(&run(&mut s, "layer.new", json!({"top": false})));
    assert_eq!(children(&s, layer), vec![c, n, sub]);
    run(&mut s, "edit.undo", json!({}));
    // At the top level, and with options.
    run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
    let back = id(&run(&mut s, "layer.new", json!({"name": "Back", "locked": true})));
    let order = |s: &Session| s.doc().unwrap().doc.layers.iter().map(|l| l.id).collect::<Vec<_>>();
    assert_eq!(order(&s), vec![back, layer]);
    assert!(node(&s, back).locked);
    // `top` and `below` win over the drawing mode.
    let top = id(&run(&mut s, "layer.new", json!({"top": true})));
    assert_eq!(order(&s), vec![back, layer, top]);
    let below = id(&run(&mut s, "layer.new", json!({"below": true})));
    assert_eq!(order(&s), vec![back, layer, below, top]);
    assert!(s.execute("layer.new", &json!({"top": true, "below": true})).is_err());
    // New sublayers still go on top of the parent's contents.
    let inner = id(&run(&mut s, "layer.newSublayer", json!({"parent": sub.0})));
    assert_eq!(children(&s, sub), vec![a, g, inner]);
    // Draw Inside and Draw Normal put it above.
    run(&mut s, "select.set", json!({"ids": [c.0]}));
    for mode in ["inside", "normal"] {
        run(&mut s, "view.drawMode", json!({"mode": mode}));
        assert_eq!(s.draw_mode, if mode == "inside" { DrawMode::Inside } else { DrawMode::Normal });
        run(&mut s, "layer.setCurrent", json!({"id": back.0}));
        let n = id(&run(&mut s, "layer.new", json!({})));
        assert_eq!(s.doc().unwrap().doc.layers[1].id, n, "{mode}");
    }
}

#[test]
fn rows_move_above_below_and_into_layers_and_groups() {
    let mut s = session();
    let (layer, sub, a, g, b, c) = tree(&mut s);
    let before = undos(&s);
    // Into the group: on top of its contents.
    run(&mut s, "layer.move", json!({"ids": [a.0], "target": g.0, "place": "inside"}));
    assert_eq!(children(&s, g), vec![b, a]);
    // Below b, in the group.
    run(&mut s, "layer.move", json!({"ids": [a.0], "target": b.0, "place": "below"}));
    assert_eq!(children(&s, g), vec![a, b]);
    // Above the sublayer, out into Layer 1.
    run(&mut s, "layer.move", json!({"ids": [a.0], "target": sub.0, "place": "above"}));
    assert_eq!(parent(&s, a), Some(layer));
    assert_eq!(undos(&s), before + 3);
    // Out of the layer into a new top-level layer: an object beside a top-level layer goes in it.
    let l2 = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "layer.move", json!({"ids": [c.0], "target": l2.0, "place": "above"}));
    assert_eq!(parent(&s, c), Some(l2));
    // A sublayer becomes a top-level layer, and back.
    run(&mut s, "layer.move", json!({"ids": [sub.0], "target": l2.0, "place": "above"}));
    assert_eq!(parent(&s, sub), None);
    assert_eq!(s.doc().unwrap().doc.layers.last().unwrap().id, sub);
    run(&mut s, "layer.move", json!({"ids": [sub.0], "target": layer.0}));
    assert_eq!(parent(&s, sub), Some(layer));
    // Several rows keep their stacking order.
    run(&mut s, "layer.move", json!({"ids": [g.0, a.0], "target": l2.0}));
    assert_eq!(children(&s, l2), vec![c, a, g]);
    // Undo walks it back.
    for _ in 0..4 {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(parent(&s, sub), Some(layer));
}

/// A move that leaves every row where it is, also one that the layer's ruler guides push back, makes no undo step and
/// keeps Redo.
#[test]
fn rows_moved_to_their_own_place_make_no_undo_step() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let top_layer = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
    let (a, b, c) = (rect(&mut s, 0.0), rect(&mut s, 30.0), rect(&mut s, 60.0));
    run(&mut s, "guide.add", json!({"layer": layer.0, "vertical": true, "pos": 120}));
    let guide = *children(&s, layer).last().unwrap();
    rect(&mut s, 90.0);
    run(&mut s, "edit.undo", json!({}));
    let before = s.doc().unwrap().doc.clone();
    let steps = undos(&s);
    for p in [
        json!({"ids": [top_layer.0], "target": layer.0, "place": "above"}),
        json!({"ids": [c.0], "target": guide.0, "place": "above"}),
        json!({"ids": [c.0], "target": layer.0}),
        json!({"ids": [c.0, b.0], "target": guide.0, "place": "below"}),
        json!({"ids": [a.0], "target": b.0, "place": "below"}),
    ] {
        let moved = ids(&run(&mut s, "layer.move", p.clone()));
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before), "{p}");
        assert_eq!((undos(&s), &s.doc().unwrap().layer_rows), (steps, &moved), "{p}");
    }
    assert!(s.doc().unwrap().doc.layers.iter().map(|l| l.id).eq([layer, top_layer]));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(children(&s, layer).len(), 5, "Redo is kept");
    // Rows that lie apart come together, which is a move.
    run(&mut s, "layer.move", json!({"ids": [a.0, c.0], "target": b.0, "place": "above"}));
    assert_eq!(children(&s, layer)[..3], [b, a, c]);
    assert_eq!(undos(&s), steps + 2);
    // A copy on top of the layer is new art, also of the top object.
    let top = children(&s, layer)[3];
    let copy = ids(&run(&mut s, "layer.move", json!({"ids": [top.0], "target": layer.0, "copy": true})))[0];
    assert_eq!(children(&s, layer), [b, a, c, top, copy, guide]);
    assert_eq!(undos(&s), steps + 3);
    // The guide is on its layer already.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(run(&mut s, "guide.setLayer", json!({"index": 0, "layer": layer.0})), json!({"count": 1}));
    assert_eq!(undos(&s), steps + 2);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(children(&s, layer).len(), 6, "Redo is kept");
}

#[test]
fn moves_are_validated() {
    let mut s = session();
    let (layer, sub, a, g, b, _) = tree(&mut s);
    let doc_before = s.doc().unwrap().doc.clone();
    let bad = [
        json!({"ids": [sub.0], "target": g.0, "place": "inside"}),
        json!({"ids": [layer.0], "target": a.0, "place": "inside"}),
        json!({"ids": [layer.0], "target": sub.0, "place": "above"}),
        json!({"ids": [sub.0], "target": sub.0}),
        json!({"ids": [g.0], "target": b.0, "place": "inside"}),
        json!({"ids": [a.0], "target": b.0, "place": "inside"}),
        json!({"ids": [a.0], "target": 9999}),
        json!({"ids": [9999], "target": a.0}),
        json!({"ids": [a.0], "target": g.0, "place": "sideways"}),
        json!({"ids": [], "target": g.0}),
        json!({"target": g.0}),
    ];
    for p in bad {
        assert!(s.execute("layer.move", &p).is_err(), "{p}");
    }
    // A locked group takes nothing.
    run(&mut s, "layer.setProps", json!({"id": g.0, "locked": true}));
    assert!(s.execute("layer.move", &json!({"ids": [a.0], "target": g.0})).is_err());
    run(&mut s, "edit.undo", json!({}));
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &doc_before), "nothing changed");
    // node.move: layers only at the top level or in layers.
    assert!(s.execute("node.move", &json!({"id": sub.0, "parent": g.0, "index": 0})).is_err());
    assert!(s.execute("node.move", &json!({"id": a.0, "index": 0})).is_err());
    assert!(s.execute("node.move", &json!({"id": layer.0, "parent": sub.0, "index": 0})).is_err());
    run(&mut s, "node.move", json!({"id": sub.0, "index": 5}));
    assert_eq!(parent(&s, sub), None);
}

/// A move to the place the object has already, also by an index past the top, changes nothing and
/// leaves no undo step.
#[test]
fn a_move_to_the_place_it_has_is_no_undo_step() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 30.0));
    let layer = parent(&s, a).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    run(&mut s, "node.move", json!({"id": a.0, "parent": layer.0, "index": 0}));
    run(&mut s, "node.move", json!({"id": b.0, "parent": layer.0, "index": 99}));
    assert_eq!(children(&s, layer), [a, b]);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    run(&mut s, "node.move", json!({"id": b.0, "parent": layer.0, "index": 0}));
    assert_eq!(children(&s, layer), [b, a]);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
}

/// Moving ordinary art or the mask by index keeps the mask until it leaves the group.
#[test]
fn node_move_keeps_mask_identity_until_it_leaves_the_group() {
    let mut s = session();
    let (a, b, mask) = (rect(&mut s, 0.0), rect(&mut s, 30.0), rect(&mut s, 60.0));
    let layer = parent(&s, a).unwrap();
    run(&mut s, "select.set", json!({"ids": [a.0, b.0, mask.0]}));
    let group = id(&run(&mut s, "object.clippingMask.make", json!({})));
    assert_eq!(children(&s, group), [a, b, mask]);
    run(&mut s, "node.move", json!({"id": b.0, "parent": group.0, "index": 0}));
    run(&mut s, "node.move", json!({"id": mask.0, "parent": group.0, "index": 1}));
    assert_eq!(children(&s, group), [b, mask, a]);
    assert_eq!(s.doc().unwrap().doc.node(group).unwrap().clipping_path().map(|c| c.id), Some(mask));
    run(&mut s, "node.move", json!({"id": mask.0, "parent": layer.0, "index": 0}));
    assert_eq!(children(&s, group), [b, a]);
    assert!(!s.doc().unwrap().doc.node(group).unwrap().clips());
    assert_eq!(parent(&s, mask), Some(layer));
}

/// The Layers panel's commands refuse a switch given as text or as another value that is not true
/// or false, and leave the document, the selection, the highlighted rows and the undo history as
/// they were; so does a null. True and false still work.
#[test]
fn layer_commands_refuse_a_switch_given_as_text() {
    let fixture = || {
        let mut s = session();
        let (layer, sub, a, g, _, c) = tree(&mut s);
        run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
        (s, layer, sub, a, g, c)
    };
    let (_, layer, sub, a, g, _) = fixture();
    let mut unexpected = vec![];
    for (cmd, p, key) in [
        ("layer.new", json!({"top": "true"}), "top"),
        ("layer.new", json!({"top": 1, "name": "Top"}), "top"),
        ("layer.new", json!({"top": null}), "top"),
        ("layer.newSublayer", json!({"top": "false"}), "top"),
        ("layer.selectAll", json!({"id": layer.0, "add": "true"}), "add"),
        ("layer.target", json!({"id": layer.0, "add": 1}), "add"),
        ("layer.move", json!({"ids": [a.0], "target": layer.0, "copy": "true"}), "copy"),
        ("layer.move", json!({"ids": [a.0], "target": g.0, "copy": {}}), "copy"),
        ("layer.template", json!({"ids": [layer.0], "on": "false"}), "on"),
        ("layer.pasteRemembersLayers", json!({"on": "false"}), "on"),
        ("layer.pasteRemembersLayers", json!({"on": 0}), "on"),
        ("layer.releaseToLayers", json!({"id": sub.0, "build": [true]}), "build"),
    ] {
        // Each call on a fresh copy of the same tree, so one that goes through does not change the next.
        let (mut s, l, sl, o, gr, _) = fixture();
        assert_eq!((l, sl, o, gr), (layer, sub, a, g), "the same ids");
        let before = layer_target_snapshot(&s);
        let r = s.execute(cmd, &p);
        let want = format!("`{key}` must be true or false");
        if !matches!(&r, Err(EngineError::BadParams { cmd: got, msg }) if got == cmd && *msg == want) {
            unexpected.push(format!("{cmd} {p}: {r:?}"));
        } else if layer_target_snapshot(&s) != before {
            unexpected.push(format!("{cmd} {p}: refused, but the document, selection, rows or history changed"));
        }
    }
    assert!(unexpected.is_empty(), "not refused: {}", unexpected.join("; "));
    let (mut s, layer, sub, a, g, c) = fixture();
    // A key left out takes its default.
    let n = id(&run(&mut s, "layer.new", json!({})));
    assert_eq!(parent(&s, n), Some(layer), "beside the current sublayer");
    run(&mut s, "layer.selectAll", json!({"id": sub.0}));
    run(&mut s, "layer.selectAll", json!({"id": c.0, "add": true}));
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, g, c]);
    run(&mut s, "layer.move", json!({"ids": [a.0], "target": g.0, "copy": false}));
    assert_eq!(parent(&s, a), Some(g));
    assert_eq!(run(&mut s, "layer.template", json!({"ids": [layer.0]}))["on"], true);
    assert_eq!(run(&mut s, "layer.template", json!({"ids": [layer.0], "on": false}))["on"], false);
    assert_eq!(run(&mut s, "layer.pasteRemembersLayers", json!({}))["on"], true, "left out, it toggles");
    assert_eq!(ids(&run(&mut s, "layer.releaseToLayers", json!({"id": g.0}))).len(), 2);
}

/// `node.move` into a hidden or locked layer deselects the object it moves, here the key object.
/// Undo puts the object back and selects it again as the key object.
#[test]
fn node_move_into_a_hidden_or_locked_layer_deselects_the_object() {
    for prop in ["visible", "locked"] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
        let other = id(&run(&mut s, "layer.new", json!({})));
        run(&mut s, "layer.setProps", json!({"ids": [other.0], prop: prop == "locked"}));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut s, "select.key", json!({"id": b.0}));
        run(&mut s, "node.move", json!({"id": b.0, "parent": other.0, "index": 0}));
        assert_eq!(parent(&s, b), Some(other), "{prop}");
        let sel = s.doc().unwrap().selection.clone();
        assert_eq!((sel.objects, sel.key), (vec![a], None), "{prop}: b, the key object, is deselected");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(parent(&s, b), Some(layer), "{prop}");
        let sel = s.doc().unwrap().selection.clone();
        assert_eq!((sel.objects, sel.key), (vec![a, b], Some(b)), "{prop}: undo selects b again as the key object");
    }
}

#[test]
fn alt_drag_copies_rows_and_the_selected_art_moves_between_layers() {
    let mut s = session();
    let (layer, sub, a, g, _, c) = tree(&mut s);
    let count = s.doc().unwrap().doc.node_count();
    let copies = ids(&run(&mut s, "layer.move", json!({"ids": [sub.0], "target": layer.0, "place": "above", "copy": true})));
    assert_eq!(copies.len(), 1);
    assert_eq!(s.doc().unwrap().doc.node_count(), count + 4, "the sublayer and its art (a, the group, b), copied");
    assert_eq!(parent(&s, copies[0]), None, "a copy of the sublayer at the top level");
    // Dragging the selected-art square: the selection moves into another layer.
    run(&mut s, "select.set", json!({"ids": [a.0, g.0]}));
    run(&mut s, "layer.move", json!({"ids": [a.0, g.0], "target": layer.0}));
    assert_eq!(children(&s, layer), vec![c, sub, a, g]);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, g], "it stays selected");
}

/// Only the copy of a compound path's member takes the compound path's wrap.
#[test]
fn copying_mixed_rows_only_gives_the_compound_members_copy_its_wrap() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let member = rect(&mut s, 0.0);
    let other_member = rect(&mut s, 40.0);
    run(&mut s, "select.set", json!({"ids": [member.0, other_member.0]}));
    let compound = id(&run(&mut s, "object.compoundPath.make", json!({})));
    let plain = rect(&mut s, 80.0);
    run(&mut s, "object.textWrap.make", json!({"ids": [compound.0]}));
    let wrap = node(&s, compound).extras().wrap;
    assert!(wrap.is_some());
    let originals = [compound, member, other_member, plain].map(|id| (node(&s, id), parent(&s, id)));

    let copies = ids(&run(&mut s, "layer.move", json!({"ids": [member.0, plain.0], "target": layer.0, "place": "inside", "copy": true})));
    let [member_copy, plain_copy] = copies[..] else { panic!("expected two copies") };
    assert_eq!(node(&s, member_copy).extras().wrap, wrap);
    assert_eq!(node(&s, plain_copy).extras().wrap, None);
    assert_eq!([member_copy, plain_copy].map(|id| parent(&s, id)), [Some(layer); 2]);
    assert_eq!([compound, member, other_member, plain].map(|id| (node(&s, id), parent(&s, id))), originals);
}

/// #8237: a copy may go above or below a row it copies, so a lone layer, the top layer dragged up
/// and the bottom one dragged down can be copied. A move there, or a copy inside the row, is still
/// refused.
#[test]
fn a_copy_goes_above_or_below_a_row_it_copies() {
    let mut s = session();
    let layers = |s: &Session| s.doc().unwrap().doc.layers.iter().map(|l| l.id).collect::<Vec<_>>();
    let [only] = layers(&s)[..] else { panic!("one layer") };
    for place in ["above", "below", "inside"] {
        assert!(s.execute("layer.move", &json!({"ids": [only.0], "target": only.0, "place": place})).is_err(), "a move {place} itself");
    }
    assert!(s.execute("layer.move", &json!({"ids": [only.0], "target": only.0, "place": "inside", "copy": true})).is_err());
    assert_eq!(layers(&s), vec![only], "nothing changed");
    let above = ids(&run(&mut s, "layer.move", json!({"ids": [only.0], "target": only.0, "place": "above", "copy": true})));
    assert_eq!(layers(&s), vec![only, above[0]], "the copy above the original");
    let below = ids(&run(&mut s, "layer.move", json!({"ids": [only.0], "target": only.0, "place": "below", "copy": true})));
    assert_eq!(layers(&s), vec![below[0], only, above[0]], "and one below it");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(layers(&s), vec![only, above[0]], "each copy is one undo step");
}

/// #8237 review: rows that hold an object can't sit beside a top-level layer, so copied beside a
/// top-level layer among them they would go inside it: a copy of that layer inside itself. Refused,
/// and nothing changes.
#[test]
fn a_copy_with_objects_beside_a_copied_top_level_layer_is_refused() {
    let mut s = session();
    let bottom = s.doc().unwrap().doc.layers[0].id;
    let other = id(&run(&mut s, "layer.new", json!({})));
    let r = rect(&mut s, 0.0);
    assert_eq!(s.doc().unwrap().doc.parent_of(r), Some(other), "the rectangle is in the other layer");
    let count = s.doc().unwrap().doc.node_count();
    for place in ["above", "below"] {
        let p = json!({"ids": [bottom.0, r.0], "target": bottom.0, "place": place, "copy": true});
        assert!(s.execute("layer.move", &p).is_err(), "{place}: the layer's copy would go inside it");
    }
    assert_eq!(s.doc().unwrap().doc.node_count(), count, "nothing copied");
}

/// The selected art in rows dragged into a hidden layer or group is deselected, the key object
/// included. Undo puts the rows back and selects the art again.
#[test]
fn rows_dragged_into_a_hidden_layer_or_group_deselect_their_art() {
    let mut s = session();
    let (layer, sub, a, g, b, c) = tree(&mut s);
    let hidden = id(&run(&mut s, "layer.new", json!({"visible": false})));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0, c.0]}));
    run(&mut s, "select.key", json!({"id": a.0}));
    // The sublayer, holding a and the group of b, goes into the hidden layer.
    run(&mut s, "layer.move", json!({"ids": [sub.0], "target": hidden.0}));
    assert_eq!(parent(&s, sub), Some(hidden));
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.key), (vec![c], None), "a, the key object, and b are hidden");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(parent(&s, sub), Some(layer));
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.key), (vec![a, b, c], Some(a)), "undo selects them again");
    // c goes into the group once the group is hidden.
    run(&mut s, "object.setProps", json!({"ids": [g.0], "visible": false}));
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, c], "b is in the hidden group");
    run(&mut s, "layer.move", json!({"ids": [c.0], "target": g.0, "place": "inside"}));
    assert_eq!(parent(&s, c), Some(g));
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.key), (vec![a], None), "c is hidden, and a single selected object has no key object");
}

#[test]
fn delete_and_duplicate_rows() {
    let mut s = session();
    let (layer, sub, a, g, _, c) = tree(&mut s);
    run(&mut s, "layer.highlight", json!({"ids": [a.0, g.0]}));
    let copies = ids(&run(&mut s, "layer.duplicate", json!({})));
    assert_eq!(copies.len(), 2);
    assert_eq!(children(&s, sub).len(), 4);
    assert_eq!(s.doc().unwrap().highlighted_rows(), copies);
    run(&mut s, "layer.duplicate", json!({"id": sub.0}));
    assert!(children(&s, layer).iter().any(|l| node(&s, *l).display_name() == "Sub copy"));
    run(&mut s, "layer.highlight", json!({"ids": copies.iter().map(|c| c.0).collect::<Vec<_>>()}));
    assert_eq!(run(&mut s, "layer.delete", json!({}))["deleted"], 2);
    assert_eq!(children(&s, sub), vec![a, g]);
    run(&mut s, "layer.delete", json!({"ids": [c.0, a.0]}));
    assert!(s.doc().unwrap().doc.node(c).is_none() && s.doc().unwrap().doc.node(a).is_none());
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.node(c).is_some());
    assert!(s.execute("layer.delete", &json!({"ids": [layer.0]})).is_err(), "the last layer stays");
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    run(&mut s, "layer.delete", json!({}));
    assert!(s.doc().unwrap().doc.node(sub).is_none());
    assert_eq!(s.doc().unwrap().current_layer(), Some(layer), "the current layer moves on");
}

/// Deleting a layer, a sublayer, a group, a member of a group or an object, and flattening away a
/// hidden layer, is refused while the art is on a locked artboard, and nothing changes. A layer
/// with art on unlocked artboards only goes, and so does the refused one once the artboard is
/// unlocked.
#[test]
fn deleting_rows_keeps_the_art_on_a_locked_artboard() {
    let mut s = session();
    let (layer, sub, a, g, b, c) = tree(&mut s);
    run(&mut s, "artboard.new", json!({"x": 1000, "y": 0, "width": 200, "height": 200}));
    let hidden = id(&run(&mut s, "layer.new", json!({"top": true})));
    let kept = rect(&mut s, 150.0);
    let off = id(&run(&mut s, "layer.new", json!({"top": true})));
    rect(&mut s, 1050.0);
    let other = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "layer.setProps", json!({"ids": [hidden.0], "visible": false}));
    run(&mut s, "artboard.setProps", json!({"index": 0, "locked": true}));
    let (before, steps) = (format!("{:?}", s.doc().unwrap().doc.layers), undos(&s));
    for (command, params, held) in [
        ("layer.delete", json!({"ids": [layer.0]}), vec![c, a, g]),
        ("layer.delete", json!({"ids": [sub.0, off.0]}), vec![a, g]),
        ("layer.delete", json!({"ids": [g.0]}), vec![g]),
        ("layer.delete", json!({"ids": [b.0]}), vec![b]),
        ("layer.delete", json!({"ids": [hidden.0]}), vec![kept]),
        ("layer.flatten", json!({"id": other.0}), vec![kept]),
    ] {
        let e = s.execute(command, &params).unwrap_err().to_string();
        let list = held.iter().map(|i| i.0.to_string()).collect::<Vec<_>>().join(", ");
        assert!(e.ends_with(&format!("on a locked artboard: {list}")), "{command} {params}: {e}");
        assert_eq!((format!("{:?}", s.doc().unwrap().doc.layers), undos(&s)), (before.clone(), steps), "{command} {params}");
    }
    run(&mut s, "layer.delete", json!({"ids": [off.0]}));
    assert!(s.doc().unwrap().doc.node(off).is_none());
    run(&mut s, "artboard.setProps", json!({"index": 0, "locked": false}));
    run(&mut s, "layer.delete", json!({"ids": [layer.0, hidden.0]}));
    let left: Vec<NodeId> = s.doc().unwrap().doc.layers.iter().map(|l| l.id).collect();
    assert_eq!(left, [other]);
}

/// An object or group that is hidden itself, in a shown or a hidden layer, stays on a locked
/// artboard as shown art does. A hidden object on an unlocked artboard goes with its layer.
#[test]
fn deleting_rows_keeps_the_hidden_objects_on_a_locked_artboard() {
    let mut s = session();
    let (_, sub, a, g, b, _) = tree(&mut s);
    run(&mut s, "artboard.new", json!({"x": 1000, "y": 0, "width": 200, "height": 200}));
    let hidden = id(&run(&mut s, "layer.new", json!({"top": true})));
    let kept = rect(&mut s, 150.0);
    let off = id(&run(&mut s, "layer.new", json!({"top": true})));
    let far = rect(&mut s, 1050.0);
    let other = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "layer.setProps", json!({"ids": [a.0, g.0, kept.0, far.0, hidden.0], "visible": false}));
    run(&mut s, "artboard.setProps", json!({"index": 0, "locked": true}));
    let (before, steps) = (format!("{:?}", s.doc().unwrap().doc.layers), undos(&s));
    for (command, params, held) in [
        ("layer.delete", json!({"ids": [sub.0, off.0]}), vec![a, g]),
        ("layer.delete", json!({"ids": [a.0]}), vec![a]),
        ("layer.delete", json!({"ids": [b.0]}), vec![b]),
        ("layer.delete", json!({"ids": [hidden.0]}), vec![kept]),
        ("layer.flatten", json!({"id": other.0}), vec![kept]),
    ] {
        let e = s.execute(command, &params).unwrap_err().to_string();
        let list = held.iter().map(|i| i.0.to_string()).collect::<Vec<_>>().join(", ");
        assert!(e.ends_with(&format!("on a locked artboard: {list}")), "{command} {params}: {e}");
        assert_eq!((format!("{:?}", s.doc().unwrap().doc.layers), undos(&s)), (before.clone(), steps), "{command} {params}");
    }
    run(&mut s, "layer.delete", json!({"ids": [off.0]}));
    assert!(s.doc().unwrap().doc.node(far).is_none());
    run(&mut s, "artboard.setProps", json!({"index": 0, "locked": false}));
    run(&mut s, "layer.delete", json!({"ids": [sub.0, hidden.0]}));
    let left = [a, g, b, kept].map(|id| s.doc().unwrap().doc.node(id).is_some());
    assert_eq!(left, [false; 4]);
}

#[test]
fn collect_merge_flatten_and_reverse() {
    let mut s = session();
    let (layer, sub, a, g, _, c) = tree(&mut s);
    // Collect two rows of the sublayer in a new sublayer of it.
    run(&mut s, "layer.highlight", json!({"ids": [a.0, g.0]}));
    let col = id(&run(&mut s, "layer.collectInNew", json!({})));
    assert_eq!((parent(&s, col), children(&s, col)), (Some(sub), vec![a, g]));
    // Reverse their order.
    run(&mut s, "layer.reverse", json!({"ids": [a.0, g.0]}));
    assert_eq!(children(&s, col), vec![g, a]);
    assert!(s.execute("layer.reverse", &json!({"ids": [a.0]})).is_err());
    run(&mut s, "edit.undo", json!({}));
    // Merge the sublayer into Layer 1 (listed last).
    run(&mut s, "layer.merge", json!({"ids": [col.0, layer.0]}));
    assert!(s.doc().unwrap().doc.node(col).is_none());
    assert_eq!(children(&s, layer), vec![c, sub, a, g]);
    // A layer and its sublayer: the sublayer merges into its layer, never the other way round.
    run(&mut s, "layer.merge", json!({"ids": [layer.0, sub.0]}));
    assert!(s.doc().unwrap().doc.node(sub).is_none());
    assert_eq!(children(&s, layer), vec![c, a, g]);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.execute("layer.merge", &json!({"ids": [layer.0]})).is_err());
    // Flatten: other visible layers merge in, hidden ones go, templates stay.
    let l2 = id(&run(&mut s, "layer.new", json!({"top": true})));
    let d = rect(&mut s, 0.0);
    let l3 = id(&run(&mut s, "layer.new", json!({"top": true, "visible": false})));
    let l4 = id(&run(&mut s, "layer.new", json!({"top": true, "template": true})));
    let before = undos(&s);
    let r = run(&mut s, "layer.flatten", json!({"id": layer.0}));
    assert_eq!(r["discarded"], 1);
    let st = s.doc().unwrap();
    assert_eq!(st.doc.layers.iter().map(|l| l.id).collect::<Vec<_>>(), vec![layer, l4]);
    assert!(st.doc.node(l2).is_none() && st.doc.node(l3).is_none());
    assert_eq!(parent(&s, d), Some(layer));
    assert_eq!(undos(&s), before + 1);
}

/// Merge Selected with every row highlighted (a layer, its sublayer and another layer, in panel
/// order) merges the layers into the last top-level one instead of refusing a sublayer target (#2383).
#[test]
fn merge_selected_with_all_layer_rows_highlighted_merges_into_the_last_top_level_layer() {
    for reversed in [false, true] {
        let mut s = session();
        let (layer, sub, a, _, _, c) = tree(&mut s);
        let l2 = id(&run(&mut s, "layer.new", json!({"top": true})));
        let d = rect(&mut s, 500.0);
        // Panel order, top first: Layer 2, Layer 1, its sublayer.
        let mut rows = vec![l2.0, layer.0, sub.0];
        if reversed {
            rows.reverse();
        }
        run(&mut s, "layer.highlight", json!({"ids": rows}));
        let into = id(&run(&mut s, "layer.merge", json!({})));
        let st = s.doc().unwrap();
        assert_eq!(st.doc.layers.len(), 1, "reversed: {reversed}");
        assert_eq!(into, st.doc.layers[0].id);
        for n in [a, c, d] {
            assert!(st.doc.layer_of(n) == Some(into), "{n:?} reversed: {reversed}");
        }
        assert!(st.doc.node(sub).is_some() || st.doc.node(layer).is_some() || st.doc.node(l2).is_some());
    }
}

/// Collect in New Layer puts the new layer beside the topmost row when that row is directly in a
/// layer, and on top of the layer holding its group when it is in a group. When that row is in a
/// hidden or locked layer, the selected art it collects from another layer is deselected, the key
/// object included, and undo selects it again.
#[test]
fn collect_in_new_layer_inside_a_hidden_or_locked_layer_deselects_the_art_it_moves() {
    for prop in ["visible", "locked"] {
        let mut s = session();
        let (x, z) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
        let top = id(&run(&mut s, "layer.new", json!({})));
        let y = rect(&mut s, 200.0);
        run(&mut s, "layer.setProps", json!({"ids": [top.0], prop: prop == "locked"}));
        run(&mut s, "select.set", json!({"ids": [x.0, z.0]}));
        run(&mut s, "select.key", json!({"id": x.0}));
        let col = id(&run(&mut s, "layer.collectInNew", json!({"ids": [x.0, y.0]})));
        assert_eq!((parent(&s, col), children(&s, col)), (Some(top), vec![x, y]), "{prop}");
        let sel = s.doc().unwrap().selection.clone();
        assert_eq!((sel.objects, sel.key), (vec![z], None), "{prop}: x, the key object, is deselected");
        run(&mut s, "edit.undo", json!({}));
        let sel = s.doc().unwrap().selection.clone();
        assert_eq!((sel.objects, sel.key), (vec![x, z], Some(x)), "{prop}: undo selects x again as the key object");
    }
}

/// Collect in New Layer refuses the clipping path of a clipping layer or a clip group, alone or with
/// the art it clips, and an opacity mask's art while the mask is edited. The document and its history
/// stay as they are, and the Layers panel does not offer it. The clipped art is collected below the
/// clipping path.
#[test]
fn collect_in_new_layer_refuses_a_clipping_path_and_opacity_mask_art() {
    let refused = |s: &mut Session, rows: &[NodeId]| {
        let (before, steps) = (s.doc().unwrap().doc.clone(), undos(s));
        assert!(!crate::cmd::can_collect_in_new(s.doc().unwrap(), rows));
        let ids: Vec<u64> = rows.iter().map(|i| i.0).collect();
        assert!(s.execute("layer.collectInNew", &json!({"ids": ids})).is_err());
        assert_eq!((&s.doc().unwrap().doc, undos(s)), (&before, steps));
    };
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let (a, b, clip) = (rect(&mut s, 0.0), rect(&mut s, 100.0), rect(&mut s, 200.0));
    run(&mut s, "layer.clippingMask.toggle", json!({"id": layer.0}));
    assert_eq!(children(&s, layer), vec![a, b, clip]);
    refused(&mut s, &[clip]);
    refused(&mut s, &[clip, a, b]);
    for (picked, want) in [(vec![clip.0, a.0], false), (vec![a.0, b.0], true)] {
        run(&mut s, "select.set", json!({"ids": picked}));
        run(&mut s, "layer.highlight", json!({"ids": []}));
        assert_eq!(crate::cmd::can_collect_selection(s.doc().unwrap()), want, "every selected object counts");
    }
    assert!(crate::cmd::can_collect_in_new(s.doc().unwrap(), &[a, b]));
    let col = id(&run(&mut s, "layer.collectInNew", json!({"ids": [a.0, b.0]})));
    assert_eq!((children(&s, layer), children(&s, col)), (vec![col, clip], vec![a, b]));

    let mut s = session();
    let (a, clip) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "select.set", json!({"ids": [a.0, clip.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    refused(&mut s, &[clip]);

    let mut s = session();
    let (art, mask) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [art.0, mask.0]}));
    run(&mut s, "select.set", json!({"ids": [art.0]}));
    run(&mut s, "transparency.editOpacityMask", json!({}));
    let editing = s.doc().unwrap().doc.mask_edit.unwrap().layer;
    let row = children(&s, editing)[0];
    refused(&mut s, &[row]);
}

/// While an opacity mask is edited, no command puts a layer or the masked object into the mask, whose art is
/// a plain group. Release to Layers and Flatten Artwork are off, and a merge or a move that would do it is
/// refused. The document and its history stay as they are. Other art still goes into the mask.
#[test]
fn an_opacity_mask_being_edited_takes_no_layer_and_not_the_object_it_masks() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let (art, mask, free) = (rect(&mut s, 0.0), rect(&mut s, 10.0), rect(&mut s, 60.0));
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [art.0, mask.0]}));
    let other = id(&run(&mut s, "layer.new", json!({})));
    rect(&mut s, 100.0);
    run(&mut s, "layer.newSublayer", json!({"parent": other.0}));
    run(&mut s, "transparency.editOpacityMask", json!({"id": art.0}));
    let editing = s.doc().unwrap().doc.mask_edit.unwrap().layer;
    rect(&mut s, 20.0);
    assert_eq!(children(&s, editing).len(), 2);

    for (command, params) in [
        ("layer.releaseToLayers", json!({})),
        ("layer.releaseToLayers", json!({"id": other.0})),
        ("layer.releaseToLayersBuild", json!({"id": editing.0})),
        ("layer.flatten", json!({})),
        // A merge moves the sublayer of `other`, and the masked object in `layer`.
        ("layer.merge", json!({"ids": [other.0, editing.0]})),
        ("layer.merge", json!({"ids": [layer.0, editing.0]})),
        ("layer.move", json!({"ids": [other.0], "target": editing.0})),
        ("layer.move", json!({"ids": [other.0], "target": editing.0, "copy": true})),
        ("layer.move", json!({"ids": [art.0], "target": editing.0})),
        ("node.move", json!({"id": other.0, "parent": editing.0, "index": 0})),
        ("node.move", json!({"id": art.0, "parent": editing.0, "index": 0})),
    ] {
        let (before, steps) = (s.doc().unwrap().doc.clone(), undos(&s));
        let e = s.execute(command, &params).unwrap_err().to_string();
        assert!(e.contains(crate::cmd::STOP_EDITING_OPACITY_MASK), "{command} {params}: {e}");
        assert_eq!((&s.doc().unwrap().doc, undos(&s)), (&before, steps), "{command} {params}");
    }
    let offered = |s: &Session, row: NodeId| {
        let d = &s.doc().unwrap().doc;
        (crate::cmd::can_release_to_layers(d, row), crate::cmd::can_build_layers(d, row))
    };
    assert_eq!([offered(&s, editing), offered(&s, other)], [(false, false); 2]);
    run(&mut s, "layer.move", json!({"ids": [free.0], "target": editing.0}));
    assert_eq!(parent(&s, free), Some(editing));

    run(&mut s, "transparency.stopEditingOpacityMask", json!({}));
    assert_eq!(offered(&s, other), (true, true));
    assert_eq!(ids(&run(&mut s, "layer.releaseToLayers", json!({"id": other.0}))).len(), 1);
}

/// Removing a masked layer or path cannot leave new or changed art on the editing layer.
/// Deleting the masked row closes the editor and is undoable.
#[test]
fn an_edit_that_would_lose_art_from_the_opacity_mask_editor_is_refused() {
    for mask_on_layer in [true, false] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (masked, editing, command, params) = if mask_on_layer {
            rect(&mut s, 20.0);
            run(&mut s, "layer.new", json!({}));
            run(&mut s, "layer.target", json!({"id": layer.0}));
            assert_eq!(run(&mut s, "transparency.makeOpacityMask", json!({}))["id"], json!(layer.0));
            let editing = s.doc().unwrap().doc.mask_edit.unwrap().layer;
            rect(&mut s, 30.0);
            (layer, editing, "layer.merge", json!({"ids": [layer.0, editing.0]}))
        } else {
            let line = |s: &mut Session, x: f64| id(&run(s, "shape.line", json!({"x1": x, "y1": 10, "x2": x + 10.0, "y2": 20})));
            let art = line(&mut s, 0.0);
            let mask = line(&mut s, 20.0);
            run(&mut s, "transparency.makeOpacityMask", json!({"ids": [art.0, mask.0]}));
            run(&mut s, "transparency.editOpacityMask", json!({"id": art.0}));
            let editing = s.doc().unwrap().doc.mask_edit.unwrap().layer;
            let path = children(&s, editing)[0];
            (art, editing, "path.join", json!({"ids": [path.0, art.0]}))
        };
        let (before, steps) = (s.doc().unwrap().doc.clone(), undos(&s));
        let e = s.execute(command, &params).unwrap_err().to_string();
        assert!(e.contains(crate::cmd::STOP_EDITING_OPACITY_MASK), "{command}: {e}");
        assert_eq!((&s.doc().unwrap().doc, undos(&s)), (&before, steps), "{command}");

        run(&mut s, "layer.delete", json!({"id": masked.0}));
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.mask_edit, None, "{command}");
        assert!(d.node(editing).is_none() && d.node(masked).is_none(), "{command}");
        assert_eq!(undos(&s), steps + 1, "{command}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before, "{command}");
    }
}

/// Removing only the mask closes the editor unless the same edit adds or changes art there.
#[test]
fn removing_only_the_mask_refuses_changes_to_its_editing_layer() {
    let mut s = session();
    let (art, mask) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [art.0, mask.0]}));
    run(&mut s, "transparency.editOpacityMask", json!({"id": art.0}));
    let editing = s.doc().unwrap().doc.mask_edit.unwrap().layer;
    let path = children(&s, editing)[0];
    let redos = |s: &Session| s.doc().unwrap().history.redo.len();
    let (before, steps) = (s.doc().unwrap().doc.clone(), undos(&s));
    let redo_steps = redos(&s);

    for insert in [true, false] {
        let e = s
            .edit("Remove Mask and Edit Its Art", |d, _| {
                d.node_mut(art).unwrap().extras_mut().mask = None;
                let outline = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 40.0, 40.0));
                if insert {
                    let n = Node::path(d.alloc_id(), outline, vectorcraft_doc::Appearance::default_art());
                    d.insert(Some(editing), 0, n)?;
                } else {
                    *d.node_mut(path).unwrap().path_data_mut().unwrap() = outline;
                }
                Ok(())
            })
            .unwrap_err()
            .to_string();
        assert_eq!(e, crate::cmd::STOP_EDITING_OPACITY_MASK, "insert: {insert}");
        assert_eq!((&s.doc().unwrap().doc, undos(&s), redos(&s)), (&before, steps, redo_steps), "insert: {insert}");
    }

    s.edit("Remove Mask", |d, _| {
        d.node_mut(art).unwrap().extras_mut().mask = None;
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.mask_edit, None);
    assert!(d.node(editing).is_none() && d.node(art).unwrap().extras().mask.is_none());
    assert_eq!(undos(&s), steps + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc, before);
}

/// A mask stored with a layer in its art keeps that layer while the mask is edited. No other layer goes into it, and
/// it can be moved out of the mask.
#[test]
fn a_layer_stored_in_an_opacity_mask_takes_no_other_layer_and_can_be_moved_out() {
    let mut s = session();
    let (art, mask) = (rect(&mut s, 0.0), rect(&mut s, 10.0));
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [art.0, mask.0]}));
    let other = id(&run(&mut s, "layer.new", json!({})));
    s.edit("Store a Layer", |d, _| {
        let mut stored = Node::layer(d.alloc_id(), "Stored", LayerColor::Preset(0));
        let mut extras = d.node_mut(art).unwrap().extras_mut();
        let held = extras.mask.as_mut().unwrap();
        stored.children_mut().unwrap().push(held.art.clone());
        held.art = std::sync::Arc::new(stored);
        Ok(())
    })
    .unwrap();
    run(&mut s, "transparency.editOpacityMask", json!({"id": art.0}));
    let editing = s.doc().unwrap().doc.mask_edit.unwrap().layer;
    let stored = children(&s, editing)[0];
    assert!(node(&s, stored).is_layer(), "setup: the mask holds a layer");
    let before = s.doc().unwrap().doc.clone();
    for (command, params) in
        [("node.move", json!({"id": other.0, "parent": stored.0, "index": 0})), ("layer.move", json!({"ids": [other.0], "target": stored.0}))]
    {
        let e = s.execute(command, &params).unwrap_err().to_string();
        assert!(e.contains(crate::cmd::STOP_EDITING_OPACITY_MASK), "{command}: {e}");
        assert_eq!(s.doc().unwrap().doc, before, "{command}");
    }
    run(&mut s, "node.move", json!({"id": stored.0, "parent": null, "index": 0}));
    assert_eq!((parent(&s, stored), children(&s, editing)), (None, vec![]));
}

/// Merge Selected into a hidden or locked layer deselects the selected art it moves there, the key
/// object included, and undo selects it again.
#[test]
fn merge_selected_into_a_hidden_or_locked_layer_deselects_the_art_it_moves() {
    for prop in ["visible", "locked"] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (x, z) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
        let into = id(&run(&mut s, "layer.new", json!({})));
        run(&mut s, "layer.setProps", json!({"ids": [into.0], prop: prop == "locked"}));
        run(&mut s, "select.set", json!({"ids": [x.0, z.0]}));
        run(&mut s, "select.key", json!({"id": x.0}));
        run(&mut s, "layer.merge", json!({"ids": [x.0, into.0]}));
        assert_eq!((parent(&s, x), parent(&s, z)), (Some(into), Some(layer)), "{prop}");
        let sel = s.doc().unwrap().selection.clone();
        assert_eq!((sel.objects, sel.key), (vec![z], None), "{prop}: x, the key object, is deselected");
        run(&mut s, "edit.undo", json!({}));
        let sel = s.doc().unwrap().selection.clone();
        assert_eq!((sel.objects, sel.key), (vec![x, z], Some(x)), "{prop}: undo selects x again as the key object");
    }
}

/// Flatten Artwork into a locked layer deselects the selected art it moves there, the key object
/// included, and undo selects it again.
#[test]
fn flatten_artwork_into_a_locked_layer_deselects_the_art_it_moves() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let (x, z) = (rect(&mut s, 0.0), rect(&mut s, 100.0));
    let into = id(&run(&mut s, "layer.new", json!({"locked": true})));
    run(&mut s, "select.set", json!({"ids": [x.0, z.0]}));
    run(&mut s, "select.key", json!({"id": x.0}));
    run(&mut s, "layer.flatten", json!({"id": into.0}));
    assert_eq!((parent(&s, x), parent(&s, z)), (Some(into), Some(into)));
    assert!(s.doc().unwrap().doc.node(layer).is_none(), "Layer 1 was merged into the locked layer");
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.key), (vec![], None), "x and z are locked");
    run(&mut s, "edit.undo", json!({}));
    let sel = s.doc().unwrap().selection.clone();
    assert_eq!((sel.objects, sel.key), (vec![x, z], Some(x)), "undo selects them again with the key object");
}

#[test]
fn release_to_layers_sequence_and_build() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let (a, b, c) = (rect(&mut s, 0.0), rect(&mut s, 50.0), rect(&mut s, 100.0));
    let new = ids(&run(&mut s, "layer.releaseToLayers", json!({"id": layer.0})));
    assert_eq!(new.len(), 3);
    assert_eq!(children(&s, layer), new);
    assert_eq!(new.iter().map(|l| children(&s, *l)).collect::<Vec<_>>(), vec![vec![a], vec![b], vec![c]]);
    run(&mut s, "edit.undo", json!({}));
    let new = ids(&run(&mut s, "layer.releaseToLayers", json!({"id": layer.0, "build": true})));
    let counts: Vec<usize> = new.iter().map(|l| children(&s, *l).len()).collect();
    assert_eq!(counts, vec![1, 2, 3], "the layers add up");
    assert_eq!(children(&s, new[2]), vec![a, b, c], "the top one keeps the originals");
    run(&mut s, "edit.undo", json!({}));
    // A group's objects go into sublayers where the group was.
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = id(&run(&mut s, "object.group", json!({})));
    let new = ids(&run(&mut s, "layer.releaseToLayersBuild", json!({"id": g.0})));
    assert_eq!(new.len(), 2);
    assert!(s.doc().unwrap().doc.node(g).is_none());
    assert_eq!(children(&s, layer), vec![new[0], new[1], c]);
    assert!(s.execute("layer.releaseToLayers", &json!({"id": c.0})).is_err());
}

/// Put `ids` in a group, a clip group with `clip`, whose clipping path is then the first of `ids`.
fn grouped(s: &mut Session, ids: &[NodeId], clip: bool) -> NodeId {
    s.edit("t", |d, _| {
        let id = d.alloc_id();
        if clip {
            d.node_mut(ids[0]).unwrap().set_clipping_path(true);
        }
        Ok(d.wrap(ids, |children| Node::new(id, NodeKind::Group { children, clip }))?)
    })
    .unwrap()
}

/// Make layer `layer` clip by its object `mask`, wherever that lies.
fn clip_layer(s: &mut Session, layer: NodeId, mask: NodeId) {
    s.edit("t", |d, _| {
        d.node_mut(layer).unwrap().set_clips(true);
        d.node_mut(mask).unwrap().set_clipping_path(true);
        Ok(())
    })
    .unwrap();
}

/// Release to Layers refuses a group that is a clipping path, or is inside one, with no undo step:
/// without it, the next object up would clip. The other groups of a clipping layer are released.
#[test]
fn release_to_layers_refuses_a_group_in_a_clipping_path() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let (a, b, art) = (rect(&mut s, 0.0), rect(&mut s, 50.0), rect(&mut s, 100.0));
    let inner = grouped(&mut s, &[b], false);
    let mask = grouped(&mut s, &[a, inner], false);
    let above = grouped(&mut s, &[art], false);
    // The mask of a clip group.
    let clip = grouped(&mut s, &[mask, above], true);
    let steps = undos(&s);
    for id in [mask, inner] {
        for build in [false, true] {
            assert!(s.execute("layer.releaseToLayers", &json!({"id": id.0, "build": build})).is_err(), "{id:?} {build}");
        }
    }
    assert_eq!((children(&s, clip), children(&s, mask), undos(&s)), (vec![mask, above], vec![a, inner], steps));
    run(&mut s, "edit.undo", json!({}));
    // The mask of a clipping layer.
    s.edit("t", |d, _| {
        d.node_mut(layer).unwrap().set_clips(true);
        Ok(())
    })
    .unwrap();
    let steps = undos(&s);
    assert!(s.execute("layer.releaseToLayersBuild", &json!({"id": mask.0})).is_err());
    assert_eq!((children(&s, layer), undos(&s)), (vec![mask, above], steps));
    let new = ids(&run(&mut s, "layer.releaseToLayers", json!({"id": above.0})));
    assert_eq!((new.len(), undos(&s)), (1, steps + 1));
    assert_eq!((children(&s, layer), children(&s, new[0])), (vec![mask, new[0]], vec![art]));
}

/// A clip group released to layers, by Sequence or Build, leaves its clipping path an ordinary path in
/// each new layer, and undo makes it clip again.
#[test]
fn releasing_a_clip_group_to_layers_leaves_no_clipping_path() {
    for build in [false, true] {
        let mut s = session();
        let (mask, art) = (rect(&mut s, 0.0), rect(&mut s, 50.0));
        let clip = grouped(&mut s, &[mask, art], true);
        assert!(node(&s, mask).is_clipping_path());
        let new = ids(&run(&mut s, "layer.releaseToLayers", json!({"id": clip.0, "build": build})));
        assert_eq!(new.len(), 2);
        let marked: Vec<bool> = new.iter().flat_map(|l| node(&s, *l).children().unwrap().to_vec()).map(|c| c.is_clipping_path()).collect();
        assert_eq!(marked, vec![false; if build { 3 } else { 2 }]);
        run(&mut s, "edit.undo", json!({}));
        assert!(node(&s, mask).is_clipping_path());
    }
}

/// A clipping layer keeps a clipping path at its bottom when its other objects become sublayers.
#[test]
fn releasing_a_clipping_layer_keeps_its_clipping_mask() {
    for (build, sublayer) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let mask = if sublayer {
            let mask = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
            run(&mut s, "layer.setCurrent", json!({"id": mask.0}));
            rect(&mut s, 0.0);
            run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
            mask
        } else {
            rect(&mut s, 0.0)
        };
        let (a, b) = (rect(&mut s, 50.0), rect(&mut s, 100.0));
        s.edit("t", |d, _| {
            d.node_mut(layer).unwrap().set_clips(true);
            d.node_mut(mask).unwrap().set_clipping_path(true);
            Ok(())
        })
        .unwrap();

        let params = json!({"id": layer.0, "build": build});
        let new = ids(&run(&mut s, "layer.releaseToLayers", params.clone()));
        assert_eq!(new.len(), 2);
        assert_eq!(children(&s, layer), [mask, new[0], new[1]]);
        assert!(node(&s, layer).clips() && node(&s, mask).is_clipping_path());
        let (lower, upper) = (children(&s, new[0]), children(&s, new[1]));
        assert_eq!(lower.len(), 1);
        assert!(!lower.contains(&mask));
        if build {
            assert_eq!(upper, [a, b]);
            assert_ne!(lower[0], a);
            assert_eq!(node(&s, lower[0]).geometric_bounds(), node(&s, a).geometric_bounds());
        } else {
            assert_eq!(lower, [a]);
            assert_eq!(upper, [b]);
        }

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(children(&s, layer), [mask, a, b]);
        assert!(node(&s, layer).clips() && node(&s, mask).is_clipping_path());

        s.edit("t", |d, _| {
            d.remove_many(&[a, b])?;
            Ok(())
        })
        .unwrap();
        assert!(node(&s, layer).clips());
        let steps = undos(&s);
        let err = s.execute("layer.releaseToLayers", &params).unwrap_err();
        assert_eq!(err.to_string(), "there are no objects to release");
        assert_eq!(children(&s, layer), [mask]);
        assert_eq!(undos(&s), steps);
    }
}

/// Merge Selected refuses the clipping path of a clip group or of another layer, and any sublayer
/// that is a clipping path, with no undo step. The target layer's own clipping path can be included
/// if it is an object.
#[test]
fn merge_selected_refuses_the_clipping_path_of_another_container() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let (mask, art) = (rect(&mut s, 0.0), rect(&mut s, 50.0));
    let clip = grouped(&mut s, &[mask, art], true);
    let top = id(&run(&mut s, "layer.new", json!({})));
    let steps = undos(&s);
    let merged = |s: &mut Session, rows: [NodeId; 2]| s.execute("layer.merge", &json!({"ids": rows.map(|r| r.0)}));
    assert!(merged(&mut s, [mask, top]).is_err());
    assert_eq!((children(&s, clip), children(&s, top), undos(&s)), (vec![mask, art], vec![], steps));
    merged(&mut s, [art, top]).unwrap();
    assert_eq!((children(&s, clip), children(&s, top)), (vec![mask], vec![art]));
    // The clip group as the clipping path of its layer.
    s.edit("t", |d, _| {
        d.node_mut(layer).unwrap().set_clips(true);
        Ok(())
    })
    .unwrap();
    let steps = undos(&s);
    assert!(merged(&mut s, [clip, top]).is_err());
    assert_eq!(undos(&s), steps);
    merged(&mut s, [clip, layer]).unwrap();
    assert_eq!(children(&s, layer), [clip]);

    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 50.0));
    s.edit("t", |d, _| {
        d.node_mut(layer).unwrap().set_clips(true);
        d.node_mut(sub).unwrap().set_clipping_path(true);
        Ok(())
    })
    .unwrap();

    let steps = undos(&s);
    assert!(merged(&mut s, [sub, layer]).is_err());
    assert_eq!(children(&s, layer), [sub]);
    assert_eq!(children(&s, sub), [a, b]);
    assert_eq!(undos(&s), steps);
}

/// Merge Selected, Collect in New Layer and Release to Layers refuse `rows` and change nothing, and the
/// Layers panel does not offer them.
fn refused_rows(s: &mut Session, command: &str, rows: &[NodeId]) {
    let (before, steps) = (s.doc().unwrap().doc.clone(), undos(s));
    let offered = match command {
        "layer.merge" => crate::cmd::rows_taken(&before, rows).merge,
        "layer.collectInNew" => crate::cmd::can_collect_in_new(s.doc().unwrap(), rows),
        _ => crate::cmd::can_release_to_layers(&before, rows[0]),
    };
    assert!(!offered, "{command} {rows:?}");
    let ids: Vec<u64> = rows.iter().map(|r| r.0).collect();
    let params = if command == "layer.releaseToLayers" { json!({ "id": ids[0] }) } else { json!({ "ids": ids }) };
    assert!(s.execute(command, &params).is_err(), "{command} {rows:?}");
    assert_eq!((&s.doc().unwrap().doc, undos(s)), (&before, steps), "{command} {rows:?}");
}

/// A member of a group that is the clipping path of a clip group or a clipping layer stays in the group:
/// Collect in New Layer and Merge Selected refuse to take it out. The clipped art can go.
#[test]
fn merge_and_collect_keep_the_members_of_a_group_that_clips() {
    for in_layer in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (a, b, art) = (rect(&mut s, 0.0), rect(&mut s, 50.0), rect(&mut s, 10.0));
        let mask = grouped(&mut s, &[a, b], false);
        if in_layer {
            clip_layer(&mut s, layer, mask);
        } else {
            grouped(&mut s, &[mask, art], true);
        }
        let top = id(&run(&mut s, "layer.new", json!({"top": true})));
        let x = rect(&mut s, 200.0);
        let shape = node(&s, mask).clip_shapes(None);
        assert_eq!((node(&s, mask).is_clipping_path(), shape.len()), (true, 2));

        for rows in [&[b][..], &[a, b], &[b, art], &[b, x]] {
            refused_rows(&mut s, "layer.collectInNew", rows);
        }
        for rows in [[b, top], [b, layer]] {
            refused_rows(&mut s, "layer.merge", &rows);
        }

        let new = id(&run(&mut s, "layer.collectInNew", json!({"ids": [art.0]})));
        assert_eq!((parent(&s, new), children(&s, new)), (Some(layer), vec![art]));
        run(&mut s, "layer.merge", json!({"ids": [art.0, top.0]}));
        assert_eq!(children(&s, top), [art, x]);
        assert!(node(&s, mask).is_clipping_path());
        assert_eq!(node(&s, mask).clip_shapes(None), shape);
    }
}

/// The art in a sublayer that is a clipping path stays in it, and other art stays out of it. Its shown
/// layers can be merged and their rows collected in it, which leaves the shape it clips to as it was. A
/// clip group in it is not released to layers: the art it clips would add to that shape.
#[test]
fn merge_and_collect_keep_the_art_of_clipping_paths_in_them() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
    let (a, c, d) = (rect(&mut s, 0.0), rect(&mut s, 50.0), rect(&mut s, 60.0));
    let clip = grouped(&mut s, &[c, d], true);
    let inner = id(&run(&mut s, "layer.newSublayer", json!({"parent": sub.0})));
    let b = rect(&mut s, 100.0);
    run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
    let art = rect(&mut s, 10.0);
    let top = id(&run(&mut s, "layer.new", json!({"top": true})));
    let x = rect(&mut s, 200.0);
    clip_layer(&mut s, layer, sub);
    assert_eq!((children(&s, layer), children(&s, sub), children(&s, inner)), (vec![sub, art], vec![a, clip, inner], vec![b]));
    let shape = node(&s, sub).clip_shapes(None);
    assert_eq!((node(&s, sub).is_clipping_path(), shape.len()), (true, 3), "a, c and b");

    for rows in [&[a, art][..], &[a, x], &[inner, x], &[d], &[b, d]] {
        refused_rows(&mut s, "layer.collectInNew", rows);
    }
    for rows in [[x, sub], [top, sub], [top, inner], [art, sub], [a, layer], [inner, layer], [inner, top], [d, sub]] {
        refused_rows(&mut s, "layer.merge", &rows);
    }
    refused_rows(&mut s, "layer.releaseToLayers", &[clip]);

    for (command, rows) in [("layer.collectInNew", [a, clip]), ("layer.collectInNew", [clip, b]), ("layer.merge", [inner, sub])] {
        let steps = undos(&s);
        run(&mut s, command, json!({"ids": rows.map(|r| r.0)}));
        assert_eq!(undos(&s), steps + 1);
        assert_eq!(children(&s, layer), [sub, art]);
        assert_eq!(node(&s, sub).clip_shapes(None), shape, "{command} {rows:?}");
        run(&mut s, "edit.undo", json!({}));
    }

    s.edit("t", |doc, _| {
        doc.node_mut(inner).unwrap().set_clips(true);
        Ok(())
    })
    .unwrap();
    refused_rows(&mut s, "layer.merge", &[inner, sub]);
    run(&mut s, "edit.undo", json!({}));

    // An empty layer brings no art.
    let empty = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "layer.merge", json!({"ids": [empty.0, sub.0]}));
    assert!(s.doc().unwrap().doc.node(empty).is_none());
    assert_eq!(node(&s, sub).clip_shapes(None), shape);

    // A ruler guide can cross a clipping path boundary without changing its shape.
    run(&mut s, "guide.add", json!({"layer": top.0, "vertical": true, "pos": 120}));
    let guide = children(&s, top).into_iter().find(|&id| node(&s, id).is_ruler_guide()).unwrap();
    s.doc_mut().unwrap().layer_rows = vec![guide, sub];
    run(&mut s, "layer.merge", json!({}));
    assert_eq!(children(&s, sub).last(), Some(&guide));
    assert_eq!(node(&s, sub).clip_shapes(None), shape);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "layer.highlight", json!({"ids": []}));

    // Art in a hidden layer is not part of the shape. It can only stay in its layer.
    run(&mut s, "layer.setProps", json!({"ids": [inner.0], "visible": false}));
    refused_rows(&mut s, "layer.collectInNew", &[clip, b]);
    refused_rows(&mut s, "layer.merge", &[inner, sub]);
    let new = id(&run(&mut s, "layer.collectInNew", json!({"ids": [b.0]})));
    assert_eq!((children(&s, inner), children(&s, new)), (vec![new], vec![b]));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(node(&s, inner).visible);

    // An effect on a layer reshapes the art in it, so that art can only stay in its layer too.
    let add_effect = |s: &mut Session, id: NodeId, effect: &str, params: Value| {
        s.edit("t", |doc, _| {
            doc.node_mut(id).unwrap().appearance.effects.push(Effect { id: effect.into(), params, visible: true });
            Ok(())
        })
        .unwrap();
    };
    add_effect(&mut s, inner, "distort.transform", json!({"moveH": 30}));
    refused_rows(&mut s, "layer.collectInNew", &[clip, b]);
    refused_rows(&mut s, "layer.merge", &[inner, sub]);
    run(&mut s, "layer.collectInNew", json!({"ids": [b.0]}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));

    // Exclude takes each object of the clipping path as one operand.
    add_effect(&mut s, sub, "pathfinder.exclude", json!({}));
    refused_rows(&mut s, "layer.collectInNew", &[a, clip]);
    refused_rows(&mut s, "layer.collectInNew", &[b]);
    refused_rows(&mut s, "layer.merge", &[inner, sub]);

    run(&mut s, "guide.add", json!({"layer": sub.0, "vertical": true, "pos": 120}));
    let guide = children(&s, sub).into_iter().find(|&id| node(&s, id).is_ruler_guide()).unwrap();
    s.doc_mut().unwrap().layer_rows = vec![guide];
    let new = id(&run(&mut s, "layer.collectInNew", json!({})));
    assert_eq!(children(&s, new), [guide]);
    assert_eq!(s.doc().unwrap().doc.parent_of(new), Some(sub));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "layer.highlight", json!({"ids": []}));

    let empty = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "layer.merge", json!({"ids": [a.0, empty.0, sub.0]}));
    assert!(s.doc().unwrap().doc.node(empty).is_none());
    assert_eq!(children(&s, sub), [a, clip, inner]);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));

    add_effect(&mut s, sub, "pathfinder.trap", json!({}));
    let new = id(&run(&mut s, "layer.collectInNew", json!({"ids": [a.0, clip.0]})));
    assert_eq!(children(&s, new), [a, clip]);
    assert_eq!(s.doc().unwrap().doc.parent_of(new), Some(sub));
}

/// In a sublayer that is a clipping path, the objects of a plain group can be collected, merged into
/// another layer of it and released to layers, which leaves the shape as it was. A group that is
/// hidden, clips, has an effect or is a compound shape keeps its objects. An empty sublayer can go.
#[test]
fn plain_groups_in_a_clipping_sublayer_can_give_up_their_objects() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
    let c = rect(&mut s, 0.0);
    let inner = id(&run(&mut s, "layer.newSublayer", json!({"parent": sub.0})));
    let e = rect(&mut s, 50.0);
    run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
    let (a, b) = (rect(&mut s, 100.0), rect(&mut s, 150.0));
    let g = grouped(&mut s, &[a, b], false);
    run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
    let art = rect(&mut s, 10.0);
    let top = id(&run(&mut s, "layer.new", json!({"top": true})));
    clip_layer(&mut s, layer, sub);
    assert_eq!((children(&s, layer), children(&s, sub), children(&s, g)), (vec![sub, art], vec![c, inner, g], vec![a, b]));
    let shape = node(&s, sub).clip_shapes(None);
    assert_eq!((node(&s, sub).is_clipping_path(), shape.len()), (true, 4), "c, e, a and b");

    let new = id(&run(&mut s, "layer.collectInNew", json!({"ids": [b.0]})));
    assert_eq!((children(&s, new), parent(&s, new)), (vec![b], Some(sub)));
    assert_eq!(node(&s, sub).clip_shapes(None), shape);
    run(&mut s, "edit.undo", json!({}));

    run(&mut s, "layer.merge", json!({"ids": [a.0, b.0, inner.0]}));
    assert_eq!(children(&s, inner), [e, a, b]);
    assert_eq!(node(&s, sub).clip_shapes(None), shape);
    run(&mut s, "edit.undo", json!({}));

    assert!(crate::cmd::can_release_to_layers(&s.doc().unwrap().doc, g));
    let new = ids(&run(&mut s, "layer.releaseToLayers", json!({"id": g.0})));
    assert_eq!(children(&s, sub), [c, inner, new[0], new[1]]);
    assert_eq!(node(&s, sub).clip_shapes(None), shape);
    run(&mut s, "edit.undo", json!({}));

    let changes: [fn(&mut Node); 4] = [
        |n| n.visible = false,
        |n| n.set_clips(true),
        |n| n.extras_mut().compound_shape = true,
        |n| n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 30}), visible: true }),
    ];
    for change in changes {
        s.edit("t", |doc, _| {
            change(doc.node_mut(g).unwrap());
            Ok(())
        })
        .unwrap();
        refused_rows(&mut s, "layer.collectInNew", &[b]);
        refused_rows(&mut s, "layer.merge", &[b, inner]);
        refused_rows(&mut s, "layer.releaseToLayers", &[g]);
        run(&mut s, "edit.undo", json!({}));
    }

    let empty = id(&run(&mut s, "layer.newSublayer", json!({"parent": sub.0})));
    run(&mut s, "layer.merge", json!({"ids": [empty.0, top.0]}));
    assert!(s.doc().unwrap().doc.node(empty).is_none());
    assert!(node(&s, sub).is_clipping_path());
    assert_eq!(node(&s, sub).clip_shapes(None), shape);
}

/// Art merged or flattened into a clipping layer from a layer below it keeps its place in the stacking
/// order. The layer stops clipping, its clipping path is an ordinary object, and undo makes it clip again.
#[test]
fn merge_and_flatten_release_the_clipping_mask_of_the_layer_that_gets_art() {
    let mut s = session();
    let bottom = s.doc().unwrap().doc.layers[0].id;
    let bottom_art = rect(&mut s, 0.0);
    let into = id(&run(&mut s, "layer.new", json!({})));
    let (mask, art) = (rect(&mut s, 10.0), rect(&mut s, 20.0));
    clip_layer(&mut s, into, mask);

    let layers = |s: &Session| s.doc().unwrap().doc.layers.iter().map(|l| l.id).collect::<Vec<_>>();
    for (command, params) in [
        ("layer.merge", json!({"ids": [bottom.0, into.0]})),
        ("layer.merge", json!({"ids": [bottom.0, mask.0, into.0]})),
        ("layer.flatten", json!({"id": into.0})),
    ] {
        run(&mut s, command, params);
        assert_eq!(layers(&s), [into]);
        assert_eq!(children(&s, into), [bottom_art, mask, art]);
        assert!(!node(&s, into).clips());
        assert_eq!([bottom_art, mask, art].map(|id| node(&s, id).is_clipping_path()), [false; 3]);

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(layers(&s), [bottom, into]);
        assert_eq!(children(&s, bottom), [bottom_art]);
        assert_eq!(children(&s, into), [mask, art]);
        assert!(node(&s, into).clips() && node(&s, mask).is_clipping_path());
    }
}

/// A clipping layer keeps its mask when what merges into it was in it already, or when an empty layer
/// merges into it.
#[test]
fn merging_within_a_clipping_layer_keeps_its_clipping_mask() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let (mask, art) = (rect(&mut s, 0.0), rect(&mut s, 50.0));
    let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
    let inner = rect(&mut s, 100.0);
    clip_layer(&mut s, layer, mask);
    let empty = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "layer.merge", json!({"ids": [sub.0, layer.0]}));
    assert_eq!(children(&s, layer), [mask, art, inner]);
    run(&mut s, "layer.merge", json!({"ids": [empty.0, layer.0]}));
    assert!(s.doc().unwrap().doc.node(empty).is_none());
    assert!(node(&s, layer).clips() && node(&s, mask).is_clipping_path());
}

/// A clipping layer merged into another layer leaves its clipping path an ordinary object there, also a
/// group that clipped by the overlap of its members.
#[test]
fn merging_a_clipping_layer_away_releases_its_clipping_mask() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let (a, b, art) = (rect(&mut s, 0.0), rect(&mut s, 10.0), rect(&mut s, 50.0));
    let mask = grouped(&mut s, &[a, b], false);
    s.edit("t", |d, _| {
        d.move_node(mask, Some(layer), 0)?;
        d.node_mut(layer).unwrap().set_clips(true);
        d.node_mut(mask).unwrap().set_clipping_path(true);
        d.node_mut(mask).unwrap().extras_mut().clip_intersect = true;
        Ok(())
    })
    .unwrap();
    assert!(node(&s, mask).is_clipping_path() && node(&s, mask).extras().clip_intersect);
    let top = id(&run(&mut s, "layer.new", json!({"top": true})));
    run(&mut s, "layer.merge", json!({"ids": [layer.0, top.0]}));
    assert_eq!(children(&s, top), [mask, art]);
    assert!(!node(&s, top).clips());
    assert_eq!((node(&s, mask).is_clipping_path(), node(&s, mask).extras().clip_intersect), (false, false));
}

/// Reverse Order leaves the clipping path of a clip group or clipping layer where it is and reverses
/// the other rows. With one other row it is refused, with no undo step.
#[test]
fn reverse_order_keeps_a_clipping_path_in_its_place() {
    for in_layer in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (mask, a, b) = (rect(&mut s, 0.0), rect(&mut s, 50.0), rect(&mut s, 100.0));
        let holder = if in_layer {
            clip_layer(&mut s, layer, mask);
            layer
        } else {
            grouped(&mut s, &[mask, a, b], true)
        };
        let steps = undos(&s);
        assert!(s.execute("layer.reverse", &json!({"ids": [mask.0, b.0]})).is_err());
        assert_eq!((children(&s, holder), undos(&s)), (vec![mask, a, b], steps));
        run(&mut s, "layer.reverse", json!({"ids": [mask.0, a.0, b.0]}));
        assert_eq!((children(&s, holder), undos(&s)), (vec![mask, b, a], steps + 1));
        assert_eq!([mask, a, b].map(|id| node(&s, id).is_clipping_path()), [true, false, false]);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(children(&s, holder), [mask, a, b]);
    }
}

/// Reverse Order takes top-level layers, which no layer or group holds. A layer and an object in another
/// one are refused, with no undo step.
#[test]
fn reverse_order_takes_top_level_layers() {
    let mut s = session();
    let a = s.doc().unwrap().doc.layers[0].id;
    let art = rect(&mut s, 0.0);
    let [b, c] = [(); 2].map(|()| id(&run(&mut s, "layer.new", json!({"top": true}))));
    let order = |s: &Session| s.doc().unwrap().doc.layers.iter().map(|l| l.id).collect::<Vec<_>>();
    assert_eq!(order(&s), [a, b, c]);
    let steps = undos(&s);
    assert!(s.execute("layer.reverse", &json!({"ids": [art.0, b.0]})).is_err());
    assert_eq!((order(&s), undos(&s)), (vec![a, b, c], steps));
    run(&mut s, "layer.reverse", json!({"ids": [a.0, c.0]}));
    assert_eq!((order(&s), undos(&s)), (vec![c, b, a], steps + 1));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(order(&s), [a, b, c]);
}

/// Layer 1 holding rectangles `a` and `b` below two ruler guides → (layer, [a, b], [lower guide, upper guide]).
fn art_and_guides(s: &mut Session) -> (NodeId, [NodeId; 2], [NodeId; 2]) {
    let layer = s.doc().unwrap().doc.layers[0].id;
    let art = [rect(s, 0.0), rect(s, 50.0)];
    for pos in [120, 140] {
        run(s, "guide.add", json!({"layer": layer.0, "vertical": true, "pos": pos}));
    }
    let rows = children(s, layer);
    let &[a, b, lower, upper] = rows.as_slice() else { panic!("two rectangles and two guides, not {rows:?}") };
    assert_eq!([a, b], art);
    assert_eq!([lower, upper].map(|g| node(s, g).is_ruler_guide()), [true, true]);
    (layer, art, [lower, upper])
}

/// Reverse Order reverses a layer's ruler guides apart from its art, so they stay above it. One object
/// and one guide are too few, and the panel does not offer the command for them.
#[test]
fn reverse_order_keeps_ruler_guides_above_the_art() {
    let mut s = session();
    let (layer, [a, b], [lower, upper]) = art_and_guides(&mut s);
    let steps = undos(&s);
    s.doc_mut().unwrap().layer_rows = vec![b, lower];
    assert!(!crate::cmd::rows_taken(&s.doc().unwrap().doc, &[b, lower]).reverse);
    assert!(s.execute("layer.reverse", &json!({})).is_err());
    assert_eq!((children(&s, layer), undos(&s)), (vec![a, b, lower, upper], steps));
    s.doc_mut().unwrap().layer_rows = vec![a, b, lower, upper];
    run(&mut s, "layer.reverse", json!({}));
    assert_eq!((children(&s, layer), undos(&s)), (vec![b, a, upper, lower], steps + 1));
}

/// Collect in New Layer puts the new sublayer below the ruler guides that stay in the layer, also when
/// the topmost row it collects is a guide above one of them.
#[test]
fn collect_in_new_layer_keeps_ruler_guides_above_the_new_layer() {
    for with_art in [false, true] {
        let mut s = session();
        let (layer, [a, b], [lower, upper]) = art_and_guides(&mut s);
        let rows = if with_art { vec![b, upper] } else { vec![upper] };
        s.doc_mut().unwrap().layer_rows.clone_from(&rows);
        let new = id(&run(&mut s, "layer.collectInNew", json!({})));
        assert_eq!(children(&s, new), rows);
        assert_eq!(children(&s, layer), if with_art { vec![a, new, lower] } else { vec![a, b, new, lower] });
    }
}

/// In a sublayer that is a clipping path, Release to Layers (Build) is refused, with no undo step, when a
/// Pathfinder effect combines its objects: each copy would be one more object for the effect. Sequence is
/// taken there, and so is Build without the effect or with one object, which needs no copy.
#[test]
fn building_layers_is_refused_in_a_clipping_path_that_a_pathfinder_effect_combines() {
    for (effect, objects, taken) in [(true, 2, false), (false, 2, true), (true, 1, true)] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
        for i in 0..objects {
            rect(&mut s, 10.0 * f64::from(i));
        }
        run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
        rect(&mut s, 5.0);
        clip_layer(&mut s, layer, sub);
        if effect {
            s.edit("t", |d, _| {
                let effect = Effect { id: "pathfinder.exclude".into(), params: json!({}), visible: true };
                d.node_mut(sub).unwrap().appearance.effects.push(effect);
                Ok(())
            })
            .unwrap();
        }
        let (before, steps) = (s.doc().unwrap().doc.clone(), undos(&s));
        assert_eq!((crate::cmd::can_release_to_layers(&before, sub), crate::cmd::can_build_layers(&before, sub)), (true, taken));
        for (command, params) in
            [("layer.releaseToLayers", json!({"id": sub.0, "build": true})), ("layer.releaseToLayersBuild", json!({"id": sub.0}))]
        {
            assert_eq!(s.execute(command, &params).is_ok(), taken, "{command} effect {effect} objects {objects}");
            if taken {
                run(&mut s, "edit.undo", json!({}));
            }
            assert_eq!((&s.doc().unwrap().doc.layers, undos(&s)), (&before.layers, steps), "{command}");
        }
        run(&mut s, "layer.releaseToLayers", json!({"id": sub.0}));
        assert!(node(&s, sub).is_clipping_path());
    }
}

/// In a sublayer that is a clipping path, Release to Layers (Build) is refused when a copy of area type would
/// lie below a copy of an object that is below the type and has text wrap options: the copy would wrap around
/// it. An object above the type wraps the copies as it wraps the type.
#[test]
fn building_layers_does_not_wrap_copied_type_in_a_clipping_path() {
    for wrap_below in [true, false] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
        let below = rect(&mut s, 20.0);
        run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "One two", "area": {"width": 150, "height": 60}}));
        let above = rect(&mut s, 30.0);
        rect(&mut s, 200.0);
        run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
        rect(&mut s, 5.0);
        clip_layer(&mut s, layer, sub);
        s.edit("t", |d, _| {
            let wraps = d.node_mut(if wrap_below { below } else { above }).unwrap();
            wraps.extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset: 0.0, invert: false });
            Ok(())
        })
        .unwrap();
        assert_eq!(crate::cmd::can_build_layers(&s.doc().unwrap().doc, sub), !wrap_below, "wrap below {wrap_below}");
        assert_eq!(s.execute("layer.releaseToLayersBuild", &json!({"id": sub.0})).is_ok(), !wrap_below, "wrap below {wrap_below}");
    }
}

/// Area type in the current layer.
fn area_type(s: &mut Session) -> NodeId {
    id(&run(s, "text.create", json!({"x": 10, "y": 10, "text": "One two", "area": {"width": 150, "height": 60}})))
}

/// Gives `id` text wrap options.
fn set_wrap(s: &mut Session, id: NodeId) {
    s.edit("t", |d, _| {
        d.node_mut(id).unwrap().extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset: 0.0, invert: false });
        Ok(())
    })
    .unwrap();
}

/// Both Release to Layers commands take `id`, or refuse it with no undo step.
fn assert_released(s: &mut Session, id: NodeId, taken: bool, case: &str) {
    let (before, steps) = (s.doc().unwrap().doc.clone(), undos(s));
    for command in ["layer.releaseToLayers", "layer.releaseToLayersBuild"] {
        assert_eq!(s.execute(command, &json!({"id": id.0})).is_ok(), taken, "{command} {case}");
        if taken {
            run(s, "edit.undo", json!({}));
        }
        assert_eq!((&s.doc().unwrap().doc.layers, undos(s)), (&before.layers, steps), "{command} {case}");
    }
}

/// In a sublayer that is a clipping path, Release to Layers is refused when an object with text wrap options
/// and area type are on either side of a sublayer's edge: the released objects go below the sublayers.
#[test]
fn release_to_layers_keeps_the_wrap_of_type_in_a_clipping_path() {
    for (clips, type_moves, wraps, above, taken) in [
        (true, false, true, true, false),
        (true, true, true, true, false),
        (true, false, false, true, true),
        (true, false, true, false, true),
        (false, false, true, true, true),
    ] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
        let mut moved = NodeId(0);
        for in_inner in [above, !above] {
            if in_inner {
                run(&mut s, "layer.newSublayer", json!({"parent": sub.0}));
            }
            let object = if in_inner == type_moves { rect(&mut s, 20.0) } else { area_type(&mut s) };
            if in_inner == type_moves && wraps {
                set_wrap(&mut s, object);
            }
            if !in_inner {
                moved = object;
            }
            run(&mut s, "layer.setCurrent", json!({"id": sub.0}));
        }
        run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
        rect(&mut s, 5.0);
        if clips {
            clip_layer(&mut s, layer, sub);
        }
        assert_eq!(children(&s, sub).last() == Some(&moved), above);
        assert_released(&mut s, sub, taken, &format!("clips {clips} type moves {type_moves} wraps {wraps} above {above}"));
    }
}

/// In a sublayer that is a clipping path, Release to Layers of a group in another group is refused when its
/// object with text wrap options would go above area type, or out of an outer group with such options.
#[test]
fn releasing_a_nested_group_keeps_the_wrap_of_type_in_a_clipping_path() {
    for (type_above, outer_wraps, taken) in [(true, false, false), (false, false, true), (false, true, false)] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
        let below = if type_above { rect(&mut s, 80.0) } else { area_type(&mut s) };
        let wrapped = rect(&mut s, 20.0);
        let inner = grouped(&mut s, &[wrapped], false);
        let above = if type_above { area_type(&mut s) } else { rect(&mut s, 80.0) };
        let outer = grouped(&mut s, &[inner, above], false);
        set_wrap(&mut s, if outer_wraps { outer } else { wrapped });
        run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
        rect(&mut s, 5.0);
        clip_layer(&mut s, layer, sub);
        assert_eq!((children(&s, sub), children(&s, outer)), (vec![below, outer], vec![inner, above]));
        assert_released(&mut s, inner, taken, &format!("type above {type_above} outer wraps {outer_wraps}"));
    }
}

/// In a sublayer that is a clipping path, Release to Layers of a group with text wrap options above area type
/// gives each member the options. That is refused with Invert Wrap and with a negative offset, where separate
/// shapes leave the type other room than the shape of the whole group, and for a group whose members have too
/// many anchors to join, so that the type keeps out of the box around them.
#[test]
fn releasing_a_group_that_type_in_a_clipping_path_wraps_around_keeps_its_room() {
    for (offset, invert, anchors, taken) in [
        (0.0, false, 4, true),
        (3.0, false, 4, true),
        (0.0, true, 4, false),
        (-3.0, false, 4, false),
        (3.0, false, 100, true),
        (3.0, false, 600, false),
    ] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
        let mask = area_type(&mut s);
        let members = [rect(&mut s, 20.0), rect(&mut s, 60.0)];
        let group = grouped(&mut s, &members, false);
        s.edit("t", |d, _| {
            d.node_mut(group).unwrap().extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset, invert });
            for (member, x) in members.into_iter().zip([20.0, 60.0]) {
                let corner = |i: u32| {
                    let (sin, cos) = (f64::from(i) / f64::from(anchors) * std::f64::consts::TAU).sin_cos();
                    craft_geom::Point::new(x + 10.0 * cos, 40.0 + 10.0 * sin)
                };
                let outline = craft_geom::SubPath::polyline(&(0..anchors).map(corner).collect::<Vec<_>>(), true);
                *d.node_mut(member).unwrap().path_data_mut().unwrap() = craft_geom::PathData::new(vec![outline]);
            }
            Ok(())
        })
        .unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
        rect(&mut s, 5.0);
        clip_layer(&mut s, layer, sub);
        assert_eq!(children(&s, sub), [mask, group]);
        assert_released(&mut s, group, taken, &format!("offset {offset} invert {invert} anchors {anchors}"));
    }
}

/// Release to Layers of a layer that clips by area type is refused when an object with text wrap options is
/// above that type and would go below it. Type that the layer clips can wrap in another way.
#[test]
fn releasing_a_clipping_layer_keeps_the_wrap_of_its_clipping_type() {
    for (type_clips, wraps, below, taken) in
        [(true, true, true, false), (true, false, true, true), (true, true, false, true), (false, true, true, true)]
    {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        if below {
            rect(&mut s, 80.0);
        }
        let (mask, object) = if type_clips { (area_type(&mut s), rect(&mut s, 20.0)) } else { (rect(&mut s, 20.0), area_type(&mut s)) };
        if wraps {
            set_wrap(&mut s, if type_clips { object } else { mask });
        }
        clip_layer(&mut s, layer, mask);
        assert_eq!(children(&s, layer).iter().position(|c| *c == mask), Some(usize::from(below)));
        assert_released(&mut s, layer, taken, &format!("type clips {type_clips} wraps {wraps} below {below}"));
    }
}

/// Release to Layers of a layer is refused when an object with text wrap options is above a sublayer that
/// clips by area type and would go below it.
#[test]
fn releasing_a_layer_keeps_the_wrap_of_type_that_clips_a_sublayer() {
    for clips in [true, false] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
        let mask = area_type(&mut s);
        rect(&mut s, 80.0);
        run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
        let object = rect(&mut s, 20.0);
        set_wrap(&mut s, object);
        if clips {
            clip_layer(&mut s, sub, mask);
        }
        assert_eq!(children(&s, layer), [sub, object]);
        assert_released(&mut s, layer, !clips, &format!("clips {clips}"));
    }
}

/// In a sublayer that is a clipping path, Release to Layers (Build) is refused when it would copy a threaded
/// text frame that continues a numbered list: the copy counts from 1, so its marker has another shape.
#[test]
fn building_layers_does_not_copy_a_frame_that_continues_a_numbered_list_in_a_clipping_path() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
    let lines = ["One"; 12].join("\n");
    let a = id(&run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": lines, "area": {"width": 150, "height": 60}})));
    let b = id(&run(&mut s, "shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 250})));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "text.thread.create", json!({}));
    run(&mut s, "text.setFormat", json!({"ids": [a.0, b.0], "list": "number"}));
    rect(&mut s, 0.0);
    run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
    rect(&mut s, 5.0);
    clip_layer(&mut s, layer, sub);
    assert!(matches!(&node(&s, b).kind, NodeKind::Text(t) if t.list_count > 0 && !t.first_para_continues), "the frame starts with a whole item");
    assert!(!crate::cmd::can_build_layers(&s.doc().unwrap().doc, sub));
    assert!(s.execute("layer.releaseToLayersBuild", &json!({"id": sub.0})).is_err());
}

/// In a sublayer that is a clipping path, Release to Layers (Build) is refused when it would copy a threaded
/// text frame that continues a paragraph: the copy starts one, so its type can have other shapes. As the
/// top object, which is not copied, the frame can stay, and outside a clipping path it can be copied.
#[test]
fn building_layers_does_not_copy_a_continued_text_frame_in_a_clipping_path() {
    for (clips, on_top, taken) in [(true, false, false), (true, true, true), (false, false, true)] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let sub = id(&run(&mut s, "layer.newSublayer", json!({"parent": layer.0})));
        let words = (1..=40).map(|i| format!("word{i}")).collect::<Vec<_>>().join(" ");
        let a = id(&run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": words, "area": {"width": 150, "height": 60}})));
        let b = id(&run(&mut s, "shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 250})));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        run(&mut s, "text.thread.create", json!({}));
        if !on_top {
            rect(&mut s, 0.0);
        }
        run(&mut s, "layer.setCurrent", json!({"id": layer.0}));
        rect(&mut s, 5.0);
        if clips {
            clip_layer(&mut s, layer, sub);
        }
        assert!(matches!(&node(&s, b).kind, NodeKind::Text(t) if t.first_para_continues), "the second frame starts inside the paragraph");
        assert_eq!(children(&s, sub).last() == Some(&b), on_top);
        assert_eq!(crate::cmd::can_build_layers(&s.doc().unwrap().doc, sub), taken, "clips {clips} on top {on_top}");
        assert_eq!(s.execute("layer.releaseToLayersBuild", &json!({"id": sub.0})).is_ok(), taken, "clips {clips} on top {on_top}");
    }
}

#[test]
fn hide_lock_and_outline_others_and_their_all_counterparts() {
    let mut s = session();
    let l1 = s.doc().unwrap().doc.layers[0].id;
    let l2 = id(&run(&mut s, "layer.new", json!({})));
    let l3 = id(&run(&mut s, "layer.new", json!({})));
    run(&mut s, "layer.setCurrent", json!({"id": l2.0}));
    let flags = |s: &Session, f: fn(&Node) -> bool| [l1, l2, l3].map(|l| f(&node(s, l)));
    assert_eq!(run(&mut s, "layer.hideOthers", json!({}))["count"], 2);
    assert_eq!(flags(&s, |n| n.visible), [false, true, false]);
    run(&mut s, "layer.showAll", json!({}));
    assert_eq!(flags(&s, |n| n.visible), [true; 3]);
    run(&mut s, "layer.lockOthers", json!({}));
    assert_eq!(flags(&s, |n| n.locked), [true, false, true]);
    run(&mut s, "layer.unlockAll", json!({}));
    assert_eq!(flags(&s, |n| n.locked), [false; 3]);
    run(&mut s, "layer.outlineOthers", json!({}));
    let preview = |n: &Node| matches!(n.kind, NodeKind::Layer { preview: true, .. });
    assert_eq!(flags(&s, preview), [false, true, false]);
    run(&mut s, "layer.previewAll", json!({}));
    assert_eq!(flags(&s, preview), [true; 3]);
    assert_eq!(run(&mut s, "layer.previewAll", json!({}))["count"], 0, "nothing to do: no undo step");
}

/// #1158: Alt-click on a hidden (locked) layer's eye (lock) isolates it: it shows (unlocks) as the
/// others hide (lock), in one undo step.
#[test]
fn hide_and_lock_others_show_and_unlock_the_layer_kept() {
    let mut s = session();
    let l1 = s.doc().unwrap().doc.layers[0].id;
    let l2 = id(&run(&mut s, "layer.new", json!({})));
    let flags = |s: &Session, f: fn(&Node) -> bool| [l1, l2].map(|l| f(&node(s, l)));
    run(&mut s, "layer.setProps", json!({"ids": [l2.0], "visible": false, "locked": true}));
    assert_eq!(run(&mut s, "layer.hideOthers", json!({"ids": [l2.0]}))["count"], 2);
    assert_eq!(flags(&s, |n| n.visible), [false, true]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(flags(&s, |n| n.visible), [true, false], "one undo step");
    run(&mut s, "layer.lockOthers", json!({"ids": [l2.0]}));
    assert_eq!(flags(&s, |n| n.locked), [true, false]);
}

#[test]
fn locate_object_highlights_its_row() {
    let mut s = session();
    let (layer, sub, _, g, b, _) = tree(&mut s);
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    let r = run(&mut s, "layer.locate", json!({}));
    assert_eq!(r["ancestry"], json!([layer.0, sub.0, g.0]));
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![g]);
    assert_eq!(run(&mut s, "layer.locate", json!({"id": b.0}))["id"], b.0);
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("layer.locate", &json!({})).is_err());
}

/// With several objects selected, Locate Object finds the frontmost one in the stacking order,
/// whatever order they were selected in; an `id` still wins.
#[test]
fn locate_object_finds_the_frontmost_selected_object() {
    let mut s = session();
    let (_, sub, a, g, b, c) = tree(&mut s);
    let top = id(&run(&mut s, "layer.new", json!({"top": true})));
    let d = rect(&mut s, 400.0);
    let locate = |s: &mut Session, ids: &[NodeId]| {
        run(s, "select.set", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
        assert_eq!(s.doc().unwrap().selection.objects.last(), ids.last(), "selected in this order");
        run(s, "layer.locate", json!({}))["id"].clone()
    };
    // In one sublayer, the group in front of the rectangle selected last.
    assert_eq!(locate(&mut s, &[g, a]), json!(g.0));
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![g]);
    // The sublayer sits in front of the art directly in its layer.
    assert_eq!(locate(&mut s, &[a, c]), json!(a.0));
    // A higher layer wins over everything below it.
    assert_eq!(locate(&mut s, &[d, b, c]), json!(d.0));
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![d]);
    // A group and its member: the member paints after the group it is in.
    assert_eq!(locate(&mut s, &[b, g]), json!(b.0));
    // Added one at a time, as by Shift-clicks.
    run(&mut s, "select.set", json!({"ids": [d.0]}));
    run(&mut s, "select.add", json!({"ids": [a.0]}));
    assert_eq!(run(&mut s, "layer.locate", json!({}))["id"], d.0);
    // An id still locates that object, behind the selection or not.
    assert_eq!(run(&mut s, "layer.locate", json!({"id": c.0}))["id"], c.0);
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![c]);
    // Locate Layer takes the layer of the frontmost selected object.
    run(&mut s, "select.set", json!({"ids": [d.0, a.0]}));
    assert_eq!(run(&mut s, "layer.locate", json!({"layersOnly": true})), json!({"id": top.0, "objectId": d.0, "ancestry": [top.0]}));
    run(&mut s, "select.set", json!({"ids": [a.0, c.0]}));
    assert_eq!(run(&mut s, "layer.locate", json!({"layersOnly": true}))["id"], sub.0);
}

/// Locate Layer (`layersOnly`, sent while Show Layers Only is on) highlights the innermost layer
/// or sublayer holding the object, through any groups; a layer locates itself.
#[test]
fn locate_layer_highlights_the_layer_holding_the_object() {
    let mut s = session();
    let (layer, sub, _, g, b, c) = tree(&mut s);
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    let r = run(&mut s, "layer.locate", json!({"layersOnly": true}));
    assert_eq!(r, json!({"id": sub.0, "objectId": b.0, "ancestry": [layer.0, sub.0]}), "the group's sublayer");
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![sub]);
    assert_eq!(s.doc().unwrap().layers_reveal, Some(crate::LayersReveal::Row(sub)), "the Layers panel reveals the located row");
    s.doc_mut().unwrap().layers_reveal = None;
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "layer.locate", json!({"layersOnly": true}));
    assert_eq!(s.doc().unwrap().layers_reveal, Some(crate::LayersReveal::Row(sub)), "again for a row already highlighted");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    assert_eq!(run(&mut s, "layer.locate", json!({"id": c.0, "layersOnly": true}))["id"], layer.0, "art directly in a layer");
    assert_eq!(s.doc().unwrap().highlighted_rows(), vec![layer]);
    let r = run(&mut s, "layer.locate", json!({"id": sub.0, "layersOnly": true}));
    assert_eq!((r["id"].clone(), r["objectId"].clone()), (json!(sub.0), json!(sub.0)), "a sublayer locates itself");
    // Off, the object's own row is highlighted, as before.
    assert_eq!(run(&mut s, "layer.locate", json!({"id": g.0, "layersOnly": false})), json!({"id": g.0, "ancestry": [layer.0, sub.0, g.0]}));
    // Bad input changes nothing.
    for p in [json!({"id": b.0, "layersOnly": "yes"}), json!({"id": 999_999, "layersOnly": true})] {
        assert!(s.execute("layer.locate", &p).is_err(), "{p}");
        assert_eq!(s.doc().unwrap().highlighted_rows(), vec![g], "{p}");
        assert_eq!(s.doc().unwrap().layers_reveal, Some(crate::LayersReveal::Row(g)), "{p}");
    }
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("layer.locate", &json!({"layersOnly": true})).is_err(), "nothing selected");
}

/// The session asks the Layers panel to reveal what a top-level command changed: isolation, then
/// the highlighted rows, the last selected object and the current layer. An open interaction asks
/// for nothing, and a failed command changes nothing.
#[test]
fn the_layers_panel_is_asked_to_reveal_what_a_command_changed() {
    use crate::LayersReveal::{Current, Row, Selected};
    let mut s = session();
    let (layer, sub, _, g, b, c) = tree(&mut s);
    let take = |s: &mut Session| s.doc_mut().unwrap().layers_reveal.take();
    take(&mut s);
    run(&mut s, "layer.highlight", highlight_params([c], "set"));
    take(&mut s);
    run(&mut s, "layer.highlight", highlight_params([g], "set"));
    assert_eq!(take(&mut s), Some(Row(g)), "a highlighted row");
    // The current layer changes with the selection of art in another layer: the new selection asks
    // for its object, and the panel falls back to the current layer when it does not locate it.
    s.doc_mut().unwrap().active_layer = Some(sub);
    run(&mut s, "select.set", json!({"ids": [c.0]}));
    assert_eq!(take(&mut s), Some(Selected(c)), "a new selection wins over a new current layer");
    // A new current layer alone asks for it: the highlighted row made current again.
    run(&mut s, "layer.highlight", highlight_params([c], "set"));
    take(&mut s);
    s.doc_mut().unwrap().active_layer = Some(sub);
    run(&mut s, "layer.setCurrent", json!({"id": c.0}));
    assert_eq!(take(&mut s), Some(Current(layer)), "a new current layer alone");
    // Within the current layer only the last selected object changes.
    s.doc_mut().unwrap().active_layer = Some(sub);
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    take(&mut s);
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    assert_eq!(take(&mut s), Some(Selected(g)), "the last selected object");
    // Isolation entered and left reveals the isolated row.
    run(&mut s, "object.isolate", json!({"id": g.0}));
    assert_eq!(take(&mut s), Some(Row(g)), "isolation entered");
    run(&mut s, "object.exitIsolation", json!({}));
    assert_eq!(take(&mut s), Some(Row(g)), "isolation left");
    // A failed command asks for nothing.
    assert!(s.execute("layer.locate", &json!({"id": 999_999})).is_err());
    assert_eq!(take(&mut s), None);
    // A command inside an open interaction asks for nothing either.
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    take(&mut s);
    s.begin_interaction("Drag").unwrap();
    run(&mut s, "select.set", json!({"ids": [b.0]}));
    assert_eq!(take(&mut s), None, "a preview");
    s.cancel_interaction().unwrap();
}

#[test]
fn the_clipping_mask_button_acts_on_the_highlighted_group() {
    let mut s = session();
    let (_, _, a, g, _, _) = tree(&mut s);
    run(&mut s, "layer.move", json!({"ids": [a.0], "target": g.0}));
    run(&mut s, "layer.setCurrent", json!({"id": g.0}));
    assert_eq!(run(&mut s, "layer.clippingMask.toggle", json!({}))["clip"], true);
    assert!(node(&s, g).clips());
}

/// #785: explicit malformed layer targets must never become the current-layer default.
#[test]
fn layer_delete_rejects_invalid_explicit_targets() {
    let mut unexpected = vec![];
    for params in [json!({"id": "1"}), json!({"ids": [1, "2"]}), json!({"id": "$1.id"})] {
        let mut s = session();
        run(&mut s, "layer.new", json!({}));
        run(&mut s, "layer.new", json!({}));
        let before = layer_target_snapshot(&s);
        let result = s.execute("layer.delete", &params);
        if result.is_ok() {
            let names: Vec<_> = s.doc().unwrap().doc.layers.iter().map(|l| l.display_name()).collect();
            unexpected.push(format!("{params}: {result:?}; remaining layers {names:?}"));
        } else {
            assert_eq!(layer_target_snapshot(&s), before, "{params}");
        }
    }
    assert!(unexpected.is_empty(), "malformed requests succeeded: {}", unexpected.join("; "));
}

fn layer_target_snapshot(s: &Session) -> Value {
    let st = s.doc().unwrap();
    let history =
        |entries: &[HistoryEntry]| entries.iter().map(|e| json!({"label": e.label, "doc": e.doc, "selection": e.selection})).collect::<Vec<_>>();
    json!({"doc": st.doc, "selection": st.selection, "revision": st.revision, "activeLayer": st.active_layer,
        "rows": st.layer_rows, "undo": history(&st.history.undo), "redo": history(&st.history.redo)})
}

fn layer_target_fixture() -> (Session, Vec<NodeId>) {
    let mut s = session();
    let first = s.doc().unwrap().doc.layers[0].id;
    rect(&mut s, 0.0);
    let second = id(&run(&mut s, "layer.new", json!({})));
    rect(&mut s, 40.0);
    let third = id(&run(&mut s, "layer.new", json!({})));
    rect(&mut s, 80.0);
    run(&mut s, "layer.highlight", json!({"ids": [first.0, second.0]}));
    (s, vec![first, second, third])
}

fn malformed_layer_targets(first: NodeId, second: NodeId) -> Vec<Value> {
    let mut params = vec![];
    for bad in [json!("1"), json!("$1.id"), json!(1.0), json!(1.5), json!(-1), Value::Null, json!(true), json!({}), json!([])] {
        params.push(json!({"id": bad}));
        params.push(json!({"ids": [first.0, bad]}));
    }
    for bad in [Value::Null, json!("1"), json!(1), json!(false), json!({})] {
        params.push(json!({"ids": bad, "id": first.0}));
    }
    for missing in [0, u64::MAX] {
        params.push(json!({"id": missing}));
        params.push(json!({"ids": [first.0, second.0, missing]}));
    }
    params
}

fn assert_layer_target_error(s: &mut Session, command: &str, params: Value) {
    let before = layer_target_snapshot(s);
    let error = s.execute(command, &params).unwrap_err();
    assert!(error.to_string().contains(command), "{command} {params}: {error}");
    assert_eq!(layer_target_snapshot(s), before, "{command} {params}: rejected targets must leave all state unchanged");
}

/// #785: shared row commands reject malformed or unknown targets before any partial edits.
#[test]
fn layer_target_validation_keeps_document_selection_revision_and_history_unchanged() {
    let (_, rows) = layer_target_fixture();
    for command in [
        "layer.delete",
        "layer.duplicate",
        "layer.setProps",
        "layer.template",
        "layer.merge",
        "layer.reverse",
        "layer.hideOthers",
        "layer.outlineOthers",
        "layer.lockOthers",
    ] {
        for mut params in malformed_layer_targets(rows[0], rows[1]) {
            let (mut s, _) = layer_target_fixture();
            if command == "layer.setProps" {
                params["name"] = json!("Changed");
            }
            assert_layer_target_error(&mut s, command, params);
        }
    }
}

/// These commands have their own selectors, not the shared row-default parser.
#[test]
fn layer_collect_and_flatten_validate_their_own_explicit_targets() {
    let (_, rows) = layer_target_fixture();
    for params in malformed_layer_targets(rows[0], rows[1]) {
        let command = if params.get("ids").is_some() { "layer.collectInNew" } else { "layer.flatten" };
        let (mut s, _) = layer_target_fixture();
        assert_layer_target_error(&mut s, command, params);
    }
}

/// Truncation limits work, not validation: a malformed or unknown tail cannot be ignored.
#[test]
fn layer_target_arrays_are_fully_validated_before_the_row_limit() {
    // The existing panel row limit is 100,000; exercise the public command beyond it.
    const ROW_LIMIT: usize = 100_000;
    for tail in [json!("$1.id"), json!(u64::MAX)] {
        let (mut s, rows) = layer_target_fixture();
        let mut values = vec![json!(rows[0].0); ROW_LIMIT + 1];
        *values.last_mut().unwrap() = tail;
        assert_layer_target_error(&mut s, "layer.delete", json!({"ids": values}));
    }
    let (mut s, rows) = layer_target_fixture();
    let mut values = vec![json!(rows[0].0); ROW_LIMIT + 1];
    *values.last_mut().unwrap() = json!(rows[1].0);
    run(&mut s, "layer.setProps", json!({"ids": values, "name": "Within limit"}));
    assert_eq!(node(&s, rows[0]).name.as_deref(), Some("Within limit"));
    assert_ne!(node(&s, rows[1]).name.as_deref(), Some("Within limit"), "the valid tail remains beyond the work cap");
}

#[test]
fn layer_target_defaults_and_valid_explicit_precedence_are_preserved() {
    let (mut s, rows) = layer_target_fixture();
    run(&mut s, "layer.setProps", json!({"name": "Highlighted"}));
    assert_eq!(node(&s, rows[0]).name.as_deref(), Some("Highlighted"));
    assert_eq!(node(&s, rows[1]).name.as_deref(), Some("Highlighted"));
    run(&mut s, "layer.setProps", json!({"id": rows[2].0, "name": "Single"}));
    assert_eq!(node(&s, rows[2]).name.as_deref(), Some("Single"));
    let before = undos(&s);
    run(&mut s, "layer.setProps", json!({"ids": [rows[1].0, rows[0].0, rows[1].0], "id": "$1.id", "name": "Explicit"}));
    assert_eq!(node(&s, rows[0]).name.as_deref(), Some("Explicit"));
    assert_eq!(node(&s, rows[1]).name.as_deref(), Some("Explicit"));
    assert_eq!(node(&s, rows[2]).name.as_deref(), Some("Single"));
    assert_eq!(undos(&s), before + 1, "duplicates remain one edit");
    assert_layer_target_error(&mut s, "layer.setProps", json!({"ids": [], "id": rows[2].0, "name": "Must not fall back"}));
    run(&mut s, "layer.setCurrent", json!({"id": rows[2].0}));
    run(&mut s, "layer.highlight", json!({"ids": []}));
    run(&mut s, "layer.setProps", json!({"name": "Current"}));
    assert_eq!(node(&s, rows[2]).name.as_deref(), Some("Current"));
    let before = undos(&s);
    run(&mut s, "layer.delete", json!({}));
    assert!(s.doc().unwrap().doc.node(rows[2]).is_none());
    assert_eq!(undos(&s), before + 1);
}

#[test]
fn layer_collect_and_flatten_keep_valid_and_omitted_target_behavior() {
    let (mut s, rows) = layer_target_fixture();
    let r = run(&mut s, "layer.flatten", json!({"id": rows[2].0}));
    assert_eq!(r["id"], json!(rows[2].0));
    assert_eq!(s.doc().unwrap().doc.layers.len(), 1);
    let (mut s, _) = layer_target_fixture();
    let selected = s.doc().unwrap().selection.objects.clone();
    s.doc_mut().unwrap().layer_rows.clear();
    let r = run(&mut s, "layer.collectInNew", json!({}));
    let collected = id(&r);
    assert!(selected.iter().all(|id| parent(&s, *id) == Some(collected)));
}
