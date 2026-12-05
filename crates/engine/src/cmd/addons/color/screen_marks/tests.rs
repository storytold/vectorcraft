use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_geom::Rect;

use super::{COMMAND, LAYER_NAME};
use crate::Session;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

fn run(s: &mut Session, p: Value) -> Value {
    s.execute(COMMAND, &p).unwrap()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn node(s: &Session, id: u64) -> Node {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone()
}

/// The targets of group `g`: each one's three paths.
fn targets(g: &Node) -> Vec<Vec<Node>> {
    g.children()
        .unwrap()
        .iter()
        .filter(|n| n.name.as_deref() == Some("Registration Target"))
        .map(|t| t.children().unwrap().iter().map(|p| (**p).clone()).collect())
        .collect()
}

/// The type lines of group `g`, top to bottom as stored.
fn lines(g: &Node) -> Vec<vectorcraft_doc::TextObject> {
    g.children()
        .unwrap()
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some((**t).clone()),
            _ => None,
        })
        .collect()
}

fn bounds(n: &Node) -> Rect {
    n.geometric_bounds().unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// The swatch solid paint `p` links to.
fn swatch_of(p: &Paint) -> Option<String> {
    match p {
        Paint::Solid { swatch, .. } => swatch.clone(),
        _ => None,
    }
}

#[test]
fn default_targets_go_on_a_locked_bottom_layer_in_registration_in_one_undo_step() {
    let mut s = session();
    let art = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let undo = undo_len(&s);
    let r = run(&mut s, json!({}));
    assert_eq!(r["changed"], json!(true));
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(art)], "the selection is kept");
    let doc = &s.doc().unwrap().doc;
    let layer = &doc.layers[0];
    assert_eq!(layer.id.0, r["layer"].as_u64().unwrap(), "the marks layer is at the bottom of the stack");
    assert_eq!(layer.name.as_deref(), Some(LAYER_NAME));
    assert!(layer.locked && layer.visible, "the marks layer is locked");
    assert_eq!(doc.layers.len(), 2);
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1, "one group for the active artboard");
    let g = node(&s, ids[0].as_u64().unwrap());
    assert_eq!(super::tag(&g), Some(doc.artboards[0].id.to_string().as_str()));
    let t = targets(&g);
    assert_eq!(t.len(), 4, "top, bottom, left and right by default");
    assert!(lines(&g).is_empty(), "no type lines unless asked for");
    for paths in &t {
        assert_eq!(paths.len(), 3, "a ring and two cross lines");
        for p in paths {
            assert!(p.appearance.stroke_paint().is_registration(), "stroked in [Registration]");
            assert!(p.appearance.fill_paint().is_none());
            assert!(close(p.appearance.stroke_width(), 1.0));
        }
    }
    // The top target: its 36 pt box 18 pt in from the top edge, centered across.
    let top = &t[0];
    let ring = bounds(&top[0]);
    assert!(close(ring.width(), 18.0) && close(ring.center().x, 300.0) && close(ring.center().y, 36.0), "{ring:?}");
    let across = bounds(&top[1]);
    assert!(close(across.x0, 282.0) && close(across.x1, 318.0), "{across:?}");
    let down = bounds(&top[2]);
    assert!(close(down.y0, 18.0) && close(down.y1, 54.0), "{down:?}");
    // Left, right and bottom.
    let centers: Vec<_> = t.iter().map(|p| bounds(&p[0]).center()).collect();
    assert!(close(centers[1].x, 36.0) && close(centers[1].y, 200.0), "left: {:?}", centers[1]);
    assert!(close(centers[2].x, 564.0) && close(centers[2].y, 200.0), "right: {:?}", centers[2]);
    assert!(close(centers[3].x, 300.0) && close(centers[3].y, 364.0), "bottom: {:?}", centers[3]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers.len(), 1, "undo removes the layer and its marks");
}

#[test]
fn positions_size_weight_inset_and_a_spot_ink_shape_the_targets() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Plate Red", "color": "#cc1122", "spot": true})).unwrap();
    let p = json!({"positions": ["bottomRight", "topLeft"], "size": 20, "weight": 0.5, "inset": -30, "ink": "Plate Red"});
    let r = run(&mut s, p);
    let g = node(&s, r["ids"][0].as_u64().unwrap());
    let t = targets(&g);
    assert_eq!(t.len(), 2);
    // Drawn in POSITIONS order: top left first. A negative inset puts the targets outside.
    let tl = bounds(&t[0][0]).center();
    let br = bounds(&t[1][0]).center();
    assert!(close(tl.x, -20.0) && close(tl.y, -20.0), "{tl:?}");
    assert!(close(br.x, 620.0) && close(br.y, 420.0), "{br:?}");
    assert!(close(bounds(&t[0][0]).width(), 10.0), "the ring is half the target's width");
    assert!(close(bounds(&t[0][1]).width(), 20.0));
    for p in t.iter().flatten() {
        assert_eq!(swatch_of(&p.appearance.stroke_paint()).as_deref(), Some("Plate Red"), "the stroke links to the spot swatch");
        assert!(close(p.appearance.stroke_width(), 0.5));
    }
}

#[test]
fn a_second_run_replaces_the_marks_and_an_unchanged_run_adds_no_undo_step() {
    let mut s = session();
    let first = run(&mut s, json!({"size": 30}));
    let layer = first["layer"].clone();
    let undo = undo_len(&s);
    let again = run(&mut s, json!({"size": 30}));
    assert_eq!(again["changed"], json!(false));
    assert_eq!(again["ids"], first["ids"], "the same group stays");
    assert_eq!(undo_len(&s), undo, "nothing changed: no undo step");
    let r = run(&mut s, json!({"size": 40, "positions": ["top"]}));
    assert_eq!(r["changed"], json!(true));
    assert_eq!(r["layer"], layer, "the same layer is reused");
    assert_eq!(undo_len(&s), undo + 1);
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.layers.len(), 2, "no second marks layer");
    let kids = doc.layers[0].children().unwrap();
    assert_eq!(kids.len(), 1, "the earlier marks are replaced");
    let t = targets(&kids[0]);
    assert_eq!(t.len(), 1);
    assert!(close(bounds(&t[0][1]).width(), 40.0));
    assert!(doc.node(NodeId(first["ids"][0].as_u64().unwrap())).is_none(), "the earlier group is gone");
}

