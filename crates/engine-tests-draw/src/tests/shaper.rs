use crate::*;
use craft_geom::{Point, Shape as _};
use serde_json::{Value, json};
use vectorcraft_doc::shaper::{EdgeEdit, FILL_PREFIX, FaceEdit, FaceSelector, SOURCES, STROKE_PREFIX};
use vectorcraft_doc::{LiveShape, Node};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    s
}
fn rectangle(s: &mut Session, x: f64, fill: &str) -> NodeId {
    s.execute("paint.setFill", &json!({"color": fill, "ids": []})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x":x,"y":0,"width":100,"height":100})).unwrap()["id"].as_u64().unwrap();
    NodeId(id)
}
fn scribble(s: &mut Session, pts: &[[f64; 2]]) -> NodeId {
    NodeId(s.execute("shaper.scribble", &json!({"points":pts})).unwrap()["id"].as_u64().unwrap())
}
fn node(s: &Session, id: NodeId) -> &Node {
    s.doc().unwrap().doc.node(id).unwrap()
}
fn fill(s: &Session, id: NodeId, x: f64, y: f64) -> Option<String> {
    fill_node(s, id, x, y).map(|n| n.appearance.fill_paint().label())
}
fn fill_node(s: &Session, id: NodeId, x: f64, y: f64) -> Option<&Node> {
    node(s, id)
        .children()
        .unwrap()
        .iter()
        .filter(|n| n.name.as_deref() != Some(SOURCES))
        .rev()
        .find(|n| {
            n.name.as_deref().is_some_and(|n| n.starts_with(FILL_PREFIX))
                && n.path_data().is_some_and(|p| p.to_bezpath().winding(Point::new(x, y)) != 0)
        })
        .map(|n| n.as_ref())
}
fn stroke(s: &Session, id: NodeId, x: f64, y: f64) -> bool {
    node(s, id).children().unwrap().iter().filter(|n| n.name.as_deref() != Some(SOURCES)).any(|n| {
        n.name.as_deref().is_some_and(|n| n.starts_with(STROKE_PREFIX))
            && !n.appearance.stroke_paint().is_none()
            && n.path_data().and_then(|p| p.nearest(Point::new(x, y))).is_some_and(|(_, _, _, _, d)| d < 0.1)
    })
}

/// An invalid explicit Shaper target must never silently change which shapes get edited.
#[test]
fn shaper_scribble_rejects_malformed_explicit_targets() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    let untouched = s.doc().unwrap().doc.layers.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for ids in [json!([a.0, "bad"]), json!([a.0, 999999]), json!({"id": a.0}), json!("bad")] {
        let err = s.execute("shaper.scribble", &json!({"points": [[25, 20], [35, 30]], "ids": ids}));
        assert!(err.is_err(), "malformed targets were accepted");
        assert_eq!(s.doc().unwrap().doc.layers, untouched);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    }
    s.execute("shaper.scribble", &json!({"points": [[25, 20], [35, 30]], "ids": [a.0]})).unwrap();
}

#[test]
fn shaper_merges_with_origin_color_keeps_live_originals_and_undoes_once() {
    for reverse in [false, true] {
        let mut s = session();
        let a = rectangle(&mut s, 0.0, "#ff0000");
        let b = rectangle(&mut s, 50.0, "#0000ff");
        let originals = [node(&s, a).clone(), node(&s, b).clone()];
        let undo = s.doc().unwrap().history.undo.len();
        let mut pts = vec![[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0], [75.0, 80.0], [125.0, 85.0]];
        if reverse {
            pts.reverse();
        }
        let g = scribble(&mut s, &pts);
        let color = if reverse { "#0000ff" } else { "#ff0000" };
        for x in [25.0, 75.0, 125.0] {
            assert_eq!(fill(&s, g, x, 50.0).as_deref(), Some(color));
        }
        for n in &originals {
            assert_eq!(node(&s, n.id), n);
        }
        assert_eq!(node(&s, g).children().unwrap()[0].name.as_deref(), Some(SOURCES));
        assert!(!stroke(&s, g, 50.0, 50.0));
        assert!(stroke(&s, g, 0.0, 50.0));
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(g).is_none());
        for n in &originals {
            assert_eq!(node(&s, n.id), n);
        }
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(fill(&s, g, 75.0, 50.0).as_deref(), Some(color));
    }
}

/// The row that holds a Shaper Group's original shapes stays in the group: a row drag, Collect in New Layer and
/// Merge Selected refuse it, and the Layers panel does not offer the last two. A copy of it can go elsewhere, and
/// so can a shape in it.
#[test]
fn a_shaper_groups_sources_group_stays_in_the_group() {
    let mut s = session();
    for x in [0.0, 50.0] {
        rectangle(&mut s, x, "#ff0000");
    }
    let layer = s.doc().unwrap().doc.layers[0].id;
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 20.0]]);
    let held = node(&s, g).children().unwrap()[0].clone();
    let first = held.children().unwrap()[0].id;
    let before = s.doc().unwrap().doc.clone();
    assert!(s.execute("layer.collectInNew", &json!({"ids": [held.id.0]})).is_err());
    assert!(s.execute("layer.move", &json!({"ids": [held.id.0], "target": layer.0})).is_err());
    assert!(s.execute("layer.merge", &json!({"ids": [held.id.0, layer.0]})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert!(!crate::cmd::rows_taken(&s.doc().unwrap().doc, &[held.id, layer]).merge);
    assert!(crate::cmd::rows_taken(&s.doc().unwrap().doc, &[first, layer]).merge);
    assert!(!crate::cmd::can_collect_in_new(s.doc().unwrap(), &[held.id]));
    assert!(crate::cmd::can_collect_in_new(s.doc().unwrap(), &[first]));
    s.execute("layer.move", &json!({"ids": [held.id.0], "target": layer.0, "copy": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(held.id), Some(g));
}

/// The row that holds a Shaper Group's original shapes stays below the group's other rows: Reverse Order leaves it
/// out, a row put below it goes just above it, and `node.move` does not move it. The group keeps its drawn parts.
#[test]
fn a_shaper_groups_sources_group_stays_at_the_bottom_of_the_group() {
    let mut s = session();
    for x in [0.0, 50.0] {
        rectangle(&mut s, x, "#ff0000");
    }
    let layer = s.doc().unwrap().doc.layers[0].id;
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 20.0]]);
    let rows = |s: &Session| node(s, g).children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
    let before = rows(&s);
    let &[held, first, ..] = before.as_slice() else { panic!("the sources group and drawn parts, not {before:?}") };
    assert_eq!(node(&s, held).name.as_deref(), Some(SOURCES));

    let doc = s.doc().unwrap().doc.clone();
    assert!(!crate::cmd::rows_taken(&doc, &[held, first]).reverse);
    assert!(s.execute("layer.reverse", &json!({"ids": [held.0, first.0]})).is_err());
    for (parent, index) in [(layer, 0), (g, 1)] {
        assert!(s.execute("node.move", &json!({"id": held.0, "parent": parent.0, "index": index})).is_err());
    }
    assert_eq!(s.doc().unwrap().doc, doc);

    let steps = s.doc().unwrap().history.undo.len();
    for (command, params) in [
        ("layer.move", json!({"ids": [first.0], "target": held.0, "place": "below"})),
        ("node.move", json!({"id": first.0, "parent": g.0, "index": 0})),
    ] {
        s.execute(command, &params).unwrap();
        assert_eq!(rows(&s), before, "{command}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{command}");
    }
}

/// Collect in New Layer refuses a Shaper Group's last visible original shape while a hidden one stays, as the group
/// can't be drawn from hidden shapes. The Layers panel does not offer it there, and does for the hidden shape.
#[test]
fn collect_in_new_layer_is_not_offered_for_the_last_visible_original_shape() {
    let mut s = session();
    for x in [0.0, 50.0] {
        rectangle(&mut s, x, "#ff0000");
    }
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 20.0]]);
    let shapes: Vec<NodeId> = node(&s, g).children().unwrap()[0].children().unwrap().iter().map(|c| c.id).collect();
    let [hidden, shown] = shapes[..] else { panic!("two original shapes") };
    s.execute("layer.setProps", &json!({"ids": [hidden.0], "visible": false})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    assert!(!crate::cmd::can_collect_in_new(s.doc().unwrap(), &[shown]));
    assert!(s.execute("layer.collectInNew", &json!({"ids": [shown.0]})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);

    assert!(crate::cmd::can_collect_in_new(s.doc().unwrap(), &[hidden]));
    s.execute("layer.collectInNew", &json!({"ids": [hidden.0]})).unwrap();
}

#[test]
fn shaper_interior_punch_removes_the_whole_visible_front_face() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    let b = rectangle(&mut s, 50.0, "#0000ff");
    let originals = [node(&s, a).clone(), node(&s, b).clone()];
    let g = scribble(&mut s, &[[65.0, 20.0], [85.0, 40.0], [65.0, 60.0], [85.0, 80.0]]);
    assert_eq!(fill(&s, g, 75.0, 50.0), None);
    assert_eq!(fill(&s, g, 25.0, 50.0).as_deref(), Some("#ff0000"));
    assert_eq!(fill(&s, g, 125.0, 50.0), None);
    assert!(stroke(&s, g, 50.0, 50.0) && stroke(&s, g, 150.0, 50.0));
    for n in &originals {
        assert_eq!(node(&s, n.id), n);
    }
}

#[test]
fn shaper_scribble_merges_a_face_narrower_than_its_sampling_step() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#0000ff");
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": []})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 49.8, "y": 10, "width": 0.4, "height": 80})).unwrap();
    // Every crossing of the 0.4 pt strip falls between two of the 2 pt samples.
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [75.0, 65.0]]);
    assert_eq!(fill(&s, g, 50.0, 50.0).as_deref(), Some("#0000ff"), "the strip merges into the face around it");
    assert_eq!(fill(&s, g, 25.0, 50.0).as_deref(), Some("#0000ff"));
}

#[test]
fn shaper_exiting_scribble_erases_only_touched_fill_and_boundary_strokes() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[110.0, 20.0], [140.0, 35.0], [110.0, 50.0], [140.0, 65.0], [200.0, 70.0]]);
    assert_eq!(fill(&s, g, 125.0, 50.0), None);
    assert!(!stroke(&s, g, 150.0, 50.0));
    assert_eq!(fill(&s, g, 25.0, 50.0).as_deref(), Some("#ff0000"));
    assert_eq!(fill(&s, g, 75.0, 50.0), None);
    assert!(stroke(&s, g, 0.0, 50.0));
}