#[test]
fn widening_an_artboard_without_changing_the_marks_adds_no_undo_step() {
    let mut s = session();
    let p = json!({"positions": ["topLeft"]});
    let first = run(&mut s, p.clone());
    let before = node(&s, first["ids"][0].as_u64().unwrap());
    s.execute("artboard.setProps", &json!({"index": 0, "width": 800})).unwrap();
    let undo = undo_len(&s);
    let again = run(&mut s, p);
    assert_eq!(again["changed"], json!(false));
    assert_eq!(again["ids"], first["ids"], "the same group stays");
    assert!(node(&s, again["ids"][0].as_u64().unwrap()) == before, "the existing group stays unchanged");
    assert_eq!(undo_len(&s), undo, "unchanged marks add no undo step after a resize");
}

#[test]
fn replacing_the_marks_keeps_a_selected_slice_selected() {
    let mut s = session();
    run(&mut s, json!({}));
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
    s.execute("object.slice.make", &json!({})).unwrap();
    s.execute("select.object.slices", &json!({})).unwrap();
    let before = s.doc().unwrap().selection.clone();
    assert!(!before.slices.is_empty());
    let r = run(&mut s, json!({"size": 50}));
    assert_eq!(r["changed"], json!(true));
    assert!(s.doc().unwrap().selection == before, "the selection is kept as it was");
}

#[test]
fn marks_past_the_canvas_edge_are_refused() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 3999000, "y": 0, "width": 900, "height": 100})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute(COMMAND, &json!({"artboard": 1, "positions": ["right"], "inset": -1000})).unwrap_err().to_string();
    assert!(err.contains("edge of the canvas"), "{err}");
    assert!(s.doc().unwrap().doc == before);
    run(&mut s, json!({"artboard": 1, "positions": ["right"]}));
}

#[test]
fn the_target_weight_does_not_pad_lines_of_type_at_the_canvas_edge() {
    let mut s = session();
    // The artboard ends 10 pt inside the canvas edge.
    s.execute("artboard.new", &json!({"x": 3999090, "y": 0, "width": 900, "height": 100})).unwrap();
    let p = json!({"artboard": 1, "positions": [], "info": true, "textAlign": "right", "inset": 0, "weight": 20});
    let r = run(&mut s, p);
    assert_eq!(lines(&node(&s, r["ids"][0].as_u64().unwrap())).len(), 1);
}

#[test]
fn a_target_reaches_past_its_paths_by_half_its_weight_at_the_canvas_edge() {
    let mut s = session();
    // The artboard ends at the canvas edge.
    s.execute("artboard.new", &json!({"x": 3999100, "y": 0, "width": 900, "height": 100})).unwrap();
    // The cross ends 15 pt inside the edge, and its 20 pt stroke reaches 10 pt past that.
    let r = run(&mut s, json!({"artboard": 1, "positions": ["right"], "size": 36, "weight": 20, "inset": 15}));
    assert_eq!(targets(&node(&s, r["ids"][0].as_u64().unwrap())).len(), 1);
    // 5 pt inside the edge, the stroke reaches 5 pt past it.
    let err = s.execute(COMMAND, &json!({"artboard": 1, "positions": ["right"], "size": 36, "weight": 20, "inset": 5})).unwrap_err().to_string();
    assert!(err.contains("edge of the canvas"), "{err}");
}

#[test]
fn every_artboard_gets_its_group_and_one_artboard_rerun_keeps_the_others() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 800, "y": 0, "width": 200, "height": 100})).unwrap();
    let r = run(&mut s, json!({"allArtboards": true, "positions": ["top"]}));
    assert_eq!(r["ids"].as_array().unwrap().len(), 2);
    let second = node(&s, r["ids"][1].as_u64().unwrap());
    let c = bounds(&targets(&second)[0][0]).center();
    assert!(close(c.x, 900.0) && close(c.y, 36.0), "the second artboard's own target: {c:?}");
    let only = run(&mut s, json!({"artboard": 1, "positions": ["bottom"]}));
    assert_eq!(only["ids"].as_array().unwrap().len(), 1);
    let doc = &s.doc().unwrap().doc;
    let kids = doc.layers[0].children().unwrap();
    assert_eq!(kids.len(), 2, "the first artboard's marks stay");
    assert!(kids.iter().any(|k| k.id.0 == r["ids"][0].as_u64().unwrap()));
    let c = bounds(&targets(&node(&s, only["ids"][0].as_u64().unwrap()))[0][0]).center();
    assert!(close(c.x, 900.0) && close(c.y, 64.0), "{c:?}");
}

#[test]
fn the_ink_line_names_each_spot_ink_in_its_own_ink_and_the_file_line_gives_name_and_time() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Plate Red", "color": "#cc1122", "spot": true})).unwrap();
    s.execute("swatch.new", &json!({"name": "Plate Blue", "color": "#1122cc", "spot": true})).unwrap();
    s.execute("swatch.new", &json!({"name": "Process", "color": "#22cc11"})).unwrap();
    s.execute("swatch.new", &json!({"colors": [{"swatch": "Plate Red", "tint": 50}]})).unwrap();
    // A tint swatch marked spot, as a file can hold one, is still a tint of its ink.
    let st = s.doc_mut().unwrap();
    let mut tints = 0;
    for w in std::sync::Arc::make_mut(&mut st.doc).swatches_iter_mut().filter(|w| w.tint_of().is_some()) {
        w.spot = true;
        tints += 1;
    }
    assert_eq!(tints, 1);
    let title = s.doc().unwrap().doc.title.clone();
    // 2026-03-04 05:06 UTC.
    let r = run(&mut s, json!({"positions": [], "inks": true, "info": true, "time": 1772600760}));
    assert_eq!(r["inks"], json!(["Plate Red", "Plate Blue"]), "spot inks only: process, tints and [Registration] left out");
    let g = node(&s, r["ids"][0].as_u64().unwrap());
    assert!(targets(&g).is_empty());
    let l = lines(&g);
    assert_eq!(l.len(), 2);
    let names: Vec<_> = l[0].runs.iter().map(|run| (run.text.trim().to_string(), swatch_of(&run.style.fill))).collect();
    assert_eq!(names, [("Plate Red".into(), Some("Plate Red".into())), ("Plate Blue".into(), Some("Plate Blue".into()))]);
    assert_eq!(l[1].plain_text(), format!("{title}   2026-03-04 05:06 UTC"));
    assert!(l[1].runs[0].style.fill.is_registration(), "the file line prints on every plate");
    assert!(l.iter().all(|t| close(t.runs[0].style.size, 9.0)));
    // At the bottom left by default: the file line is the lower one, both 18 pt in.
    let doc = &s.doc().unwrap().doc;
    let kids = g.children().unwrap();
    let texts: Vec<_> = kids.iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| doc.bounds_of(&[n.id], false).unwrap()).collect();
    assert!(texts[0].y1 <= texts[1].y0 + 1e-6, "the ink line sits above the file line");
    assert!((texts[1].y1 - 382.0).abs() < 0.5 && (texts[0].x0 - 18.0).abs() < 0.5, "{texts:?}");
    // No date without a time.
    let r = run(&mut s, json!({"positions": [], "info": true, "time": null}));
    assert_eq!(lines(&node(&s, r["ids"][0].as_u64().unwrap()))[0].plain_text(), title);
}

#[test]
fn lines_at_the_top_right_start_past_a_corner_target() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Plate Red", "color": "#cc1122", "spot": true})).unwrap();
    let p = json!({"positions": ["topRight"], "inks": true, "textPlace": "top", "textAlign": "right", "textSize": 12});
    let r = run(&mut s, p);
    let g = node(&s, r["ids"][0].as_u64().unwrap());
    let doc = &s.doc().unwrap().doc;
    let text = g.children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| doc.bounds_of(&[n.id], false).unwrap()).unwrap();
    let target = bounds(&targets(&g)[0][1]);
    // 600 - 18 (inset) - 36 (target) - 12 (a gap of the type size).
    assert!((text.x1 - 534.0).abs() < 0.5, "{text:?}");
    assert!(text.x1 < target.x0, "the line clears the corner target");
    assert!((text.y0 - 18.0).abs() < 0.5, "{text:?}");
    assert!(close(lines(&g)[0].runs[0].style.size, 12.0));
}

#[test]
fn lines_move_up_past_a_bottom_center_target_they_would_cross() {
    let mut s = session();
    let p = json!({"positions": ["bottom"], "info": true, "time": 1772600760, "textSize": 72});
    let r = run(&mut s, p);
    let g = node(&s, r["ids"][0].as_u64().unwrap());
    let doc = &s.doc().unwrap().doc;
    let text = g.children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| doc.bounds_of(&[n.id], false).unwrap()).unwrap();
    let target = targets(&g)[0].iter().map(bounds).reduce(|a, b| a.union(b)).unwrap();
    assert!(text.x0 < target.x1 && text.x1 > target.x0, "the line is long enough to reach the target: {text:?} {target:?}");
    assert!(text.y1 <= target.y0, "the line sits above the bottom target: {text:?} {target:?}");
}

#[test]
fn lines_do_not_move_above_a_short_artboard_to_clear_a_bottom_target() {
    let mut s = session();
    s.execute("artboard.setProps", &json!({"index": 0, "width": 100, "height": 56})).unwrap();
    let p = json!({"positions": [], "info": true, "time": 1772600760});
    let original = run(&mut s, p.clone());
    let original_bounds = bounds(&node(&s, original["ids"][0].as_u64().unwrap()));
    let mut with_target = p;
    with_target["positions"] = json!(["bottom"]);
    let r = run(&mut s, with_target);
    let g = node(&s, r["ids"][0].as_u64().unwrap());
    let text = g.children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| bounds(n)).unwrap();
    let target = targets(&g)[0].iter().map(bounds).reduce(|a, b| a.union(b)).unwrap();
    assert!(text.x0 < target.x1 && text.x1 > target.x0, "the file line reaches the bottom target: {text:?} {target:?}");
    assert!(text.y0 >= 0.0 && text.y1 <= 56.0, "the line stays vertically inside the artboard: {text:?}");
    assert_eq!(text, original_bounds, "the line keeps its original placement when shifting would leave the artboard");
}

#[test]
fn lines_do_not_move_onto_the_opposite_target_on_a_short_artboard() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 110})).unwrap();
    let p = json!({"artboard": 1, "positions": ["top", "bottom"], "info": true, "time": 1772600760, "textSize": 24});
    let r = run(&mut s, p);
    let g = node(&s, r["ids"][0].as_u64().unwrap());
    let doc = &s.doc().unwrap().doc;
    let text = g.children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| doc.bounds_of(&[n.id], false).unwrap()).unwrap();
    let top = targets(&g)[0].iter().map(bounds).reduce(|a, b| a.union(b)).unwrap();
    assert!(text.x1 <= top.x0 || text.y0 >= top.y1, "the line stays off the top target: {text:?} {top:?}");
}