#[test]
fn shaper_erases_only_protruding_stroke_pieces_keeps_fill_and_original_line() {
    let mut s = session();
    s.execute("paint.setFill", &json!({"color":"#ffff00"})).unwrap();
    let circle = NodeId(s.execute("shape.ellipse", &json!({"x":100,"y":100,"width":100,"height":100})).unwrap()["id"].as_u64().unwrap());
    let line = NodeId(s.execute("shape.line", &json!({"x1":50,"y1":150,"x2":250,"y2":150})).unwrap()["id"].as_u64().unwrap());
    let original_line = node(&s, line).clone();
    let g = scribble(&mut s, &[[60.0, 140.0], [70.0, 160.0], [80.0, 140.0], [90.0, 160.0]]);
    assert!(!stroke(&s, g, 75.0, 150.0));
    assert!(stroke(&s, g, 150.0, 150.0));
    assert!(stroke(&s, g, 225.0, 150.0));
    assert_eq!(fill(&s, g, 150.0, 130.0).as_deref(), Some("#ffff00"));
    assert_eq!(node(&s, line), &original_line);
    assert!(matches!(node(&s, circle).live_shape(), Some(LiveShape::Ellipse { .. })));
    let g = scribble(&mut s, &[[210.0, 140.0], [220.0, 160.0], [230.0, 140.0], [240.0, 160.0]]);
    assert!(!stroke(&s, g, 225.0, 150.0));
    assert!(stroke(&s, g, 150.0, 150.0));
    assert_eq!(node(&s, line), &original_line);
}

#[test]
fn shaper_scribble_with_a_small_tolerance_erases_a_stroke_it_crosses_between_samples() {
    for (tolerance, from, to) in [(0.1, 140.25, 160.25), (0.01, 50.0123, 250.0123)] {
        let mut s = session();
        s.execute("paint.setFill", &json!({"color":"#ffff00"})).unwrap();
        s.execute("shape.ellipse", &json!({"x":100,"y":100,"width":100,"height":100})).unwrap();
        s.execute("shape.line", &json!({"x1":50,"y1":150,"x2":250,"y2":150})).unwrap();
        // No sample along the stroke lands within `tolerance` of the line at y = 150.
        let v = s.execute("shaper.scribble", &json!({"points": [[60.0, from], [60.0, to]], "tolerance": tolerance})).unwrap();
        assert_eq!(v["strokes"], json!(1), "tolerance {tolerance}: {v}");
        let g = NodeId(v["id"].as_u64().unwrap());
        assert!(!stroke(&s, g, 75.0, 150.0));
        assert!(stroke(&s, g, 150.0, 150.0));
    }
}

/// Export Selection crops a Shaper group to the art it shows, not to its transparent source art.
#[test]
fn shaper_export_selection_crops_to_the_shown_art() {
    let mut s = session();
    s.execute("paint.setFill", &json!({"color":"#ffff00"})).unwrap();
    s.execute("shape.ellipse", &json!({"x":100,"y":100,"width":100,"height":100})).unwrap();
    s.execute("shape.line", &json!({"x1":50,"y1":150,"x2":250,"y2":150})).unwrap();
    scribble(&mut s, &[[60.0, 140.0], [70.0, 160.0], [80.0, 140.0], [90.0, 160.0]]);
    let g = scribble(&mut s, &[[210.0, 140.0], [220.0, 160.0], [230.0, 140.0], [240.0, 160.0]]);
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let v = s.execute("document.exportSelection", &json!({"format": "png"})).unwrap();
    let b = node(&s, g).visual_bounds().unwrap();
    assert!(b.x0 > 90.0 && b.x1 < 210.0, "the trimmed line: {b:?}");
    assert_eq!(v["bounds"], json!([b.x0, b.y0, b.width(), b.height()]), "{v}");
}

/// Fit to Artwork Bounds fits the art a Shaper group shows, not its transparent source art.
#[test]
fn shaper_fit_to_artwork_bounds_fits_the_shown_art() {
    let mut s = session();
    s.execute("paint.setFill", &json!({"color":"#ffff00"})).unwrap();
    s.execute("shape.ellipse", &json!({"x":100,"y":100,"width":100,"height":100})).unwrap();
    s.execute("shape.line", &json!({"x1":50,"y1":150,"x2":250,"y2":150})).unwrap();
    scribble(&mut s, &[[60.0, 140.0], [70.0, 160.0], [80.0, 140.0], [90.0, 160.0]]);
    let g = scribble(&mut s, &[[210.0, 140.0], [220.0, 160.0], [230.0, 140.0], [240.0, 160.0]]);
    s.execute("artboard.fitToArt", &json!({})).unwrap();
    let b = node(&s, g).visual_bounds().unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect, b, "the circle and the trimmed line");
}

#[test]
fn shaper_source_move_resize_native_roundtrip_and_release_preserve_live_art() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    let b = rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    s.execute("object.move", &json!({"dx":20,"dy":10})).unwrap();
    assert_eq!(fill(&s, g, 30.0, 15.0).as_deref(), Some("#ff0000"));
    assert_eq!(node(&s, a).geometric_bounds().unwrap().x0, 20.0);
    s.execute("select.set", &json!({"ids":[a.0]})).unwrap();
    s.execute("object.setBounds", &json!({"width":120.0,"height":110.0,"reference":0})).unwrap();
    assert!(matches!(node(&s, a).live_shape(), Some(LiveShape::Rectangle { .. })));
    let doc = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(back.layers, doc.layers);
    let originals = [node(&s, a).clone(), node(&s, b).clone()];
    s.execute("shaper.release", &json!({"id":g.0})).unwrap();
    assert!(s.doc().unwrap().doc.node(g).is_none());
    for n in &originals {
        assert_eq!(node(&s, n.id), n);
    }
}

#[test]
fn shaper_face_paint_survives_source_edits_and_expand_discards_only_sources() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    s.execute("shaper.select", &json!({"point":[75,50]})).unwrap();
    s.execute("paint.setFill", &json!({"color":"#00ff00"})).unwrap();
    s.execute("object.move", &json!({"dx":5,"dy":0})).unwrap();
    assert_eq!(fill(&s, g, 75.0, 50.0).as_deref(), Some("#00ff00"));
    s.execute("shaper.expand", &json!({"id":g.0})).unwrap();
    assert!(node(&s, g).extras().shaper.is_none());
    assert!(s.doc().unwrap().doc.node(a).is_none());
    assert_eq!(fill(&s, g, 75.0, 50.0).as_deref(), Some("#00ff00"));
}