#[test]
fn marks_copied_with_a_duplicated_artboard_belong_to_the_copy() {
    let mut s = session();
    run(&mut s, json!({}));
    s.execute("artboard.duplicate", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    let kids = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    assert_eq!(kids(&s), 2, "the duplicate carries a copy of the marks");
    let copy = run(&mut s, json!({"artboard": 1, "size": 30}));
    assert_eq!(kids(&s), 2, "marking the duplicate replaces the copy");
    let source = run(&mut s, json!({}));
    assert_eq!(source["changed"], json!(false), "the source artboard's marks are unchanged");
    assert_eq!(kids(&s), 2);
    assert!(s.doc().unwrap().doc.node(NodeId(copy["ids"][0].as_u64().unwrap())).is_some(), "the duplicate's marks stay");
}

#[test]
fn marks_copied_with_a_pasted_artboard_belong_to_the_pasted_one() {
    let mut s = session();
    let r = run(&mut s, json!({}));
    s.execute("layer.setProps", &json!({"id": r["layer"], "locked": false})).unwrap();
    s.execute("artboard.copy", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
    let kids = |s: &Session| s.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, |k| k.len())).sum::<usize>();
    let before = kids(&s);
    run(&mut s, json!({"artboard": 1, "size": 30}));
    assert_eq!(kids(&s), before, "marking the pasted artboard replaces the pasted copy");
    let source = run(&mut s, json!({}));
    assert_eq!(source["changed"], json!(false), "the source artboard's marks are unchanged");
}

#[test]
fn marks_copied_with_an_artboard_paste_back_into_their_locked_layer() {
    let mut s = session();
    let r = run(&mut s, json!({}));
    let layer = NodeId(r["layer"].as_u64().unwrap());
    s.execute("artboard.copy", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let marks = |s: &Session| s.doc().unwrap().doc.node(layer).map(|l| (l.locked, l.children().map_or(0, |k| k.len())));
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
    assert_eq!(marks(&s), Some((true, 2)), "the pasted marks go into the marks layer, which stays locked");
    run(&mut s, json!({"artboard": 1, "size": 30}));
    assert_eq!(marks(&s), Some((true, 2)), "marking the pasted artboard replaces the pasted copy");
}

#[test]
fn marks_copied_from_an_unnamed_marks_layer_paste_back_into_it() {
    let mut s = session();
    let r = run(&mut s, json!({}));
    let layer = NodeId(r["layer"].as_u64().unwrap());
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(layer).unwrap().name = None;
    s.execute("artboard.copy", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let marks = |s: &Session| s.doc().unwrap().doc.node(layer).map(|l| (l.locked, l.children().map_or(0, |k| k.len())));
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
    assert_eq!(marks(&s), Some((true, 2)), "the pasted marks go into the unnamed marks layer, which stays locked");
}

#[test]
fn marks_pasted_into_another_document_go_into_its_marks_layer_not_a_layer_of_the_same_name() {
    let mut s = session();
    run(&mut s, json!({}));
    s.execute("artboard.copy", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let r = run(&mut s, json!({}));
    let layer = NodeId(r["layer"].as_u64().unwrap());
    let plain = NodeId(s.execute("layer.new", &json!({"name": LAYER_NAME})).unwrap()["id"].as_u64().unwrap());
    s.execute("edit.paste", &json!({})).unwrap();
    let kids = |s: &Session, l: NodeId| s.doc().unwrap().doc.node(l).map(|l| (l.locked, l.children().map_or(0, |k| k.len())));
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
    assert_eq!(kids(&s, layer), Some((true, 2)), "the pasted marks go into the locked marks layer");
    assert_eq!(kids(&s, plain), Some((false, 0)), "the ordinary layer of the same name stays empty");
}

#[test]
fn marks_pasted_without_a_marks_layer_make_one_and_skip_a_layer_of_the_same_name() {
    for props in [json!({}), json!({"visible": false}), json!({"locked": true})] {
        let mut s = session();
        run(&mut s, json!({}));
        s.execute("artboard.copy", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let plain = s.execute("layer.new", &json!({"name": LAYER_NAME})).unwrap()["id"].clone();
        let mut set = props.clone();
        set["id"] = plain.clone();
        s.execute("layer.setProps", &set).unwrap();
        let plain = NodeId(plain.as_u64().unwrap());
        s.execute("edit.paste", &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.artboards.len(), 2, "{props}");
        assert_eq!(doc.node(plain).and_then(|l| l.children().map(|k| k.len())), Some(0), "the ordinary layer stays empty: {props}");
        let made: Vec<_> = doc.layers.iter().filter(|l| l.id != plain && l.name.as_deref() == Some(LAYER_NAME)).collect();
        assert_eq!(made.len(), 1, "a marks layer is made: {props}");
        assert_eq!(made[0].children().map_or(0, |k| k.len()), 1, "the pasted marks go into it: {props}");
        let made = made[0].id.0;
        let r = run(&mut s, json!({"artboard": 1, "size": 30}));
        assert_eq!(r["layer"], json!(made), "the command uses the made layer: {props}");
    }
}

#[test]
fn marks_and_art_from_a_layer_of_the_same_name_paste_into_separate_layers() {
    let mut s = session();
    let r = run(&mut s, json!({}));
    s.execute("layer.setProps", &json!({"id": r["layer"], "name": "Renamed Marks"})).unwrap();
    s.execute("layer.new", &json!({"name": LAYER_NAME})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
    s.execute("artboard.copy", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    for paste in 1..=2 {
        s.execute("edit.paste", &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let marks = super::layer_id(doc).expect("a marks layer is made");
        let named: Vec<_> = doc.layers.iter().filter(|l| l.name.as_deref() == Some(LAYER_NAME)).collect();
        assert_eq!(named.len(), 2, "the marks layer and the ordinary layer are separate: paste {paste}");
        for l in named {
            let items = l.children().unwrap().len();
            assert_eq!(items, paste, "each paste adds one item to each layer: paste {paste}, marks {}", l.id == marks);
        }
        let ordinary = doc.layers.iter().find(|l| l.name.as_deref() == Some(LAYER_NAME) && l.id != marks).unwrap();
        assert_eq!(ordinary.children().unwrap().len(), paste, "the ordinary layer holds one rectangle per paste: paste {paste}");
        assert!(
            ordinary.children().unwrap().iter().all(|k| k.children().is_none()),
            "only the rectangle goes into the ordinary layer: paste {paste}"
        );
    }
}

#[test]
fn art_pasted_again_skips_a_marks_layer_above_its_ordinary_layer() {
    let mut s = session();
    run(&mut s, json!({}));
    s.execute("layer.new", &json!({"name": LAYER_NAME})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
    s.execute("artboard.copy", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let ordinary = NodeId(s.execute("layer.new", &json!({"name": LAYER_NAME})).unwrap()["id"].as_u64().unwrap());
    for paste in 1..=2 {
        s.execute("edit.paste", &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let marks = super::layer_id(doc).expect("a marks layer is made");
        assert_ne!(marks, ordinary);
        let kids = |l: NodeId| doc.node(l).unwrap().children().unwrap().iter().map(|k| k.children().is_none()).collect::<Vec<_>>();
        assert_eq!(kids(ordinary), vec![true; paste], "the rectangles go into the ordinary layer: paste {paste}");
        assert_eq!(kids(marks), vec![false; paste], "only marks go into the marks layer: paste {paste}");
    }
}

#[test]
fn marks_lying_off_an_artboard_go_with_its_copy_made_by_moving_it() {
    let mut s = session();
    let r = run(&mut s, json!({"positions": ["right"], "inset": -200}));
    let b = bounds(&node(&s, r["ids"][0].as_u64().unwrap()));
    assert!(b.x0 >= 600.0, "the marks lie wholly off the artboard: {b:?}");
    let p = json!({"index": 0, "dy": 500, "copy": true, "moveArt": true, "lockedAndHidden": true});
    s.execute("artboard.move", &p).unwrap();
    let kids = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
    assert_eq!(kids(&s), 2, "the copy carries a copy of the marks");
    run(&mut s, json!({"artboard": 1, "positions": ["right"], "inset": -200, "size": 30}));
    assert_eq!(kids(&s), 2, "marking the copy replaces the copied marks");
}

#[test]
fn other_art_copied_with_an_artboard_does_not_paste_into_a_locked_layer() {
    let mut s = session();
    run(&mut s, json!({}));
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
    let other = s.doc().unwrap().doc.layers[1].id.0;
    s.execute("artboard.copy", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    s.execute("layer.setProps", &json!({"id": other, "locked": true})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("edit.paste", &json!({})).unwrap_err().to_string();
    assert!(err.contains("locked or hidden"), "{err}");
    assert!(s.doc().unwrap().doc == before, "nothing is pasted");
}

#[test]
fn marks_pasted_after_their_layer_was_deleted_are_found_again() {
    let mut s = session();
    let r = run(&mut s, json!({}));
    s.execute("layer.setProps", &json!({"id": r["layer"], "locked": false})).unwrap();
    s.execute("artboard.copy", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    s.execute("layer.delete", &json!({"ids": [r["layer"]]})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
    run(&mut s, json!({"artboard": 1, "size": 30}));
    let doc = &s.doc().unwrap().doc;
    let layers: Vec<_> = doc.layers.iter().filter(|l| l.name.as_deref() == Some(LAYER_NAME)).collect();
    assert_eq!(layers.len(), 1, "one marks layer");
    assert_eq!(layers[0].children().unwrap().len(), 1, "marking the pasted artboard replaces the pasted copy");
}

#[test]
fn another_artboards_marks_lying_on_a_copied_artboard_stay_with_their_own() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let r = run(&mut s, json!({"positions": ["right"], "inset": -200}));
    let g = node(&s, r["ids"][0].as_u64().unwrap());
    let b = bounds(&g);
    assert!(b.x0 >= 700.0 && b.x1 <= 1300.0, "the marks lie wholly on the second artboard: {b:?}");
    let kids = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    s.execute("artboard.duplicate", &json!({"index": 1, "art": true, "lockedAndHidden": true})).unwrap();
    assert_eq!(kids(&s), 1, "duplicating the second artboard leaves the first one's marks out");
    s.execute("layer.setProps", &json!({"id": r["layer"], "locked": false})).unwrap();
    let copied = s.execute("artboard.copy", &json!({"index": 1, "art": true, "lockedAndHidden": true})).unwrap();
    assert_eq!(copied["copied"], json!(0), "copying the second artboard leaves the first one's marks out");
    let again = run(&mut s, json!({"positions": ["right"], "inset": -200}));
    assert_eq!(again["changed"], json!(false));
}

#[test]
fn duplicating_overlapping_artboards_copies_marks_lying_on_both_once() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 600, "height": 400})).unwrap();
    run(&mut s, json!({"artboard": 1, "positions": ["left"]}));
    s.execute("artboard.duplicate", &json!({"indices": [0, 1], "art": true, "lockedAndHidden": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2, "the second artboard's copy carries its marks");
    let copy = run(&mut s, json!({"artboard": 3, "positions": ["left"], "size": 30}));
    assert_eq!(copy["changed"], json!(true));
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2, "marking that copy replaces the copied marks");
}

#[test]
fn marks_lying_on_another_copied_artboard_go_with_their_own_artboards_copy() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let p = json!({"positions": ["right"], "inset": -200});
    run(&mut s, p.clone());
    s.execute("artboard.duplicate", &json!({"indices": [0, 1], "art": true, "lockedAndHidden": true})).unwrap();
    let kids = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    assert_eq!(kids(&s), 2, "the first artboard's copy carries its marks");
    run(&mut s, json!({"artboard": 2, "positions": ["right"], "inset": -200, "size": 30}));
    assert_eq!(kids(&s), 2, "marking the first artboard's copy replaces the copied marks");
    assert_eq!(run(&mut s, p)["changed"], json!(false), "the first artboard's marks are unchanged");
}

/// `target` (`index` or `indices`) with the parameters each artboard copy command takes: an
/// Alt-drag for `artboard.move`, and the artboards' art for the others.
fn copy_params(command: &str, target: Value) -> Value {
    let mut p = match command {
        "artboard.move" => json!({"moveArt": true, "copy": true, "dy": 500, "lockedAndHidden": true}),
        _ => json!({"art": true, "lockedAndHidden": true}),
    };
    if let (Some(p), Some(t)) = (p.as_object_mut(), target.as_object()) {
        p.extend(t.clone());
    }
    p
}

#[test]
fn overlapping_artboard_copies_keep_one_marks_group_per_owner() {
    for command in ["artboard.duplicate", "artboard.move", "artboard.copy"] {
        let mut s = session();
        s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 600, "height": 400})).unwrap();
        let first = run(&mut s, json!({"artboard": 0, "positions": ["right"]}));
        let second = run(&mut s, json!({"artboard": 1, "positions": ["left"]}));
        let before = s.doc().unwrap().doc.clone();
        let originals = [node(&s, first["ids"][0].as_u64().unwrap()), node(&s, second["ids"][0].as_u64().unwrap())];
        let p = copy_params(command, json!({"indices": [0, 1]}));
        s.execute(command, &p).unwrap();
        if command == "artboard.copy" {
            s.execute("edit.paste", &json!({})).unwrap();
        }
        let d = &s.doc().unwrap().doc;
        let groups = d.layers[0].children().unwrap();
        assert_eq!(groups.len(), 4, "{command}");
        for (source, original) in originals.iter().enumerate() {
            assert!(d.node(original.id).unwrap() == original, "{command}");
            let copied_board = &d.artboards[source + 2];
            let copies: Vec<_> = groups.iter().filter(|g| super::owner(g) == Some(copied_board.id)).collect();
            assert_eq!(copies.len(), 1, "{command}: owner {source}");
            let offset = copied_board.rect.origin() - d.artboards[source].rect.origin();
            assert_eq!(bounds(copies[0]), bounds(original) + offset, "{command}: owner {source}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc == before, "{command}: one undo restores both artboards and marks");
    }
}

#[test]
fn off_board_marks_follow_artboard_copies_and_cuts_by_owner() {
    for command in ["artboard.duplicate", "artboard.move", "artboard.copy", "artboard.cut"] {
        let mut s = session();
        s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
        let r = run(&mut s, json!({"artboard": 0, "positions": ["top"], "inset": -200}));
        let original = node(&s, r["ids"][0].as_u64().unwrap());
        let other = run(&mut s, json!({"artboard": 1, "positions": ["left"], "inset": -200}));
        let foreign = node(&s, other["ids"][0].as_u64().unwrap());
        assert!(bounds(&original).y1 < 0.0);
        assert!(s.doc().unwrap().doc.artboards[0].rect.contains_rect(bounds(&foreign)));
        let before = s.doc().unwrap().doc.clone();
        let p = copy_params(command, json!({"index": 0}));
        let reply = s.execute(command, &p).unwrap();
        if command == "artboard.cut" {
            assert_eq!(reply["copied"], json!(1));
            assert!(s.doc().unwrap().doc.node(original.id).is_none());
        }
        if matches!(command, "artboard.copy" | "artboard.cut") {
            s.execute("edit.paste", &json!({})).unwrap();
        }
        let d = &s.doc().unwrap().doc;
        let copied_board = d.artboards.last().unwrap();
        let copies: Vec<_> = d.layers[0].children().unwrap().iter().filter(|g| super::owner(g) == Some(copied_board.id)).collect();
        assert_eq!(copies.len(), 1, "{command}");
        assert!(d.node(foreign.id).unwrap() == &foreign, "{command}: another artboard's marks stay unchanged");
        let offset = copied_board.rect.origin() - before.artboards[0].rect.origin();
        assert_eq!(bounds(copies[0]), bounds(&original) + offset, "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        if command == "artboard.cut" {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        assert!(s.doc().unwrap().doc == before, "{command}");
    }
}

#[test]
fn moving_an_artboard_uses_marks_ownership_instead_of_containment() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let outside = run(&mut s, json!({"artboard": 0, "positions": ["top"], "inset": -200}));
    let other = run(&mut s, json!({"artboard": 1, "positions": ["left"], "inset": -200}));
    let own = node(&s, outside["ids"][0].as_u64().unwrap());
    let foreign = node(&s, other["ids"][0].as_u64().unwrap());
    assert!(bounds(&own).y1 < 0.0);
    assert!(s.doc().unwrap().doc.artboards[0].rect.contains_rect(bounds(&foreign)));
    let before = s.doc().unwrap().doc.clone();
    for (move_art, all) in [(false, true), (true, false)] {
        s.execute("artboard.move", &json!({"index": 0, "dy": 500, "moveArt": move_art, "lockedAndHidden": all})).unwrap();
        assert!(node(&s, own.id.0) == own);
        assert!(node(&s, foreign.id.0) == foreign);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc == before);
    }
    s.execute("artboard.move", &json!({"index": 0, "dy": 500, "moveArt": true, "lockedAndHidden": true})).unwrap();
    let start = bounds(&own);
    let moved = bounds(&node(&s, own.id.0));
    let expected = (start.x0, start.y0 + 500.0, start.x1, start.y1 + 500.0);
    assert_eq!((moved.x0, moved.y0, moved.x1, moved.y1), expected, "the marks move 500 pt down with their artboard");
    let board = s.doc().unwrap().doc.artboards[0].rect;
    assert_eq!(board.y0, before.artboards[0].rect.y0 + 500.0, "the artboard itself moved");
    assert!(moved.y1 < board.y0, "the top marks stay above their moved artboard");
    assert!(node(&s, foreign.id.0) == foreign);
    assert_eq!(super::owner(&node(&s, own.id.0)), super::owner(&own));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc == before);
}

#[test]
fn marks_lying_on_another_artboard_go_with_their_own_artboards_copy_alone() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let p = json!({"positions": ["right"], "inset": -200});
    run(&mut s, p.clone());
    let kids = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    s.execute("artboard.duplicate", &json!({"index": 0, "art": true})).unwrap();
    assert_eq!(kids(&s), 1, "the locked marks stay without lockedAndHidden");
    s.execute("artboard.duplicate", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    assert_eq!(kids(&s), 2, "the first artboard's copy carries its marks lying on the second artboard");
    run(&mut s, json!({"artboard": 3, "positions": ["right"], "inset": -200, "size": 30}));
    assert_eq!(kids(&s), 2, "marking the copy replaces the copied marks");
    assert_eq!(run(&mut s, p)["changed"], json!(false), "the first artboard's marks are unchanged");
}

#[test]
fn a_marks_group_moved_off_the_marks_layer_is_copied_like_other_art() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let r = run(&mut s, json!({"positions": ["right"], "inset": -200}));
    s.execute("layer.setProps", &json!({"id": r["layer"], "locked": false})).unwrap();
    let other = s.doc().unwrap().doc.layers[1].id.0;
    s.execute("layer.move", &json!({"ids": [r["ids"][0]], "target": other})).unwrap();
    let kids = |s: &Session| s.doc().unwrap().doc.layers[1].children().unwrap().len();
    let before = kids(&s);
    s.execute("artboard.duplicate", &json!({"index": 1, "art": true, "lockedAndHidden": true})).unwrap();
    assert_eq!(kids(&s), before + 1, "the duplicate carries a copy of the moved group");
}

#[test]
fn marks_of_a_deleted_artboard_are_copied_like_other_art() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    run(&mut s, json!({"positions": ["right"], "inset": -200}));
    s.execute("artboard.delete", &json!({"indices": [0]})).unwrap();
    s.execute("artboard.duplicate", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2, "the duplicate carries a copy of the marks");
}

#[test]
fn marks_copied_with_a_duplicated_artboard_stay_with_the_copy_after_a_resize() {
    let mut s = session();
    run(&mut s, json!({}));
    s.execute("artboard.duplicate", &json!({"index": 0, "art": true, "lockedAndHidden": true})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "width": 500})).unwrap();
    let kids = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    let source = run(&mut s, json!({}));
    assert_eq!(source["changed"], json!(false), "the copy's marks are not the source's");
    assert_eq!(kids(&s), 2);
    run(&mut s, json!({"artboard": 1}));
    assert_eq!(kids(&s), 2, "marking the resized duplicate replaces the copy");
}

#[test]
fn shrinking_an_artboard_keeps_its_marks_when_a_new_artboard_covers_more_of_the_stored_rectangle() {
    let mut s = session();
    let original = run(&mut s, json!({}));
    let id = original["ids"][0].as_u64().unwrap();
    let before = node(&s, id);
    s.execute("artboard.setProps", &json!({"index": 0, "width": 100})).unwrap();
    s.execute("artboard.new", &json!({"x": 120, "y": 0, "width": 480, "height": 400})).unwrap();
    run(&mut s, json!({"artboard": 1}));
    assert!(s.doc().unwrap().doc.node(NodeId(id)).is_some(), "marking the new artboard keeps the original group");
    assert!(node(&s, id) == before, "the original group's art and metadata stay unchanged");
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
    run(&mut s, json!({"artboard": 0}));
    assert!(s.doc().unwrap().doc.node(NodeId(id)).is_none(), "marking the resized source replaces its old group");
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
}

#[test]
fn marks_that_reach_onto_the_next_artboard_stay_with_their_own() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 620, "y": 0, "width": 600, "height": 400})).unwrap();
    let r = run(&mut s, json!({"allArtboards": true, "positions": ["right"], "inset": -60}));
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    for id in ids {
        assert!(s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).is_some(), "group {id} is kept");
    }
    let again = run(&mut s, json!({"allArtboards": true, "positions": ["right"], "inset": -60}));
    assert_eq!(again["changed"], json!(false));
}