#[test]
fn mesh_create_refuses_live_shaper_output_until_expanded() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let group = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    let output = |prefix: &str| {
        node(&s, group).children().unwrap().iter().find(|n| n.name.as_deref().is_some_and(|name| name.starts_with(prefix))).unwrap().id
    };
    let face = output(FILL_PREFIX);
    let edge = output(STROKE_PREFIX);
    let plain = rectangle(&mut s, 250.0, "#00ff00");
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let undo = s.doc().unwrap().history.undo.len();

    let attempted = s.execute("object.mesh.create", &json!({"ids": [face.0], "rows": 1, "cols": 1}));
    assert_eq!(s.doc().unwrap().doc, before, "a refused conversion must keep the live appearance");
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(attempted.unwrap_err().to_string().contains("expand the Shaper group first"));

    let result = s.execute("object.mesh.create", &json!({"ids": [face.0, edge.0, plain.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(node(&s, group), before.node(group).unwrap());
    assert_eq!(result["ids"], json!([plain.0]));
    let skipped = result["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 2);
    for id in [face, edge] {
        assert!(skipped.iter().any(|skip| skip["id"] == id.0 && skip["reason"] == result["warning"]));
    }
    assert_eq!(s.doc().unwrap().selection.objects, [plain]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);

    s.execute("shaper.expand", &json!({"id": group.0})).unwrap();
    let result = s.execute("object.mesh.create", &json!({"ids": [face.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(result["ids"], json!([face.0]));
    assert!(matches!(node(&s, face).kind, NodeKind::Mesh(_)));
}

#[test]
fn mesh_create_refuses_grouped_shaper_output_until_expanded() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let shaper = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    let face = node(&s, shaper).children().unwrap().iter().find(|n| n.name.as_deref().is_some_and(|name| name.starts_with(FILL_PREFIX))).unwrap().id;
    s.execute("select.set", &json!({"ids": [face.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(face), Some(group));
    assert_eq!(s.doc().unwrap().doc.parent_of(group), Some(shaper));
    let before = s.doc().unwrap().doc.clone();

    let attempted = s.execute("object.mesh.create", &json!({"ids": [face.0], "rows": 1, "cols": 1}));
    assert!(s.doc().unwrap().doc == before, "grouping must preserve the protection of live output");
    assert!(attempted.unwrap_err().to_string().contains("expand the Shaper group first"));

    s.execute("shaper.expand", &json!({"id": shaper.0})).unwrap();
    let result = s.execute("object.mesh.create", &json!({"ids": [face.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(result["ids"], json!([face.0]));
    assert!(matches!(node(&s, face).kind, NodeKind::Mesh(_)));
}

#[test]
fn mesh_create_skips_shaper_sources_until_released() {
    let mut s = session();
    let source = rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let group = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    let plain = rectangle(&mut s, 250.0, "#00ff00");
    let live = node(&s, group).clone();

    let result = s.execute("object.mesh.create", &json!({"ids": [source.0, plain.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(node(&s, group), &live);
    assert_eq!(result["ids"], json!([plain.0]));
    assert_eq!(result["skipped"][0]["id"], source.0);
    assert_eq!(result["skipped"][0]["reason"], result["warning"]);
    assert!(result["warning"].as_str().unwrap().contains("remove the source from the Shaper group first"));

    s.execute("shaper.releaseSource", &json!({"source": source.0})).unwrap();
    let result = s.execute("object.mesh.create", &json!({"ids": [source.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(result["ids"], json!([source.0]));
    assert!(matches!(node(&s, source).kind, NodeKind::Mesh(_)));
}

/// Send to Back on a Shaper Group's face sends it to the bottom of the shown art: the group's
/// original shapes stay its first child.
#[test]
fn shaper_send_to_back_keeps_the_original_shapes_first() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    s.execute("shaper.select", &json!({"point":[75,50]})).unwrap();
    let face = s.doc().unwrap().selection.objects.clone();
    assert_eq!(face.len(), 1);
    assert_eq!(s.doc().unwrap().doc.parent_of(face[0]), Some(g));
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    let children = node(&s, g).children().unwrap();
    assert_eq!(children[0].name.as_deref(), Some(SOURCES));
    assert_eq!(children[1].id, face[0]);
}

#[test]
fn shaper_double_click_selects_an_original_for_construction_editing() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("shaper", v).unwrap();
    let requests = s.pointer(&PointerEvent::new(PointerKind::DoubleClick, 25.0, 50.0), v).unwrap();
    assert!(requests.iter().any(|r| matches!(r, UiRequest::SwitchTool(tool) if tool == "selection")));
    s.select_tool("selection", v).unwrap();
    assert_eq!(s.tool_id(), "selection");
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(s.doc().unwrap().isolation, Some(node(&s, g).children().unwrap()[0].id));
    assert!(s.doc().unwrap().doc.is_editable(a));
    s.execute("object.move", &json!({"dx":10,"dy":0})).unwrap();
    assert_eq!(fill(&s, g, 15.0, 50.0).as_deref(), Some("#ff0000"));
    s.execute("object.exitIsolation", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![g]);
}

/// With a Shaper Group or one of its faces selected, a Shaper click on an original shape's outline
/// enters Construction mode with that shape selected, even where the outline lies inside a merged
/// face. A click away from every outline still selects a face, and a click on an outline of a group
/// that is not selected selects the group.
#[test]
fn shaper_click_on_an_original_outline_enters_construction_mode() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    let b = rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    let sources = node(&s, g).children().unwrap()[0].id;
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("shaper", v).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
        }
    };
    s.execute("select.none", &json!({})).unwrap();
    click(&mut s, 101.0, 50.0);
    assert_eq!(s.doc().unwrap().selection.objects, vec![g]);
    assert_eq!(s.doc().unwrap().isolation, None);
    // The right side of the back shape runs through the merged face.
    click(&mut s, 101.0, 50.0);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(s.doc().unwrap().isolation, Some(sources));
    s.execute("object.exitIsolation", &json!({})).unwrap();
    // A click inside the face, away from the outlines, selects the face.
    click(&mut s, 75.0, 50.0);
    let face = s.doc().unwrap().selection.objects.clone();
    assert_eq!(face.len(), 1);
    assert_ne!(face, vec![g]);
    assert_eq!(s.doc().unwrap().isolation, None);
    // With the face selected, a click on the front shape's outline picks that shape.
    click(&mut s, 149.0, 50.0);
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
    assert_eq!(s.doc().unwrap().isolation, Some(sources));
    s.execute("object.exitIsolation", &json!({})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    for tolerance in [json!("3"), json!(-1), json!(1e9)] {
        assert!(s.execute("shaper.select", &json!({"point": [101, 50], "tolerance": tolerance})).is_err(), "{tolerance}");
        assert_eq!(s.doc().unwrap().selection.objects, vec![g]);
        assert_eq!(s.doc().unwrap().isolation, None);
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.execute("shaper.select", &json!({"point": [104, 50], "tolerance": 5})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    s.execute("object.exitIsolation", &json!({})).unwrap();
    // A wide tolerance (a zoomed-out view) reaches an outline from well outside the group's bounds.
    s.execute("shaper.select", &json!({"point": [165, 50], "tolerance": 20})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
    assert_eq!(s.doc().unwrap().isolation, Some(sources));
    // A locked or hidden original shape is not picked by its outline.
    for hide in ["object.lock", "object.hide"] {
        s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
        s.execute(hide, &json!({})).unwrap();
        s.execute("object.exitIsolation", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
        s.execute("shaper.select", &json!({"point": [149, 50]})).unwrap();
        assert_ne!(s.doc().unwrap().selection.objects, vec![b], "{hide}");
        assert_eq!(s.doc().unwrap().isolation, None, "{hide}");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    }
}

/// A click on a selected Shaper Group's original outline where another Shaper Group lies above it
/// selects the group above, as a click there did before.
#[test]
fn shaper_outline_click_under_another_group_selects_the_group_above() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let lower = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    let c = rectangle(&mut s, 20.0, "#00ff00");
    let d = rectangle(&mut s, 70.0, "#ffff00");
    let upper = NodeId(
        s.execute("shaper.scribble", &json!({"points": [[45, 20], [95, 35], [50, 50], [145, 65]], "ids": [c.0, d.0]})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("select.set", &json!({"ids": [lower.0]})).unwrap();
    s.execute("shaper.select", &json!({"point": [100, 50]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![upper]);
    assert_eq!(s.doc().unwrap().isolation, None);
}

/// The arrow widget beside a selected Shaper Group switches it to Construction mode and back, with
/// the Shaper tool and with the Selection tool. In Construction mode a Shaper tap selects a source
/// shape, and the mode lasts through undo and redo of an edit made in it.
#[test]
fn shaper_widget_switches_between_face_selection_and_construction_mode() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    let sources = node(&s, g).children().unwrap()[0].id;
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    let widget = |s: &Session| {
        let st = s.doc().unwrap();
        vectorcraft_tools::shaperwidget::ShaperWidget::of(&st.doc, &st.selection, st.isolation, v.zoom).unwrap()
    };
    let click = |s: &mut Session, p: Point| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
    };
    // A click on the widget, as the canvas's selection widgets run it before the tool.
    let widget_click = |s: &mut Session, p: Point| {
        let acts: Vec<_> = s.with_tool_context(v, |cx| vectorcraft_tools::shaperwidget::click(cx, p).into_iter().collect());
        assert!(!acts.is_empty(), "the click is on the widget");
        s.apply_actions(acts).unwrap();
    };
    for tool in ["shaper", "selection"] {
        s.select_tool(tool, v).unwrap();
        s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
        let w = widget(&s);
        assert!(!w.construction);
        widget_click(&mut s, w.at);
        assert_eq!(s.doc().unwrap().isolation, Some(sources), "{tool}");
        assert!(widget(&s).construction);
        if tool == "shaper" {
            click(&mut s, Point::new(25.0, 50.0));
            assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
        } else {
            s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        }
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().isolation, Some(sources), "{tool}: undo");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().isolation, Some(sources), "{tool}: redo");
        assert_eq!(fill(&s, g, 15.0, 50.0).as_deref(), Some("#ff0000"));
        let w = widget(&s);
        assert!(w.construction);
        widget_click(&mut s, w.at);
        assert_eq!(s.doc().unwrap().isolation, None, "{tool}");
        assert_eq!(s.doc().unwrap().selection.objects, vec![g]);
        s.execute("object.move", &json!({"dx": -10, "dy": 0})).unwrap();
    }
}

/// In Construction mode a Shaper tap picks a source shape of the isolated group only, even where
/// another Shaper Group's source shapes lie above it.
#[test]
fn shaper_construction_taps_stay_in_the_isolated_group() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    rectangle(&mut s, 50.0, "#0000ff");
    let lower = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    let c = rectangle(&mut s, 20.0, "#00ff00");
    let d = rectangle(&mut s, 70.0, "#ffff00");
    let upper = NodeId(
        s.execute("shaper.scribble", &json!({"points": [[45, 20], [95, 35], [50, 50], [145, 65]], "ids": [c.0, d.0]})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    assert_ne!(lower, upper);
    let sources = node(&s, lower).children().unwrap()[0].id;
    s.execute("object.isolate", &json!({"id": lower.0})).unwrap();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("shaper", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 25.0, 50.0), v).unwrap();
    }
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(s.doc().unwrap().isolation, Some(sources));
    // Outside the isolated group's source shapes, a tap changes nothing.
    s.execute("shaper.select", &json!({"point": [160, 50], "source": true})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(s.doc().unwrap().isolation, Some(sources));
}

/// `object.isolate` on a Shaper Group whose source group is locked or hidden is refused, and
/// isolation mode stays off.
#[test]
fn shaper_isolate_refuses_a_locked_or_hidden_source_group() {
    for (key, on) in [("locked", true), ("visible", false)] {
        let mut s = session();
        rectangle(&mut s, 0.0, "#ff0000");
        rectangle(&mut s, 50.0, "#0000ff");
        let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
        let sources = node(&s, g).children().unwrap()[0].id;
        s.execute("object.setProps", &json!({"ids": [sources.0], key: on})).unwrap();
        let r = s.execute("object.isolate", &json!({"id": g.0})).map_err(|e| e.to_string());
        assert_eq!(r, Err("invalid parameters for `object.isolate`: the object is hidden or locked".into()), "{key}");
        assert_eq!(s.doc().unwrap().isolation, None, "{key}");
    }
}

/// While an opacity mask or a pattern is edited, its editing layer stays isolated: a Shaper source
/// pick selects the original shape without isolating it, and a scribble, Release and Expand keep the
/// layer isolated. Leaving the mode then ends isolation.
#[test]
fn shaper_keeps_the_mask_and_pattern_editing_layers_isolated() {
    for mode in ["mask", "pattern"] {
        let mut s = session();
        let object = rectangle(&mut s, 300.0, "#000000");
        let layer = if mode == "mask" {
            let m = rectangle(&mut s, 300.0, "#ffffff");
            s.execute("select.set", &json!({"ids": [object.0, m.0]})).unwrap();
            s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
            s.execute("transparency.editOpacityMask", &json!({})).unwrap()["layer"].as_u64().map(NodeId)
        } else {
            s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
            s.doc().unwrap().doc.pattern_edit.as_ref().map(|e| e.layer)
        };
        let isolation = |s: &Session| s.doc().unwrap().isolation;
        assert!(layer.is_some() && isolation(&s) == layer, "{mode}");
        let a = rectangle(&mut s, 0.0, "#ff0000");
        let b = rectangle(&mut s, 50.0, "#0000ff");
        let make = |s: &mut Session| {
            let pts = [[25, 20], [75, 35], [30, 50], [125, 65]];
            NodeId(s.execute("shaper.scribble", &json!({"points": pts, "ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap())
        };
        let g = make(&mut s);
        assert_eq!(s.doc().unwrap().doc.parent_of(g), layer, "{mode}");
        assert_eq!(isolation(&s), layer, "{mode}: scribble");
        let picked = s.execute("shaper.select", &json!({"point": [25, 50], "source": true})).unwrap();
        assert_eq!(picked["id"], json!(a.0), "{mode}");
        assert_eq!(s.doc().unwrap().selection.objects, vec![a], "{mode}");
        assert_eq!(isolation(&s), layer, "{mode}: source pick");
        s.execute("shaper.release", &json!({"id": g.0})).unwrap();
        assert_eq!(isolation(&s), layer, "{mode}: release");
        let g = make(&mut s);
        s.execute("shaper.expand", &json!({"id": g.0})).unwrap();
        assert_eq!(isolation(&s), layer, "{mode}: expand");
        let leave = if mode == "mask" { "transparency.stopEditingOpacityMask" } else { "object.pattern.done" };
        s.execute(leave, &json!({})).unwrap();
        let st = s.doc().unwrap();
        assert!(st.doc.mask_edit.is_none() && st.doc.pattern_edit.is_none() && st.isolation.is_none(), "{mode}");
    }
}

#[test]
fn shaper_lines_keep_free_angles_with_or_without_shift() {
    for shift in [false, true] {
        let mut s = session();
        let v = ViewInfo { smart_guides: false, ..Default::default() };
        s.select_tool("shaper", v).unwrap();
        for (kind, x, y) in [(PointerKind::Down, 30.0, 40.0), (PointerKind::Drag, 130.0, 70.0), (PointerKind::Up, 230.0, 100.0)] {
            s.pointer(&PointerEvent::new(kind, x, y).with_mods(Mods { shift, ..Default::default() }), v).unwrap();
        }
        let n = node(&s, s.doc().unwrap().selection.objects[0]);
        assert!(matches!(n.live_shape(), Some(LiveShape::Line { a, b }) if *a == Point::new(30.0, 40.0) && *b == Point::new(230.0, 100.0)));
    }
}

#[test]
fn shaper_rejects_oversized_or_invalid_gestures_without_changing_art() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    let before = s.doc().unwrap().doc.clone();
    let history = s.doc().unwrap().history.undo.len();
    for params in [json!({"points":vec![[1.0,1.0];4097]}), json!({"points":[[1,1],[2,2]],"tolerance":0}), json!({"points":[[1e100,0]]})] {
        assert!(s.execute("shaper.scribble", &params).is_err());
        assert_eq!(s.doc().unwrap().doc.layers, before.layers);
        assert_eq!(s.doc().unwrap().history.undo.len(), history);
    }
}

#[test]
fn shaper_tool_trims_both_diagonal_ends_and_only_construction_can_pick_them() {
    use vectorcraft_doc::hit::{HitOptions, hit_test};
    let mut s = session();
    s.execute("paint.setFill", &json!({"color":"#ffff00"})).unwrap();
    s.execute("shape.ellipse", &json!({"x":100,"y":100,"width":100,"height":100})).unwrap();
    let rotate = |x: f64, y: f64| {
        let (x, y) = (x - 150.0, y - 150.0);
        Point::new(150.0 + (x + y) / 2.0f64.sqrt(), 150.0 + (y - x) / 2.0f64.sqrt())
    };
    let (a, b) = (rotate(50.0, 150.0), rotate(250.0, 150.0));
    let line = NodeId(s.execute("shape.line", &json!({"x1":a.x,"y1":a.y,"x2":b.x,"y2":b.y})).unwrap()["id"].as_u64().unwrap());
    let original = node(&s, line).clone();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("shaper", v).unwrap();
    for offset in [0.0, 150.0] {
        let points = [(60.0, 140.0), (70.0, 160.0), (80.0, 140.0), (90.0, 160.0)];
        for (i, (x, y)) in points.into_iter().enumerate() {
            let p = rotate(x + offset, y);
            let kind = if i == 0 {
                PointerKind::Down
            } else if i == 3 {
                PointerKind::Up
            } else {
                PointerKind::Drag
            };
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
    }
    let g = s.doc().unwrap().selection.objects[0];
    assert!(node(&s, g).extras().shaper.is_some());
    assert_eq!(node(&s, line), &original);
    assert!(stroke(&s, g, 150.0, 150.0));
    assert_eq!(fill(&s, g, 150.0, 130.0).as_deref(), Some("#ffff00"));
    let sources = node(&s, g).children().unwrap()[0].id;
    let doc = &s.doc().unwrap().doc;
    for x in [75.0, 225.0] {
        let p = rotate(x, 150.0);
        assert!(!stroke(&s, g, p.x, p.y));
        assert!(!node(&s, g).geometric_bounds().unwrap().contains(p));
        assert!(!node(&s, g).visual_bounds().unwrap().contains(p));
        assert!(hit_test(doc, p, HitOptions { tol: 0.5, ..Default::default() }).is_none());
        assert_eq!(hit_test(doc, p, HitOptions { tol: 0.5, scope: Some(sources), ..Default::default() }).unwrap().leaf, line);
    }
    let p = rotate(75.0, 150.0);
    s.execute("shaper.select", &json!({"point":[p.x,p.y],"source":true})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![line]);
}

/// The Selection tool's marquee, Group Selection's E marquee and Direct Selection's marquee and
/// clicks reach a Shaper Group only by the art it shows: none of them selects the original shape of a
/// face the group erased, or its anchor points. In Construction mode the Selection marquee selects
/// them, and Direct Selection's marquee and clicks select their anchor points.
#[test]
fn shaper_marquees_leave_the_original_shape_of_an_erased_face() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    let b = rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[110.0, 20.0], [140.0, 35.0], [110.0, 50.0], [140.0, 65.0], [200.0, 70.0]]);
    assert_eq!(fill(&s, g, 125.0, 50.0), None, "the face is erased");
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    let drag = |s: &mut Session, tool: &str, from: [f64; 2], to: [f64; 2]| {
        s.select_tool(tool, v).unwrap();
        for (kind, [x, y]) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
        }
        s.doc().unwrap().selection.clone()
    };
    // Each marquee crosses the second rectangle's right side, where nothing is shown.
    assert!(drag(&mut s, "selection", [140.0, 40.0], [160.0, 60.0]).objects.is_empty());
    let sel = drag(&mut s, "directSelection", [140.0, -10.0], [160.0, 10.0]);
    assert!(sel.objects.is_empty() && sel.anchors.is_empty(), "{sel:?}");
    // Group Selection's E marquee around the whole of that rectangle leaves it out.
    s.select_tool("groupSelection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 155.0, -10.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 45.0, 110.0), v).unwrap();
    s.tool_key(vectorcraft_tools::ToolKey::Letter('e'), Mods::default(), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 45.0, 110.0), v).unwrap();
    let sel = s.doc().unwrap().selection.clone();
    assert!(!sel.objects.contains(&b) && !sel.anchors.contains_key(&b), "{sel:?}");
    // A Direct Selection click on that rectangle's corner selects nothing either.
    s.execute("select.none", &json!({})).unwrap();
    let sel = drag(&mut s, "directSelection", [150.0, 0.0], [150.0, 0.0]);
    assert!(sel.objects.is_empty() && sel.anchors.is_empty(), "{sel:?}");
    // Over the shown face's left side the marquees take the group and the face's anchors.
    assert_eq!(drag(&mut s, "selection", [-10.0, 40.0], [10.0, 60.0]).objects, vec![g]);
    let sources = node(&s, g).children().unwrap()[0].id;
    let sel = drag(&mut s, "directSelection", [-10.0, -10.0], [10.0, 10.0]);
    assert!(!sel.anchors.is_empty());
    assert!(sel.anchors.keys().all(|id| s.doc().unwrap().doc.parent_of(*id) == Some(g)), "{sel:?}");
    // Construction mode: the original shapes are what the marquees select. These marquees start
    // outside them and cross the second rectangle's top right corner.
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    assert_eq!(s.doc().unwrap().isolation, Some(sources));
    assert_eq!(drag(&mut s, "selection", [160.0, -10.0], [140.0, 10.0]).objects, vec![b]);
    assert!(drag(&mut s, "directSelection", [160.0, -10.0], [140.0, 10.0]).anchors.contains_key(&b));
    s.execute("select.none", &json!({})).unwrap();
    assert!(drag(&mut s, "directSelection", [150.0, 0.0], [150.0, 0.0]).anchors.contains_key(&b));
}

#[test]
fn shaper_three_circles_erase_a_visible_fill_and_keep_the_complete_shared_curve() {
    for exits in [false, true] {
        let mut s = session();
        let mut originals = vec![];
        for (x, y, fill) in [(100.0, 20.0, "#ff0000"), (20.0, 130.0, "#ffffff"), (170.0, 130.0, "#ffff00")] {
            s.execute("paint.setFill", &json!({"color":fill,"ids":[]})).unwrap();
            let id = NodeId(s.execute("shape.ellipse", &json!({"x":x,"y":y,"width":200,"height":200})).unwrap()["id"].as_u64().unwrap());
            originals.push(node(&s, id).clone());
        }
        let mut points = vec![[290.0, 210.0], [330.0, 225.0], [290.0, 240.0], [330.0, 255.0]];
        if exits {
            points.push([410.0, 260.0]);
        }
        let g = scribble(&mut s, &points);
        for (x, y) in [(330.0, 230.0), (190.0, 230.0), (250.0, 180.0)] {
            assert_eq!(fill(&s, g, x, y), None, "all of the visible yellow face is erased, including covered intersections");
        }
        assert_eq!(stroke(&s, g, 370.0, 230.0), !exits);
        for angle in [145.0_f64, 160.0, 180.0, 200.0, 220.0, 240.0, 260.0, 280.0] {
            let (sin, cos) = angle.to_radians().sin_cos();
            assert!(stroke(&s, g, 270.0 + 100.0 * cos, 230.0 + 100.0 * sin), "shared curve remains complete at {angle}°, exiting {exits}");
        }
        if exits {
            // The two new corners must be actual path joins, rather than meeting butt caps.
            for corner in [Point::new(298.975, 134.288), Point::new(195.0, 296.144)] {
                assert!(
                    node(&s, g)
                        .children()
                        .unwrap()
                        .iter()
                        .filter(|n| n.name.as_deref().is_some_and(|s| s.starts_with(STROKE_PREFIX)))
                        .flat_map(|n| n.path_data().unwrap().subpaths.iter())
                        .flat_map(|sp| &sp.anchors)
                        .any(|a| a.p.distance(corner) < 0.1 && a.has_in() && a.has_out()),
                    "joined corner at {corner:?}"
                );
            }
        }
        assert_eq!(fill(&s, g, 110.0, 230.0).as_deref(), Some("#ffffff"));
        assert_eq!(fill(&s, g, 200.0, 80.0).as_deref(), Some("#ff0000"));
        for n in originals {
            assert_eq!(node(&s, n.id), &n);
        }
    }
}

#[test]
fn shaper_visible_dividing_stroke_keeps_fill_erasure_on_one_side() {
    let mut s = session();
    s.execute("paint.setFill", &json!({"color":"#ffff00","ids":[]})).unwrap();
    s.execute("shape.ellipse", &json!({"x":100,"y":100,"width":100,"height":100})).unwrap();
    s.execute("shape.line", &json!({"x1":100,"y1":150,"x2":200,"y2":150})).unwrap();
    let g = scribble(&mut s, &[[140.0, 125.0], [160.0, 135.0], [140.0, 140.0], [160.0, 145.0]]);
    assert_eq!(fill(&s, g, 150.0, 130.0), None);
    assert_eq!(fill(&s, g, 150.0, 170.0).as_deref(), Some("#ffff00"));
    assert!(stroke(&s, g, 150.0, 150.0));
}

#[test]
fn shaper_joined_outline_keeps_its_stroke_paint_after_source_edits() {
    let mut s = session();
    let mut ids = vec![];
    for (x, color) in [(0, "#ff0000"), (50, "#ffff00")] {
        s.execute("paint.setFill", &json!({"color":color,"ids":[]})).unwrap();
        ids.push(NodeId(s.execute("shape.ellipse", &json!({"x":x,"y":0,"width":100,"height":100})).unwrap()["id"].as_u64().unwrap()));
    }
    let g = scribble(&mut s, &[[20.0, 40.0], [70.0, 45.0], [30.0, 50.0], [125.0, 55.0], [75.0, 60.0], [125.0, 65.0]]);
    let outlines: Vec<_> =
        node(&s, g).children().unwrap().iter().filter(|n| n.name.as_deref().is_some_and(|s| s.starts_with(STROKE_PREFIX))).collect();
    assert_eq!(outlines.len(), 1);
    assert!(outlines[0].path_data().unwrap().subpaths[0].closed);
    let outline = outlines[0].id;
    s.execute("paint.setStroke", &json!({"color":"#00ff00","ids":[outline.0]})).unwrap();
    s.execute("object.move", &json!({"dx":10,"dy":0})).unwrap();
    let outlines: Vec<_> =
        node(&s, g).children().unwrap().iter().filter(|n| n.name.as_deref().is_some_and(|s| s.starts_with(STROKE_PREFIX))).collect();
    assert_eq!(outlines.len(), 1);
    assert_eq!(outlines[0].appearance.stroke_paint().label(), "#00ff00");
    assert!(outlines[0].path_data().unwrap().subpaths[0].closed);
    for id in ids {
        assert_ne!(node(&s, id).appearance.stroke_paint().label(), "#00ff00");
    }
}

/// The shown face of Shaper Group `g` at a point.
fn face(s: &Session, g: NodeId, x: f64, y: f64) -> NodeId {
    node(s, g)
        .children()
        .unwrap()
        .iter()
        .rev()
        .find(|n| {
            n.name.as_deref().is_some_and(|n| n.starts_with(FILL_PREFIX))
                && n.path_data().is_some_and(|p| p.to_bezpath().winding(Point::new(x, y)) != 0)
        })
        .unwrap()
        .id
}
fn face_edits(s: &Session, g: NodeId) -> Vec<FaceEdit> {
    node(s, g).extras().shaper.as_deref().unwrap().faces.clone()
}
fn move_source(s: &mut Session, id: NodeId, dx: f64) {
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.move", &json!({"dx": dx, "dy": 0})).unwrap();
}

/// Repainting a merged face after an original shape moved changes the edit each of its parts has, in
/// one undo step: the parts keep the shape they take their opacity from, also when the file holds a
/// second edit for each part that lacks it.
#[test]
fn shaper_repaint_after_a_source_move_keeps_one_edit_for_each_face() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    let b = rectangle(&mut s, 50.0, "#0000ff");
    s.execute("object.setProps", &json!({"ids": [b.0], "opacity": 50})).unwrap();
    // The merge starts in the right shape, so the face takes its opacity.
    let g = scribble(&mut s, &[[125.0, 20.0], [75.0, 35.0], [25.0, 50.0], [75.0, 65.0]]);
    assert_eq!(face_edits(&s, g).len(), 3);
    move_source(&mut s, b, 10.0);
    let before = face_edits(&s, g);
    let undo = s.doc().unwrap().history.undo.len();

    let merged = face(&s, g, 80.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": [merged.0]})).unwrap();
    let repainted = face_edits(&s, g);
    assert_eq!(repainted.len(), 3, "{repainted:?}");
    assert!(repainted.iter().all(|e| e.paint_source == Some(1) && e.merge == before[0].merge && !e.erase), "{repainted:?}");
    assert_eq!(fill(&s, g, 80.0, 50.0).as_deref(), Some("#00ff00"));
    assert_eq!(node(&s, face(&s, g, 80.0, 50.0)).opacity, 0.5);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(face_edits(&s, g), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(face_edits(&s, g), repainted);

    // A file with a second edit for each part, which lacks the paint source.
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(g).unwrap();
    let spec = n.extras_if_any().unwrap().shaper.as_mut().unwrap();
    for mut second in repainted {
        second.selector.anchor.x += 0.01;
        second.paint_source = None;
        spec.faces.push(second);
    }
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(back.layers, s.doc().unwrap().doc.layers);
    s.doc_mut().unwrap().doc = std::sync::Arc::new(back);
    assert_eq!(face_edits(&s, g).len(), 6);
    let merged = face(&s, g, 80.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#ffff00", "ids": [merged.0]})).unwrap();
    let repainted = face_edits(&s, g);
    assert_eq!(repainted.len(), 6, "{repainted:?}");
    assert!(repainted.iter().all(|e| e.paint_source == Some(1)), "{repainted:?}");
    assert_eq!(fill(&s, g, 80.0, 50.0).as_deref(), Some("#ffff00"));
    assert_eq!(node(&s, face(&s, g, 80.0, 50.0)).opacity, 0.5);
}

/// A Shaper Group of a wide red bar crossed by a tall one, whose fill is erased → (tall bar, group).
fn crossed_bars(s: &mut Session) -> (NodeId, NodeId) {
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": []})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 100, "width": 280, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": []})).unwrap();
    let tall = s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 100, "height": 200})).unwrap()["id"].as_u64().unwrap();
    (NodeId(tall), scribble(s, &[[120.0, 60.0], [180.0, 70.0], [130.0, 80.0], [170.0, 90.0]]))
}

/// A repaint keeps the edit of a hidden face that applies to the painted one only as the nearest: the
/// hidden face shows its own paint again when it reappears.
#[test]
fn shaper_repaint_keeps_the_paint_of_a_hidden_face_with_the_same_sources() {
    let mut s = session();
    let (tall, g) = crossed_bars(&mut s);
    let right = face(&s, g, 240.0, 150.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": [right.0]})).unwrap();
    // The tall bar covers the right part, and the left part is the only face of the wide bar alone.
    move_source(&mut s, tall, 90.0);
    let left = face(&s, g, 50.0, 150.0);
    s.execute("paint.setFill", &json!({"color": "#ffff00", "ids": [left.0]})).unwrap();
    assert_eq!(fill(&s, g, 50.0, 150.0).as_deref(), Some("#ffff00"));
    move_source(&mut s, tall, -90.0);
    assert_eq!(fill(&s, g, 50.0, 150.0).as_deref(), Some("#ffff00"));
    assert_eq!(fill(&s, g, 240.0, 150.0).as_deref(), Some("#00ff00"));
}

/// Two faces that a source move joins keep their own edits through a repaint of the joined face: when
/// they separate again, the erased one is still erased.
#[test]
fn shaper_repaint_of_joined_faces_keeps_an_erased_face_erased() {
    let mut s = session();
    let (tall, _) = crossed_bars(&mut s);
    let g = scribble(&mut s, &[[20.0, 120.0], [80.0, 130.0], [30.0, 150.0], [70.0, 180.0]]);
    let right = face(&s, g, 240.0, 150.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": [right.0]})).unwrap();
    move_source(&mut s, tall, 200.0);
    let joined = face(&s, g, 50.0, 150.0);
    s.execute("paint.setFill", &json!({"color": "#ffff00", "ids": [joined.0]})).unwrap();
    assert_eq!(fill(&s, g, 50.0, 150.0).as_deref(), Some("#ffff00"));
    move_source(&mut s, tall, -200.0);
    assert_eq!(fill(&s, g, 50.0, 150.0), None);
    assert_eq!(fill(&s, g, 240.0, 150.0).as_deref(), Some("#ffff00"));
}

fn source_ids(s: &Session, g: NodeId) -> Vec<NodeId> {
    node(s, g).children().unwrap()[0].children().unwrap().iter().map(|n| n.id).collect()
}
/// A Selection-tool drag from `from` to `to`.
fn drag(s: &mut Session, v: ViewInfo, from: [f64; 2], to: [f64; 2]) {
    s.pointer(&PointerEvent::new(PointerKind::Down, from[0], from[1]), v).unwrap();
    for t in [0.25, 0.5, 1.0] {
        let p = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
        s.pointer(&PointerEvent::new(PointerKind::Drag, p[0], p[1]), v).unwrap();
    }
    s.pointer(&PointerEvent::new(PointerKind::Up, to[0], to[1]), v).unwrap();
}
/// Two overlapping rectangles in a Shaper Group, in Construction mode with the left one selected
/// and the Selection tool chosen → (left, right, group).
fn construction(s: &mut Session, v: ViewInfo) -> (NodeId, NodeId, NodeId) {
    let a = rectangle(s, 0.0, "#ff0000");
    let b = rectangle(s, 50.0, "#0000ff");
    let g = scribble(s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.select_tool("selection", v).unwrap();
    (a, b, g)
}

/// In Construction mode, a Selection-tool drag that drops an original shape wholly outside the
/// bounds of the group's original shapes takes it out of the group, in one undo step: it becomes a
/// path just above the group with its own look, and stays selected. Undo puts it back. With
/// Real-time Drawing off the drop does the same.
#[test]
fn shaper_dragging_an_original_shape_out_of_the_bounds_takes_it_out_of_the_group() {
    for real_time in [true, false] {
        let mut s = session();
        s.prefs.real_time_drawing = real_time;
        let v = ViewInfo { smart_guides: false, ..Default::default() };
        let (a, b, g) = construction(&mut s, v);
        let look = node(&s, a).appearance.clone();
        let steps = s.doc().unwrap().history.undo.len();
        drag(&mut s, v, [25.0, 50.0], [25.0, 200.0]);
        let st = s.doc().unwrap();
        assert_eq!(source_ids(&s, g), vec![b], "real-time {real_time}");
        let (parent, index, _) = st.doc.position(a).unwrap();
        assert_eq!((parent, index), { st.doc.position(g).map(|(p, i, _)| (p, i + 1)).unwrap() });
        assert_eq!(node(&s, a).appearance, look);
        assert_eq!(node(&s, a).geometric_bounds().unwrap().y0, 150.0);
        assert_eq!(st.selection.objects, vec![a]);
        assert_eq!(st.isolation, None);
        assert_eq!(st.history.undo.len(), steps + 1);
        assert_eq!(st.history.undo.last().unwrap().label, "Remove from Shaper Group");
        // The group's result is the right rectangle alone.
        assert_eq!(fill(&s, g, 25.0, 50.0), None);
        assert_eq!(fill(&s, g, 125.0, 50.0).as_deref(), Some("#0000ff"));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(source_ids(&s, g), vec![a, b]);
        assert_eq!(node(&s, a).geometric_bounds().unwrap().y0, 0.0);
        assert_eq!(fill(&s, g, 25.0, 50.0).as_deref(), Some("#ff0000"));
    }
}

/// A drop that leaves the original shape across the bounds of the group's original shapes only
/// moves it, as before.
#[test]
fn shaper_dragging_an_original_shape_across_the_bounds_only_moves_it() {
    let mut s = session();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    let (a, b, g) = construction(&mut s, v);
    let sources = node(&s, g).children().unwrap()[0].id;
    drag(&mut s, v, [25.0, 50.0], [25.0, 100.0]);
    let st = s.doc().unwrap();
    assert_eq!(source_ids(&s, g), vec![a, b]);
    assert_eq!(node(&s, a).geometric_bounds().unwrap().y0, 50.0);
    assert_eq!(st.isolation, Some(sources));
    assert_eq!(st.history.undo.last().unwrap().label, "Move");
    // Outside Construction mode the same drop moves the group as usual.
    s.execute("object.exitIsolation", &json!({})).unwrap();
    drag(&mut s, v, [25.0, 100.0], [25.0, 400.0]);
    assert_eq!(source_ids(&s, g), vec![a, b]);
}

/// Taking the last original shape out removes the group, and the native file keeps the result.
#[test]
fn shaper_taking_the_last_original_shape_out_removes_the_group_and_saves() {
    let mut s = session();
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    let (a, b, g) = construction(&mut s, v);
    drag(&mut s, v, [25.0, 50.0], [25.0, 200.0]);
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    drag(&mut s, v, [125.0, 50.0], [400.0, 50.0]);
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(g).is_none());
    assert_eq!(doc.parent_of(a), doc.parent_of(b));
    assert_eq!(node(&s, b).geometric_bounds().unwrap().x0, 325.0);
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(back.layers, doc.layers);
}

#[test]
fn releasing_the_last_shaper_source_releases_its_clip() {
    let mut s = session();
    let art = rectangle(&mut s, 300.0, "#00ff00");
    let a = rectangle(&mut s, 0.0, "#ff0000");
    let b = rectangle(&mut s, 50.0, "#0000ff");
    let shaper = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    s.execute("shaper.releaseSource", &json!({"source": b.0})).unwrap();
    let clip = s
        .edit("Load Shaper mask", |doc, _| {
            doc.node_mut(shaper).unwrap().set_clipping_path(true);
            let id = doc.alloc_id();
            doc.wrap(&[art, shaper], |children| Node::new(id, NodeKind::Group { children, clip: true }))?;
            Ok(id)
        })
        .unwrap();
    assert_eq!(node(&s, clip).clipping_path().unwrap().id, shaper);

    s.execute("shaper.releaseSource", &json!({"source": a.0})).unwrap();

    assert!(s.doc().unwrap().doc.node(shaper).is_none());
    assert!(!node(&s, clip).clips());
    assert!(!node(&s, a).is_clipping_path());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, clip).clipping_path().unwrap().id, shaper);
}

/// Puts `art` in a clip group whose clipping path covers x from 0 to 120 → the clip group.
fn masked_to_120(s: &mut Session, art: &[NodeId]) -> NodeId {
    let mask = s.execute("shape.rectangle", &json!({"x": 0, "y": -10, "width": 120, "height": 120})).unwrap()["id"].as_u64().unwrap();
    mask_art(s, art, mask)
}

/// Puts `art` in a clip group with `mask` as its clipping path, and selects nothing → the clip group.
fn mask_art(s: &mut Session, art: &[NodeId], mask: u64) -> NodeId {
    let ids: Vec<u64> = art.iter().map(|id| id.0).chain([mask]).collect();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(node(s, clip).clipping_path().unwrap().id, NodeId(mask));
    s.execute("select.none", &json!({})).unwrap();
    clip
}

/// In a clip group too, a scribble erases a stroke that it crosses between two of its samples.
#[test]
fn shaper_scribble_erases_a_visible_stroke_it_crosses_between_samples() {
    let mut s = session();
    s.execute("paint.setFill", &json!({"color": "#ffff00"})).unwrap();
    let ellipse = NodeId(s.execute("shape.ellipse", &json!({"x":100,"y":0,"width":100,"height":100})).unwrap()["id"].as_u64().unwrap());
    let line = NodeId(s.execute("shape.line", &json!({"x1":50,"y1":50,"x2":250,"y2":50})).unwrap()["id"].as_u64().unwrap());
    let clip = masked_to_120(&mut s, &[ellipse, line]);
    s.execute("object.isolate", &json!({"id": clip.0})).unwrap();
    // The closest samples are 0.25 pt on either side of the line.
    let v = s.execute("shaper.scribble", &json!({"points": [[60.0, 40.25], [60.0, 60.25]], "tolerance": 0.1})).unwrap();
    assert_eq!(v["strokes"], json!(1), "{v}");
    let g = NodeId(v["id"].as_u64().unwrap());
    assert!(!stroke(&s, g, 75.0, 50.0));
    assert!(stroke(&s, g, 110.0, 50.0));
}

/// A scribble just outside a mask erases a visible stroke endpoint within tolerance between samples.
#[test]
fn shaper_scribble_reaches_a_clipped_stroke_endpoint_between_samples() {
    let mut s = session();
    let line = NodeId(s.execute("shape.line", &json!({"x1":20,"y1":50,"x2":130,"y2":50})).unwrap()["id"].as_u64().unwrap());
    let mask = s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":100,"height":100})).unwrap()["id"].as_u64().unwrap();
    let clip = mask_art(&mut s, &[line], mask);
    s.execute("object.isolate", &json!({"id": clip.0})).unwrap();
    let v = s.execute("shaper.scribble", &json!({"points": [[100.05, 49.75], [100.05, 50.75]], "tolerance": 0.1})).unwrap();
    assert_eq!(v["strokes"], json!(1), "{v}");
}

fn assert_shaper_error(s: &mut Session, command: &str, params: Value, message: &str) {
    let st = s.doc().unwrap();
    let before = (st.doc.clone(), st.selection.clone(), st.isolation, st.history.step(), st.history.undo.len(), st.history.redo.len());
    let error = s.execute(command, &params).unwrap_err().to_string();
    assert!(error.contains(message), "{command}: {error}");
    let st = s.doc().unwrap();
    assert_eq!((st.doc.clone(), st.selection.clone(), st.isolation, st.history.step(), st.history.undo.len(), st.history.redo.len()), before);
}

/// Both Shaper commands refuse options of the wrong type without changing the document, selection, isolation, or undo history.
#[test]
fn shaper_commands_refuse_invalid_option_types() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    let g = scribble(&mut s, &[[25.0, 20.0], [30.0, 25.0]]);
    let clip = masked_to_120(&mut s, &[g]);
    s.execute("object.isolate", &json!({"id": clip.0})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    for outline in [json!("false"), json!(1), Value::Null] {
        for (command, params) in [
            ("shaper.scribble", json!({"points": [[0, 20], [0, 25]], "outline": outline})),
            ("shaper.select", json!({"point": [0, 20], "outline": outline})),
        ] {
            assert_shaper_error(&mut s, command, params, "`outline` must be true or false");
        }
    }
    assert_shaper_error(&mut s, "shaper.scribble", json!({"points": [[0, 20], [0, 25]], "tolerance": "0.1"}), "`tolerance` must be a number");
    assert_shaper_error(&mut s, "shaper.select", json!({"point": [0, 20], "source": "true"}), "`source` must be true or false");
}

/// Turning off a layer's Preview lets a scribble reach art that a clip group in the layer would hide.
#[test]
fn shaper_scribble_reaches_clipped_art_when_layer_preview_is_off() {
    let mut s = session();
    let art = rectangle(&mut s, 50.0, "#ff0000");
    masked_to_120(&mut s, &[art]);
    let params = json!({"points": [[130, 30], [140, 40]], "ids": [art.0]});
    let missed = s.execute("shaper.scribble", &params).unwrap();
    assert_eq!(missed, json!({"id": null, "regions": 0, "strokes": 0}));

    let layer = s.doc().unwrap().doc.default_layer().unwrap();
    s.execute("layer.setProps", &json!({"id": layer.0, "preview": false})).unwrap();
    let reached = s.execute("shaper.scribble", &params).unwrap();
    assert_eq!(reached["regions"], json!(1), "{reached}");
    assert_eq!(source_ids(&s, NodeId(reached["id"].as_u64().unwrap())), vec![art]);
}

/// A scribble or a source pick in the hole of a letter that clips the art reaches nothing, and one on the
/// letter does.
#[test]
fn shaper_scribble_follows_the_letters_of_a_mask() {
    use kurbo::Shape as _;

    let mut s = session();
    let art = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 500, "height": 500})).unwrap()["id"].as_u64().unwrap());
    let text = s.execute("text.create", &json!({"x": 100, "y": 300, "text": "O", "size": 200})).unwrap()["id"].as_u64().unwrap();
    let letter = vectorcraft_render::effects::clip_outline(node(&s, NodeId(text))).unwrap().0.bounding_box();
    mask_art(&mut s, &[art], text);
    let (y, hole, ink) = (letter.center().y, letter.center().x, letter.x0 + 0.02 * letter.width());
    let around = |x: f64| json!({"points": [[x - 1.0, y - 1.0], [x + 1.0, y + 1.0]], "ids": [art.0]});
    let missed = s.execute("shaper.scribble", &around(hole)).unwrap();
    assert_eq!(missed, json!({"id": null, "regions": 0, "strokes": 0}));
    let reached = s.execute("shaper.scribble", &around(ink)).unwrap();
    assert_eq!(reached["regions"], json!(1), "{reached}");
    assert_eq!(source_ids(&s, NodeId(reached["id"].as_u64().unwrap())), vec![art]);

    for (x, picked) in [(hole, Value::Null), (ink, json!(art.0))] {
        assert_eq!(s.execute("shaper.select", &json!({"point": [x, y], "source": true})).unwrap()["id"], picked, "at {x}");
    }
}

/// The fill of an open path is reached where a mask shows it and hides the whole outline.
#[test]
fn shaper_scribble_erases_the_visible_fill_of_an_open_triangle() {
    let mut s = session();
    let points = [(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)].map(Point::from);
    let triangle = s
        .edit("Open triangle", |d, _| {
            let id = d.alloc_id();
            let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false));
            let fill = Paint::solid(Color::BLACK);
            let triangle = Node::path(id, path, vectorcraft_doc::Appearance::basic(fill, Paint::None, 1.0));
            Ok(d.insert(d.default_layer(), 0, triangle)?)
        })
        .unwrap();
    let mask = s.execute("shape.rectangle", &json!({"x": 20, "y": 35, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let clip = mask_art(&mut s, &[triangle], mask);
    s.execute("object.isolate", &json!({"id": clip.0})).unwrap();
    let v = s.execute("shaper.scribble", &json!({"points": [[30, 45], [35, 55]]})).unwrap();
    assert_eq!(v["regions"], json!(1), "{v}");
    let g = NodeId(v["id"].as_u64().unwrap());
    assert_eq!(fill(&s, g, 30.0, 45.0), None);
}

/// Adds an open path through `points` with a black fill and `stroke` in front of the other art.
fn open_path(s: &mut Session, points: &[(f64, f64)], stroke: Paint) -> NodeId {
    let points: Vec<Point> = points.iter().copied().map(Point::from).collect();
    s.edit("Open path", |d, _| {
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false));
        let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), stroke, 2.0);
        let path = Node::path(d.alloc_id(), path, look);
        let layer = d.default_layer();
        let top = layer.and_then(|layer| d.node(layer)).and_then(Node::children).map_or(0, |c| c.len());
        Ok(d.insert(layer, top, path)?)
    })
    .unwrap()
}

/// No stroke runs along the line that closes the fill of an open path, also after a source edit.
#[test]
fn shaper_strokes_only_the_drawn_outline_of_a_filled_open_path() {
    let mut s = session();
    let corners = [(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)];
    let triangle = open_path(&mut s, &corners, Paint::solid(Color::BLACK));
    // A scribble beside the closing line meets no stroke to erase.
    let beside = s.execute("shaper.scribble", &json!({"points": [[-2, 40], [-2, 60]], "ids": [triangle.0]})).unwrap();
    assert_eq!(beside["id"], Value::Null, "{beside}");
    let g = scribble(&mut s, &[[30.0, 45.0], [35.0, 55.0]]);
    assert_eq!(fill(&s, g, 30.0, 50.0), None);
    let outline = |s: &Session| {
        let strokes: Vec<_> =
            node(s, g).children().unwrap().iter().filter(|n| n.name.as_deref().is_some_and(|n| n.starts_with(STROKE_PREFIX))).collect();
        let [stroke] = &strokes[..] else { panic!("one stroke, not {strokes:?}") };
        let [part] = &stroke.path_data().unwrap().subpaths[..] else { panic!("one part: {stroke:?}") };
        assert!(!part.closed);
        part.anchors.iter().map(|a| (a.p.x.round(), a.p.y.round())).collect::<Vec<_>>()
    };
    let drawn = |dx: f64, points: &[(f64, f64)]| {
        let expected = corners.map(|(x, y)| (x + dx, y));
        points == expected || points.iter().rev().eq(expected.iter())
    };
    let points = outline(&s);
    assert!(drawn(0.0, &points), "{points:?}");
    move_source(&mut s, triangle, 10.0);
    let points = outline(&s);
    assert!(drawn(10.0, &points), "{points:?}");
}

#[test]
fn shaper_face_uses_the_chord_despite_handles_past_the_ends() {
    let mut s = session();
    let triangle = open_path(&mut s, &[(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)], Paint::solid(Color::BLACK));
    s.edit("Set end handles", |d, _| {
        let path = d.node_mut(triangle).unwrap().path_data_mut().unwrap();
        path.subpaths[0].anchors[0].h_in = Point::new(-100.0, 0.0);
        path.subpaths[0].anchors[2].h_out = Point::new(-100.0, 100.0);
        Ok(())
    })
    .unwrap();
    // The rectangle covers the tip of the triangle, so the group takes both. The scribble is on the rectangle alone.
    let other = rectangle(&mut s, 150.0, "#ff0000");
    let g = scribble(&mut s, &[[225.0, 40.0], [225.0, 60.0]]);
    assert_eq!(source_ids(&s, g), [triangle, other]);
    let check = |s: &Session, dx: f64| {
        assert_eq!(fill(s, g, dx + 2.0, 50.0).as_deref(), Some("#000000"));
        assert_eq!(fill(s, g, dx - 2.0, 50.0), None);
        assert!(!stroke(s, g, dx, 50.0));
        assert!(stroke(s, g, dx + 100.0, 25.0));
    };
    check(&s, 0.0);
    move_source(&mut s, triangle, 10.0);
    check(&s, 10.0);
}

/// Another shape divides the closing line of an open path. None of its pieces is stroked, and the
/// strokes of the other shape stay.
#[test]
fn shaper_leaves_a_divided_closing_line_without_a_stroke() {
    let mut s = session();
    let bar = s.execute("shape.rectangle", &json!({"x": -50, "y": 30, "width": 100, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let triangle = open_path(&mut s, &[(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)], Paint::solid(Color::BLACK));
    let g = scribble(&mut s, &[[150.0, 48.0], [155.0, 52.0]]);
    assert_eq!(source_ids(&s, g), vec![NodeId(bar), triangle]);
    assert_eq!([20.0, 50.0, 80.0].map(|y| stroke(&s, g, 0.0, y)), [false; 3]);
    for (x, y) in [(100.0, 25.0), (100.0, 75.0), (-50.0, 50.0), (-25.0, 30.0)] {
        assert!(stroke(&s, g, x, y), "({x}, {y})");
    }
}

/// Files can hold an edit made on a stroke along the closing line of an open path. It applies to the
/// drawn rest of the edge it was made on, and to no other edge when that edge has none.
#[test]
fn shaper_keeps_a_stored_closing_line_edit_off_other_edges() {
    let mut s = session();
    let bar = NodeId(s.execute("shape.rectangle", &json!({"x": -50, "y": 30, "width": 300, "height": 40})).unwrap()["id"].as_u64().unwrap());
    open_path(&mut s, &[(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)], Paint::solid(Color::BLACK));
    let g = scribble(&mut s, &[[20.0, 20.0], [25.0, 22.0]]);
    assert_eq!([(50.0, 12.5), (200.0, 50.0)].map(|(x, y)| stroke(&s, g, x, y)), [true, true]);
    let erase = |sides: [Vec<usize>; 2], y: f64| EdgeEdit { source: 1, sides, anchor: Point::new(0.0, y), erase: true, paint: None };
    // Inside the bar the closing line is an edge of its own, between the same faces as the tip of the
    // triangle. Above the bar it is one edge with the side of the triangle.
    let edits = [erase([vec![0], vec![0, 1]], 0.5), erase([vec![], vec![1]], 0.1)];
    s.edit("Stored edits", |d, _| {
        d.node_mut(g).unwrap().extras_mut().shaper.as_mut().unwrap().edges.extend(edits);
        Ok(())
    })
    .unwrap();
    move_source(&mut s, bar, 5.0);
    assert_eq!([(50.0, 12.5), (200.0, 50.0)].map(|(x, y)| stroke(&s, g, x, y)), [false, true]);
}

/// Where the closing line of an open path lies over the drawn outline of a shape behind it, that shape's
/// stroke stays.
#[test]
fn shaper_keeps_a_stroke_under_the_closing_line_of_an_open_path() {
    let mut s = session();
    rectangle(&mut s, -100.0, "#ff0000");
    open_path(&mut s, &[(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)], Paint::None);
    let g = scribble(&mut s, &[[30.0, 45.0], [35.0, 55.0]]);
    assert!(stroke(&s, g, 0.0, 50.0));
    assert!(!stroke(&s, g, 100.0, 25.0));
}

/// The closing line of an open path that crosses its own fill divides the fill into two faces, but
/// nothing shows between them, so a new fill for one goes to both and a scribble in one erases both.
#[test]
fn shaper_scribble_erases_a_fill_on_both_sides_of_its_closing_line() {
    let mut s = session();
    let loop_inside = [(30.0, 50.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0), (0.0, 0.0), (70.0, 50.0)];
    open_path(&mut s, &loop_inside, Paint::solid(Color::BLACK));
    let g = scribble(&mut s, &[[102.0, 20.0], [102.0, 30.0]]);
    let lower = face(&s, g, 50.0, 75.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": [lower.0]})).unwrap();
    assert_eq!([45.0, 75.0].map(|y| fill(&s, g, 50.0, y)), [Some("#00ff00".into()), Some("#00ff00".into())]);
    let g = scribble(&mut s, &[[45.0, 70.0], [55.0, 80.0]]);
    assert_eq!([45.0, 75.0].map(|y| fill(&s, g, 50.0, y)), [None, None]);
    assert!(!stroke(&s, g, 50.0, 50.0));
}

/// A stored fill override makes the two faces on either side of the closing line distinct, also where the
/// stroke of a line behind the path runs along that line.
#[test]
fn shaper_scribble_keeps_a_different_fill_across_its_closing_line() {
    let loop_inside = [(30.0, 50.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0), (0.0, 0.0), (70.0, 50.0)];
    let fill_at = |s: &Session, g, x, y| fill_node(s, g, x, y).and_then(|n| n.appearance.fill()).map(|f| (f.paint.label(), f.opacity));
    let (red, black) = ((Color::rgb8(255, 0, 0), "#ff0000", 1.0), (Color::BLACK, "#000000", 0.5));
    for ((color, label, opacity), line_behind) in [(red, false), (black, false), (red, true), (black, true)] {
        let mut s = session();
        if line_behind {
            let line = open_path(&mut s, &[(30.0, 50.0), (80.0, 50.0)], Paint::solid(Color::BLACK));
            s.edit("No fill", |d, _| {
                d.node_mut(line).unwrap().appearance.set_fill(Paint::None);
                Ok(())
            })
            .unwrap();
        }
        let source = open_path(&mut s, &loop_inside, Paint::solid(Color::BLACK));
        let g = scribble(&mut s, &[[102.0, 20.0], [102.0, 30.0]]);
        let original = Some(("#000000".to_owned(), 1.0));
        let expected = Some((label.to_owned(), opacity));
        assert_eq!([45.0, 75.0].map(|y| fill_at(&s, g, 50.0, y)), [original.clone(), original.clone()]);
        assert_eq!(source_ids(&s, g).len(), 1 + usize::from(line_behind));

        let mut paint = vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 1.0);
        paint.fill_mut().unwrap().opacity = opacity;
        s.edit("Stored fill override", |d, _| {
            d.node_mut(g).unwrap().extras_mut().shaper.as_mut().unwrap().faces.push(FaceEdit {
                selector: FaceSelector { sources: vec![usize::from(line_behind)], anchor: Point::new(0.5, 0.45) },
                erase: false,
                erase_edges: false,
                paint_source: None,
                merge: None,
                paint: Some(paint),
            });
            Ok(())
        })
        .unwrap();
        move_source(&mut s, source, 10.0);
        assert_eq!([45.0, 75.0].map(|y| fill_at(&s, g, 60.0, y)), [expected.clone(), original]);
        let lower = face(&s, g, 60.0, 75.0);
        s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": [lower.0]})).unwrap();
        assert_eq!([45.0, 75.0].map(|y| fill_at(&s, g, 60.0, y)), [expected.clone(), Some(("#00ff00".to_owned(), 1.0))]);
        let g = scribble(&mut s, &[[55.0, 70.0], [65.0, 80.0]]);
        assert_eq!([45.0, 75.0].map(|y| fill_at(&s, g, 60.0, y)), [expected, None]);
    }
}

/// A scribble that starts outside an Even-Odd fill and ends in its hole erases the visible fill it crosses, where
/// only the lines that close the open subpaths bound that fill and the mask hides the drawn outline.
#[test]
fn shaper_scribble_erases_a_visible_fill_it_only_crosses() {
    let mut s = session();
    let compound = s
        .edit("Open compound path", |d, _| {
            let part = |id, points: [(f64, f64); 3]| {
                let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points.map(Point::from), false));
                std::sync::Arc::new(Node::path(id, path, Default::default()))
            };
            let children =
                vec![part(d.alloc_id(), [(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)]), part(d.alloc_id(), [(10.0, 20.0), (190.0, 50.0), (10.0, 80.0)])];
            let mut compound = Node::new(d.alloc_id(), NodeKind::Compound { children, rule: craft_geom::FillRule::EvenOdd });
            compound.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0).into();
            Ok(d.insert(d.default_layer(), 0, compound)?)
        })
        .unwrap();
    let mask = s.execute("shape.rectangle", &json!({"x": -20, "y": 40, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let clip = mask_art(&mut s, &[compound], mask);
    s.execute("object.isolate", &json!({"id": clip.0})).unwrap();
    let v = s.execute("shaper.scribble", &json!({"points": [[-10, 50], [20, 50]], "tolerance": 0.1})).unwrap();
    assert_eq!(v["regions"], json!(1), "{v}");
    let g = NodeId(v["id"].as_u64().unwrap());
    assert_eq!(fill(&s, g, 5.0, 50.0), None);
    assert_eq!(source_ids(&s, g), vec![compound]);
}

/// A source pick inside the fill of an open original selects it, more than six points from its drawn outline.
#[test]
fn shaper_source_pick_reaches_the_fill_of_an_open_original() {
    let mut s = session();
    let points = [(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)].map(Point::from);
    let triangle = s
        .edit("Open triangle", |d, _| {
            let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false));
            let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0);
            let triangle = Node::path(d.alloc_id(), path, look);
            Ok(d.insert(d.default_layer(), 0, triangle)?)
        })
        .unwrap();
    let group = scribble(&mut s, &[[30.0, 45.0], [35.0, 55.0]]);
    assert_eq!(source_ids(&s, group), vec![triangle]);
    let picked = s.execute("shaper.select", &json!({"point": [30, 50], "source": true})).unwrap();
    assert_eq!(picked["id"], json!(triangle.0));
}

/// A scribble over art that a clipping mask hides is one on empty canvas: it erases nothing, and one
/// that starts on visible art and ends there removes the strokes too. In outline view it counts.
#[test]
fn shaper_scribble_treats_art_hidden_by_a_mask_as_empty_canvas() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    let b = rectangle(&mut s, 50.0, "#0000ff");
    let clip = masked_to_120(&mut s, &[a, b]);
    // Over the fill of the front rectangle and its right side, both hidden.
    let hidden = json!([[130, 20], [160, 50], [130, 80]]);
    s.execute("object.isolate", &json!({"id": clip.0})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    // The second one begins above the art that shows, so the mask lies in the box around it.
    for points in [&hidden, &json!([[118, -30], [160, -30], [160, 50], [130, 50]])] {
        let missed = s.execute("shaper.scribble", &json!({"points": points})).unwrap();
        assert_eq!(missed, json!({"id": null, "regions": 0, "strokes": 0}), "{points}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    let reached = s.execute("shaper.scribble", &json!({"points": hidden, "outline": true})).unwrap();
    assert!(reached["id"].is_u64(), "{reached}");
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("select.none", &json!({})).unwrap();
    s.execute("object.isolate", &json!({"id": clip.0})).unwrap();
    let g = scribble(&mut s, &[[110.0, 20.0], [110.0, 50.0], [140.0, 50.0]]);
    assert_eq!(fill(&s, g, 110.0, 50.0), None);
    assert!(!stroke(&s, g, 110.0, 0.0), "the scribble ended on empty canvas");
    assert_eq!(fill(&s, g, 25.0, 50.0).as_deref(), Some("#ff0000"));
    assert_eq!(source_ids(&s, g), vec![a, b]);
    assert_eq!(node(&s, b).geometric_bounds().unwrap().x1, 150.0, "the original shape is kept whole");
}

/// Hidden art in a clip group does not stop a scribble over visible art outside the group, also where
/// it lies in the box around the clipping path.
#[test]
fn shaper_scribble_leaves_out_hidden_art_of_another_group() {
    let mut s = session();
    let hidden = rectangle(&mut s, 0.0, "#0000ff");
    // A circle through (0, 200) and (200, 0), which leaves the corner at (0, 0) hidden.
    let mask = s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 400, "height": 400})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [hidden.0, mask]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let seen = rectangle(&mut s, 0.0, "#ff0000");
    let scribbled = [[10, 10], [30, 15], [12, 30]];
    let made = s.execute("shaper.scribble", &json!({"points": scribbled, "ids": [hidden.0, seen.0]})).unwrap();
    assert_eq!(source_ids(&s, NodeId(made["id"].as_u64().unwrap())), vec![seen]);
}

/// An unfilled rectangle whose mask shows only its interior does not block a scribble on visible art in another container.
#[test]
fn shaper_scribble_ignores_the_unfilled_interior_of_masked_art() {
    let mut s = session();
    let unfilled = rectangle(&mut s, 0.0, "#0000ff");
    s.execute("paint.setFill", &json!({"ids": [unfilled.0], "none": true})).unwrap();
    let mask = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    mask_art(&mut s, &[unfilled], mask);
    let seen = rectangle(&mut s, 0.0, "#ff0000");
    let made = s.execute("shaper.scribble", &json!({"points": [[40, 40], [50, 50]], "ids": [unfilled.0, seen.0]})).unwrap();
    assert_eq!(source_ids(&s, NodeId(made["id"].as_u64().unwrap())), vec![seen]);
}

/// A one-point scribble or repeated identical points erase a visible fill and leave the document and history unchanged on the hidden side.
#[test]
fn shaper_stationary_scribbles_erase_only_visible_fill() {
    for count in [1, 3] {
        let mut s = session();
        let art = rectangle(&mut s, 50.0, "#ff0000");
        let clip = masked_to_120(&mut s, &[art]);
        s.execute("object.isolate", &json!({"id": clip.0})).unwrap();
        let st = s.doc().unwrap();
        let before = (st.doc.clone(), st.history.step(), st.history.undo.len(), st.history.redo.len());
        let missed = s.execute("shaper.scribble", &json!({"points": vec![[135, 50]; count]})).unwrap();
        assert_eq!(missed, json!({"id": null, "regions": 0, "strokes": 0}));
        let st = s.doc().unwrap();
        assert_eq!((st.doc.clone(), st.history.step(), st.history.undo.len(), st.history.redo.len()), before);

        let made = s.execute("shaper.scribble", &json!({"points": vec![[90, 50]; count]})).unwrap();
        assert_eq!(made["regions"], json!(1), "{made}");
        let group = NodeId(made["id"].as_u64().unwrap());
        assert_eq!(fill(&s, group, 90.0, 50.0), None);
    }
}

/// A mask that cuts a scribble into too many parts causes a command error without changing the document, selection, isolation, or undo history.
#[test]
fn shaper_scribble_refuses_too_many_masked_parts() {
    let mut s = session();
    let art = rectangle(&mut s, 0.0, "#ff0000");
    let mask = s
        .edit("Sawtooth mask", |d, _| {
            let teeth: Vec<_> = (0..=2000).map(|k| Point::new(f64::from(k) / 10.0, f64::from(k % 2))).collect();
            let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&teeth, true));
            let mask = Node::path(d.alloc_id(), path, Default::default());
            Ok(d.insert(d.default_layer(), 1, mask)?)
        })
        .unwrap();
    let clip = mask_art(&mut s, &[art], mask.0);
    s.execute("object.isolate", &json!({"id": clip.0})).unwrap();
    s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
    let points: Vec<_> = (0..=66).map(|k| [if k % 2 == 0 { -1.0 } else { 201.0 }, 0.5]).collect();
    assert_shaper_error(&mut s, "shaper.scribble", json!({"points": points}), "a clipping mask cuts the scribble into too many parts");
}

/// A source pick skips a hidden original and a locked original in front of an editable one.
#[test]
fn shaper_source_pick_skips_hidden_and_locked_originals() {
    let mut s = session();
    let back = rectangle(&mut s, 0.0, "#ff0000");
    let locked = rectangle(&mut s, 25.0, "#00ff00");
    let hidden = rectangle(&mut s, 50.0, "#0000ff");
    let group = scribble(&mut s, &[[20.0, 20.0], [80.0, 50.0], [130.0, 80.0]]);
    assert_eq!(source_ids(&s, group), vec![back, locked, hidden]);
    s.edit("Hide and lock originals", |d, _| {
        d.node_mut(hidden).unwrap().visible = false;
        d.node_mut(locked).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    let result = s.execute("shaper.select", &json!({"point": [75, 50], "source": true})).unwrap();
    assert_eq!(result["id"], json!(back.0));
}

/// A source pick just outside a mask reaches a visible outline within six points while a hidden interior still misses.
#[test]
fn shaper_source_pick_reaches_an_outline_across_a_mask_edge() {
    let mut s = session();
    rectangle(&mut s, 0.0, "#ff0000");
    let front = rectangle(&mut s, 50.0, "#0000ff");
    let group = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    masked_to_120(&mut s, &[group]);
    for point in [[123, 50], [127, 0]] {
        let missed = s.execute("shaper.select", &json!({"point": point, "source": true, "tolerance": 20})).unwrap();
        assert_eq!(missed["id"], Value::Null, "{point:?}");
    }
    let picked = s.execute("shaper.select", &json!({"point": [123, 0], "source": true, "tolerance": 0.1})).unwrap();
    assert_eq!(picked["id"], json!(front.0));
}

/// A click reaches a masked Shaper Group, and the outlines of its original shapes, only where the mask
/// shows them, except in outline view.
#[test]
fn shaper_clicks_miss_a_group_where_a_mask_hides_it() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    let b = rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    masked_to_120(&mut s, &[g]);
    let click = |s: &mut Session, x: f64, y: f64, more: Value| {
        let mut p = json!({"point": [x, y]});
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        s.execute("shaper.select", &p).unwrap()["id"].as_u64().map(NodeId)
    };
    for source in [false, true] {
        assert_eq!(click(&mut s, 140.0, 50.0, json!({"source": source})), None, "source {source}");
    }
    assert_eq!(click(&mut s, 110.0, 50.0, json!({})), Some(g));
    // The right side of the front shape is hidden, and its top side shows up to the mask. The right
    // side of the back shape shows, though the group's result leaves it out.
    assert_eq!(click(&mut s, 150.0, 50.0, json!({})), None);
    assert_eq!(click(&mut s, 123.0, 0.0, json!({"tolerance": 1})), None, "the outline that shows is 3 pt away");
    for (x, y, more, shape) in
        [(110.0, 1.0, json!({}), b), (101.0, 50.0, json!({}), a), (122.0, 0.0, json!({}), b), (150.0, 50.0, json!({"outline": true}), b)]
    {
        s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
        assert_eq!(click(&mut s, x, y, more), Some(shape), "at {x}, {y}");
        s.execute("object.exitIsolation", &json!({})).unwrap();
    }
}

/// `shaper.releaseSource` takes the named original shape out, refuses a shape of another group or
/// none, and `object.transform`'s `releaseOutside` makes one undo step outside a drag too.
#[test]
fn shaper_release_source_command_and_transform_flag() {
    let mut s = session();
    let a = rectangle(&mut s, 0.0, "#ff0000");
    let b = rectangle(&mut s, 50.0, "#0000ff");
    let g = scribble(&mut s, &[[25.0, 20.0], [75.0, 35.0], [30.0, 50.0], [125.0, 65.0]]);
    let other = rectangle(&mut s, 300.0, "#00ff00");
    let untouched = s.doc().unwrap().doc.layers.clone();
    for p in [json!({"source": other.0}), json!({"source": a.0, "group": other.0}), json!({"source": "x"}), json!({})] {
        assert!(s.execute("shaper.releaseSource", &p).is_err(), "{p}");
        assert_eq!(s.doc().unwrap().doc.layers, untouched);
    }
    s.execute("shaper.releaseSource", &json!({"source": b.0, "group": g.0})).unwrap();
    assert_eq!(source_ids(&s, g), vec![a]);
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Remove from Shaper Group");
    s.execute("edit.undo", &json!({})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 150], "ids": [a.0], "releaseOutside": true})).unwrap();
    assert_eq!(source_ids(&s, g), vec![b]);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Remove from Shaper Group");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(source_ids(&s, g), vec![a, b]);
    assert_eq!(node(&s, a).geometric_bounds().unwrap().y0, 0.0);
    // With a history of one step, that step still goes back to before the move.
    s.doc_mut().unwrap().history.limit = 1;
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 150], "ids": [a.0], "releaseOutside": true})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(source_ids(&s, g), vec![a, b]);
    assert_eq!(node(&s, a).geometric_bounds().unwrap().y0, 0.0);
    // Shapes taken out together keep their stacking order, whatever order they are named in.
    for ids in [[a.0, b.0], [b.0, a.0]] {
        s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 150], "ids": ids, "releaseOutside": true})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(g).is_none());
        assert!(doc.position(a).unwrap().1 < doc.position(b).unwrap().1, "{ids:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(source_ids(&s, g), vec![a, b]);
    }
}