#[test]
fn bad_params_are_refused_and_leave_the_document_unchanged() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Process", "color": "#22cc11"})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);
    for bad in [
        json!({"positions": ["middle"]}),
        json!({"positions": ["top", "top"]}),
        json!({"positions": "top"}),
        json!({"positions": [1]}),
        json!({"size": 2}),
        json!({"size": "36"}),
        json!({"weight": 0}),
        json!({"inset": 5000}),
        json!({"textSize": 100}),
        json!({"textPlace": "middle"}),
        json!({"textAlign": 1}),
        json!({"ink": "Nope"}),
        json!({"ink": "Process"}),
        json!({"ink": 3}),
        json!({"inks": "yes"}),
        json!({"info": 1}),
        json!({"time": "today", "info": true}),
        json!({"artboard": 5}),
        json!({"artboard": -1}),
        json!({"artboard": 0, "allArtboards": true}),
        json!({"positions": null}),
        json!({"artboard": null}),
        json!({"size": null}),
        json!({"positions": [], "inks": false, "info": false}),
        json!({"positions": [], "inks": true}),
    ] {
        assert!(s.execute(COMMAND, &bad).is_err(), "{bad}");
    }
    assert!(s.doc().unwrap().doc == before);
    assert_eq!(undo_len(&s), undo);
    // An ink line with no spot inks draws the targets and no line.
    let r = run(&mut s, json!({"inks": true}));
    assert_eq!(r["inks"], json!([]));
    assert!(lines(&node(&s, r["ids"][0].as_u64().unwrap())).is_empty());
}

#[test]
fn marks_of_a_deleted_artboard_belong_to_no_artboard_that_later_takes_its_id() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let r = run(&mut s, json!({"artboard": 1, "positions": ["right"]}));
    let gone = s.doc().unwrap().doc.artboards[1].id;
    s.execute("artboard.delete", &json!({"indices": [1]})).unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).is_some(), "the marks stay as art");
    // A reopened file does not remember the deleted id, so a new artboard can take it.
    assert!(!super::managed_owners(&s.doc().unwrap().doc).values().any(|o| *o == gone), "no marks group names the deleted artboard");
}

#[test]
fn marks_moved_off_the_marks_layer_forget_their_deleted_artboard() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let r = run(&mut s, json!({"artboard": 1, "positions": ["right"]}));
    s.execute("layer.setProps", &json!({"id": r["layer"], "locked": false})).unwrap();
    let other = s.doc().unwrap().doc.layers[1].id.0;
    s.execute("layer.move", &json!({"ids": [r["ids"][0]], "target": other})).unwrap();
    s.execute("artboard.delete", &json!({"indices": [1]})).unwrap();
    assert_eq!(super::owner(&node(&s, r["ids"][0].as_u64().unwrap())), None);
}

#[test]
fn moving_an_artboard_leaves_its_marks_lying_on_another_locked_artboard() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let r = run(&mut s, json!({"artboard": 0, "positions": ["right"], "inset": -200}));
    let own = node(&s, r["ids"][0].as_u64().unwrap());
    s.execute("layer.setProps", &json!({"id": r["layer"], "locked": false})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    s.execute("artboard.move", &json!({"index": 0, "dy": 500, "moveArt": true, "lockedAndHidden": false})).unwrap();
    assert!(node(&s, own.id.0) == own, "Move Artboard leaves them on the locked artboard");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "y": 500, "moveArt": true, "lockedAndHidden": false})).unwrap();
    assert!(node(&s, own.id.0) == own, "a new position leaves them on the locked artboard");
}

#[test]
fn an_artboard_scaled_in_the_same_call_leaves_a_moving_artboards_marks_to_it() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let r = run(&mut s, json!({"artboard": 0, "positions": ["right"], "inset": -200}));
    let start = bounds(&node(&s, r["ids"][0].as_u64().unwrap()));
    let edits = json!([{"index": 1, "width": 1200}, {"index": 0, "y": 500}]);
    s.execute("artboard.setProps", &json!({"artboards": edits, "scaleArt": true, "moveArt": true, "lockedAndHidden": true})).unwrap();
    let moved = bounds(&node(&s, r["ids"][0].as_u64().unwrap()));
    assert_eq!((moved.x0, moved.y0, moved.width()), (start.x0, start.y0 + 500.0, start.width()), "the marks move with their own artboard, unscaled");
}

#[test]
fn marks_on_an_artboard_unlocked_in_the_same_call_stay_when_their_own_artboard_moves() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let r = run(&mut s, json!({"artboard": 0, "positions": ["right"], "inset": -200}));
    let own = node(&s, r["ids"][0].as_u64().unwrap());
    s.execute("layer.setProps", &json!({"id": r["layer"], "locked": false})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    let edits = json!([{"index": 0, "y": 500}, {"index": 1, "locked": false, "y": 500}]);
    s.execute("artboard.setProps", &json!({"artboards": edits, "moveArt": true, "lockedAndHidden": false})).unwrap();
    assert!(node(&s, own.id.0) == own, "the marks lay on a locked artboard when the call began");
    s.execute("edit.undo", &json!({})).unwrap();
    let edits = json!([{"index": 0, "y": 500}, {"index": 1, "locked": false, "width": 1200}]);
    s.execute("artboard.setProps", &json!({"artboards": edits, "scaleArt": true, "moveArt": true, "lockedAndHidden": false})).unwrap();
    assert!(node(&s, own.id.0) == own, "the artboard scaled in the same call leaves them too");
}

#[test]
fn a_marks_group_of_a_missing_artboard_goes_with_the_first_listed_artboard() {
    let mut s = session();
    for _ in 0..2 {
        s.execute("artboard.new", &json!({"x": 0, "y": 0, "width": 600, "height": 400})).unwrap();
    }
    let r = run(&mut s, json!({"artboard": 2, "positions": ["top"]}));
    // A file saved before deleting an artboard cleared its marks' tag.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards.remove(2);
    let start = bounds(&node(&s, r["ids"][0].as_u64().unwrap()));
    let edits = json!([{"index": 0, "width": 1200}, {"index": 1, "y": 500}]);
    s.execute("artboard.setProps", &json!({"artboards": edits, "scaleArt": true, "moveArt": true, "lockedAndHidden": true})).unwrap();
    let now = bounds(&node(&s, r["ids"][0].as_u64().unwrap()));
    assert!(close(now.width(), start.width() * 2.0), "it scales with the first artboard listed");
}

#[test]
fn moving_an_artboard_by_its_position_takes_its_own_marks_and_leaves_others() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let own = run(&mut s, json!({"artboard": 0, "positions": ["top"], "inset": -200}))["ids"][0].as_u64().unwrap();
    let foreign = run(&mut s, json!({"artboard": 1, "positions": ["left"], "inset": -200}))["ids"][0].as_u64().unwrap();
    let (own, foreign) = (node(&s, own), node(&s, foreign));
    s.execute("artboard.setProps", &json!({"index": 0, "y": 500, "moveArt": true, "lockedAndHidden": true})).unwrap();
    let start = bounds(&own);
    let moved = bounds(&node(&s, own.id.0));
    assert_eq!((moved.x0, moved.y0), (start.x0, start.y0 + 500.0), "the marks lying above the artboard move with it");
    assert!(node(&s, foreign.id.0) == foreign, "another artboard's marks lying on it stay");
}

#[test]
fn marks_drawn_on_the_active_artboard_record_it_for_a_replay() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 600, "height": 400})).unwrap();
    let second = s.doc().unwrap().doc.artboards[1].id;
    s.doc_mut().unwrap().active_artboard = Some(second);
    let start = s.journal.len();
    run(&mut s, json!({"positions": ["right"]}));
    let (cmd, recorded) = s.journal.last().unwrap().clone();
    assert_eq!(cmd, COMMAND);
    assert_eq!(recorded["activeArtboard"], json!(1), "the journal names the artboard the marks went on");
    // A replay on another active artboard marks the recorded one.
    let first = s.doc().unwrap().doc.artboards[0].id;
    s.doc_mut().unwrap().active_artboard = Some(first);
    let replayed = run(&mut s, recorded);
    assert_eq!(replayed["changed"], json!(false), "the second artboard's marks are drawn again the same");
    // A recorded action leaves it out and marks the artboard active when it plays.
    let action = s.journal_for_action(start);
    assert_eq!(action.len(), 2, "the action holds the first run and the replay");
    assert!(action.iter().all(|(_, p)| p.get("activeArtboard").is_none()));
}
