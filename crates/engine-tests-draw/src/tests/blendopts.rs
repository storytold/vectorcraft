//! Blend Options (defaults with nothing selected, `object.blend.info`) and the Blend tool:
//! start points from clicked anchors, adding keys to a blend instead of nesting it (M8.18), and
//! Escape, or an edit made outside the tool, dropping the first pick.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::live::{BlendMatch, BlendOrientation, BlendPairMatches, BlendSpacing, BlendSpec};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": w})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn spec(s: &Session, id: NodeId) -> (Vec<NodeId>, BlendSpec) {
    match node(s, id).kind {
        NodeKind::Blend { children, spec } => (children.iter().map(|c| c.id).collect(), *spec),
        _ => panic!("not a blend"),
    }
}

fn sel(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

#[test]
fn defaults_set_what_new_blends_start_with_while_a_blend_is_selected() {
    let mut s = session();
    let blend = make(&mut s, 0.0, json!({}));
    sel(&mut s, &[blend]);
    let depth = s.doc().unwrap().history.undo.len();
    let r = s.execute("object.blend.options", &json!({"defaults": true, "distance": 15, "orientation": "path"})).unwrap();
    assert_eq!(r["defaults"], json!(true));
    let d = s.prefs.blend_options.unwrap();
    assert_eq!((d.spacing, d.orientation), (BlendSpacing::Distance(15.0), BlendOrientation::AlignToPath));
    assert_eq!(spec(&s, blend).1.spacing, BlendSpacing::Steps(3), "the selected blend keeps its options");
    assert_eq!(s.doc().unwrap().history.undo.len(), depth, "a tool setting, not an undo step");
    for bad in [json!({"defaults": true, "id": blend.0, "steps": 4}), json!({"defaults": "yes", "steps": 4})] {
        assert!(s.execute("object.blend.options", &bad).is_err(), "{bad}");
        assert_eq!(s.prefs.blend_options, Some(d), "{bad}");
        assert_eq!(spec(&s, blend).1.spacing, BlendSpacing::Steps(3), "{bad}");
    }
}

#[test]
fn options_with_nothing_selected_set_what_new_blends_start_with() {
    let mut s = session();
    let info = s.execute("object.blend.info", &json!({})).unwrap();
    assert_eq!((info["target"].as_str(), info["spacing"].as_str()), (Some("defaults"), Some("smooth")));
    let depth = s.doc().unwrap().history.undo.len();
    let r = s.execute("object.blend.options", &json!({"spacing": "distance", "value": 20, "orientation": "path"})).unwrap();
    assert_eq!(r["defaults"], json!(true));
    assert_eq!(s.doc().unwrap().history.undo.len(), depth, "a tool setting, not an undo step");
    let info = s.execute("object.blend.info", &json!({})).unwrap();
    assert_eq!((info["spacing"].as_str(), info["distance"].as_f64(), info["orientation"].as_str()), (Some("distance"), Some(20.0), Some("path")));
    // New blends start with them; explicit params still win.
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0));
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({})).unwrap());
    let (_, sp) = spec(&s, g);
    assert_eq!((sp.spacing, sp.orientation), (BlendSpacing::Distance(20.0), BlendOrientation::AlignToPath));
    s.execute("edit.undo", &json!({})).unwrap();
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 2})).unwrap());
    assert_eq!(spec(&s, g).1.spacing, BlendSpacing::Steps(2));
    // The preference survives a round trip through the preferences file.
    let back: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(back.blend_options, s.prefs.blend_options);
    assert!(Prefs::default().to_json().get("blendOptions").is_none());
}

#[test]
fn info_reads_the_selected_blend() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0));
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 4})).unwrap());
    let info = s.execute("object.blend.info", &json!({})).unwrap();
    assert_eq!(info["target"], "blend");
    assert_eq!(info["id"], json!(g.0));
    assert_eq!((info["spacing"].as_str(), info["steps"].as_u64()), (Some("steps"), Some(4)));
    assert_eq!(info["keys"], json!([a.0, b.0]));
}

#[test]
fn start_points_pair_the_clicked_anchors() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0));
    // A rectangle has anchors 0 to 3: a start past them is an error, and no blend is made.
    let undo = s.doc().unwrap().history.undo.len();
    let err = s.execute("object.blend.make", &json!({"ids": [b.0, a.0], "starts": [4, 0]})).unwrap_err().to_string();
    assert!(err.contains("past the last anchor"), "{err}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // a starts at its top left, b at its bottom right: corners meet their opposites.
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [b.0, a.0], "starts": [2, 0], "steps": 1})).unwrap());
    let (keys, sp) = spec(&s, g);
    assert_eq!(keys, vec![a, b], "keys in paint order");
    assert_eq!(sp.starts, vec![Some(0), Some(2)], "each start stays with its object");
    let steps = vectorcraft_doc::live::expand_live(&node(&s, g));
    let mid = steps[1].geometric_bounds().unwrap();
    assert!(mid.height() < 1e-6, "the middle step collapses where opposite corners meet: {mid:?}");
    assert!(s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "starts": "x"})).is_err());
    assert!(s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "starts": [-1, 0]})).is_err());
    // Reverse Front to Back keeps each key's start.
    sel(&mut s, &[g]);
    s.execute("object.blend.reverseFrontToBack", &json!({})).unwrap();
    assert_eq!(spec(&s, g).1.starts, vec![Some(2), Some(0)]);
}

#[test]
fn a_blend_and_an_object_make_one_blend_with_more_keys() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0), rect(&mut s, 200.0, 0.0, 10.0));
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    s.edit("name", |d, _| {
        d.node_mut(g).unwrap().name = Some("Ribbon".into());
        Ok(())
    })
    .unwrap();
    let g2 = id_of(&s.execute("object.blend.make", &json!({"ids": [g.0, c.0]})).unwrap());
    let n = node(&s, g2);
    let (keys, sp) = spec(&s, g2);
    assert_eq!(keys, vec![a, b, c], "no blend inside the blend");
    assert_eq!(sp.spacing, BlendSpacing::Steps(3), "the blend's options are kept");
    assert_eq!(n.name.as_deref(), Some("Ribbon"));
    assert!(s.doc().unwrap().doc.node(g).is_none());
    assert_eq!(vectorcraft_doc::live::expand_live(&n).len(), 3 + 2 * 3);
}

/// Choosing the Blend tool again (its button, W, `tool.select`) finishes the blend: the first
/// pick and the chain are dropped, and the document and the selection stay. The Pen chosen again
/// ends the path it is drawing, as Escape does: the path stays open and the next click starts a
/// new one.
#[test]
fn choosing_the_blend_tool_again_finishes_the_blend() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0), rect(&mut s, 400.0, 0.0, 40.0));
    let v = ViewInfo::default();
    s.select_tool("blend", v).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| s.pointer(&PointerEvent::new(PointerKind::Down, x, y), ViewInfo::default()).unwrap();
    click(&mut s, 20.0, 20.0);
    assert!(s.tool_busy());
    let (layers, depth) = (s.doc().unwrap().doc.layers.clone(), s.doc().unwrap().history.undo.len());
    s.select_tool("blend", v).unwrap();
    assert!(!s.tool_busy(), "choosing the tool again drops the pick");
    assert_eq!((&s.doc().unwrap().doc.layers, s.doc().unwrap().history.undo.len()), (&layers, depth), "and changes nothing");
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    // The next two clicks blend b and c; a is not part of it.
    click(&mut s, 220.0, 20.0);
    assert_eq!(s.doc().unwrap().doc.layers, layers, "b is picked first");
    click(&mut s, 420.0, 20.0);
    let g = s.doc().unwrap().selection.objects[0];
    assert_eq!(spec(&s, g).0, vec![b, c]);
    // Chosen again after the blend is made: the next click starts a new blend instead of adding.
    s.select_tool("blend", v).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![g], "the blend stays selected");
    click(&mut s, 20.0, 20.0);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(spec(&s, g).0, vec![b, c], "a was not added");
    // The Pen chosen again ends its open path; the next click starts a new one.
    s.select_tool("pen", v).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let pen = |s: &mut Session, x: f64, y: f64| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, x, y), ViewInfo::default()).unwrap();
        }
    };
    let anchors = |s: &Session, id| match node(s, id).kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().map(|sp| (sp.anchors.len(), sp.closed)).collect(),
        _ => vec![],
    };
    // With no path being drawn, choosing the Pen again changes nothing.
    let depth = s.doc().unwrap().history.undo.len();
    s.select_tool("pen", v).unwrap();
    assert_eq!((s.doc().unwrap().history.undo.len(), s.doc().unwrap().selection.objects.len()), (depth, 0));
    pen(&mut s, 100.0, 300.0);
    pen(&mut s, 200.0, 300.0);
    let p = s.doc().unwrap().selection.objects[0];
    let depth = s.doc().unwrap().history.undo.len();
    s.select_tool("pen", v).unwrap();
    assert_eq!(s.tool_id(), "pen", "the Pen stays chosen");
    assert_eq!(s.doc().unwrap().history.undo.len(), depth, "ending the path adds no undo step");
    assert_eq!(s.doc().unwrap().selection.objects, vec![p], "the path stays selected");
    pen(&mut s, 300.0, 300.0);
    assert_eq!(anchors(&s, p), vec![(2, false)], "the path stays open with its two anchors");
    let q = s.doc().unwrap().selection.objects[0];
    assert_ne!(q, p, "the click starts a new path");
    assert_eq!(anchors(&s, q), vec![(1, false)]);
}

#[test]
fn the_blend_tool_picks_again_when_its_first_pick_is_deleted() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0), rect(&mut s, 400.0, 0.0, 40.0));
    s.select_tool("blend", ViewInfo::default()).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| s.pointer(&PointerEvent::new(PointerKind::Down, x, y), ViewInfo::default()).unwrap();
    click(&mut s, 20.0, 20.0);
    s.execute("edit.clear", &json!({"ids": [a.0]})).unwrap();
    let (layers, depth) = (s.doc().unwrap().doc.layers.clone(), s.doc().unwrap().history.undo.len());
    click(&mut s, 220.0, 20.0);
    assert_eq!(s.doc().unwrap().selection.objects, vec![b], "b is picked first");
    assert_eq!((&s.doc().unwrap().doc.layers, s.doc().unwrap().history.undo.len()), (&layers, depth), "the click changes no art");
    click(&mut s, 420.0, 20.0);
    let g = s.doc().unwrap().selection.objects[0];
    assert_eq!(spec(&s, g).0, vec![b, c]);
}

#[test]
fn the_blend_tool_blends_from_clicked_anchors_and_keeps_adding() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0), rect(&mut s, 400.0, 0.0, 40.0));
    s.select_tool("blend", ViewInfo::default()).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| s.pointer(&PointerEvent::new(PointerKind::Down, x, y), ViewInfo::default()).unwrap();
    // a's top right anchor, then b's interior.
    click(&mut s, 40.0, 0.0);
    click(&mut s, 220.0, 20.0);
    let g = s.doc().unwrap().selection.objects[0];
    let (keys, sp) = spec(&s, g);
    assert_eq!(keys, vec![a, b]);
    assert_eq!(sp.starts, vec![Some(1), None]);
    // The next object joins the same blend.
    click(&mut s, 420.0, 20.0);
    let g2 = s.doc().unwrap().selection.objects[0];
    assert_eq!(spec(&s, g2).0, vec![a, b, c]);
    // Alt-click asks for Blend Options.
    let r = s.pointer(&PointerEvent::new(PointerKind::Down, 600.0, 500.0).with_mods(Mods { alt: true, ..Default::default() }), ViewInfo::default());
    assert!(matches!(r.unwrap().as_slice(), [UiRequest::Dialog(k, _)] if k == "blendOptions"));
}

/// Blend tool clicks on anchors of two of a blend's key objects make the blend start from them,
/// as one undo step, and the same clicks again record none.
#[test]
fn the_blend_tool_sets_an_existing_blends_starts_from_its_keys_anchors() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0), rect(&mut s, 400.0, 0.0, 40.0));
    s.select_tool("blend", ViewInfo::default()).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| s.pointer(&PointerEvent::new(PointerKind::Down, x, y), ViewInfo::default()).unwrap();
    click(&mut s, 20.0, 20.0);
    click(&mut s, 220.0, 20.0);
    let g = s.doc().unwrap().selection.objects[0];
    assert!(spec(&s, g).1.starts.is_empty());
    let before = vectorcraft_doc::live::expand_live(&node(&s, g));
    let undo = s.doc().unwrap().history.undo.len();
    // a's top left, then b's bottom right.
    click(&mut s, 0.0, 0.0);
    click(&mut s, 240.0, 40.0);
    let (keys, sp) = spec(&s, g);
    assert_eq!(keys, vec![a, b]);
    assert_eq!(sp.starts, vec![Some(0), Some(2)]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    assert_ne!(vectorcraft_doc::live::expand_live(&node(&s, g)), before, "the steps follow the new starts");
    // The same anchors again change nothing.
    click(&mut s, 0.0, 0.0);
    click(&mut s, 240.0, 40.0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "no undo step when nothing changes");
    // The next object still joins the blend, and the keys keep their starts.
    click(&mut s, 420.0, 20.0);
    let g2 = s.doc().unwrap().selection.objects[0];
    let (keys, sp) = spec(&s, g2);
    assert_eq!(keys, vec![a, b, c]);
    assert_eq!(sp.starts, vec![Some(0), Some(2), None]);
}

#[test]
fn blend_options_starts_set_one_blends_key_starts() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0));
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "starts": [1, null]})).unwrap());
    let undo = s.doc().unwrap().history.undo.len();
    // null keeps a key's own start.
    s.execute("object.blend.options", &json!({"id": g.0, "starts": [null, 3]})).unwrap();
    assert_eq!(spec(&s, g).1.starts, vec![Some(1), Some(3)]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("object.blend.options", &json!({"id": g.0, "starts": [null, null]})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "all nulls change nothing");
    for (p, msg) in [
        (json!({"starts": [0, 0]}), "needs the blend's `id`"),
        (json!({"id": g.0, "starts": [0, 4]}), "past the last anchor"),
        (json!({"id": g.0, "starts": [0, 0, 0]}), "3 entries"),
        (json!({"id": g.0, "starts": [-1]}), "anchor index"),
        (json!({"id": g.0, "starts": "x"}), "array"),
        (json!({"id": a.0, "starts": [0]}), "not a blend"),
    ] {
        sel(&mut s, &[g]);
        let err = s.execute("object.blend.options", &p).unwrap_err().to_string();
        assert!(err.contains(msg), "{p}: {err}");
    }
    assert_eq!(spec(&s, g).1.starts, vec![Some(1), Some(3)], "errors change nothing");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

#[test]
fn blend_options_open_starts_require_endpoints_without_changing_history_on_error() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0));
    let path =
        craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(5.0, 5.0), Point::new(10.0, 0.0)], false));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(a).unwrap().kind = Node::path(a, path, Default::default()).kind;
    let original = node(&s, a);
    let undo = s.doc().unwrap().history.undo.len();
    let err = s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "starts": [1, 0]})).unwrap_err().to_string();
    assert!(err.contains("endpoint"), "{err}");
    assert_eq!(node(&s, a), original);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "starts": [2, 1]})).unwrap());
    for start in [0, 2] {
        s.execute("object.blend.options", &json!({"id": g.0, "starts": [start, 1]})).unwrap();
        assert_eq!(spec(&s, g).1.starts, vec![Some(start), Some(1)]);
    }
    s.execute("edit.undo", &json!({})).unwrap();
    let before = node(&s, g);
    let (undo, redo) = (s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len());
    let err = s.execute("object.blend.options", &json!({"id": g.0, "starts": [1, 2], "steps": 20})).unwrap_err().to_string();
    assert!(err.contains("endpoint"), "{err}");
    assert_eq!(node(&s, g), before);
    assert_eq!((s.doc().unwrap().history.undo.len(), s.doc().unwrap().history.redo.len()), (undo, redo));
}

#[test]
fn blend_options_trailing_null_starts_preserve_history() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 100.0);
    let b = rect(&mut s, 420.0, 20.0, 100.0);
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [a.0, b.0]})).unwrap());
    s.execute("object.blend.options", &json!({"id": g.0, "starts": [0]})).unwrap();
    s.execute("object.blend.options", &json!({"id": g.0, "starts": [null, 2]})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let before = node(&s, g);
    let depth = s.doc().unwrap().history.undo.len();
    let redo = s.doc().unwrap().history.redo.len();
    assert!(redo > 0);
    for starts in [json!([0, null]), json!([null, null]), json!([])] {
        s.execute("object.blend.options", &json!({"id": g.0, "starts": starts})).unwrap();
        assert_eq!(node(&s, g), before);
        assert_eq!(s.doc().unwrap().history.undo.len(), depth);
        assert_eq!(s.doc().unwrap().history.redo.len(), redo);
    }
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(spec(&s, g).1.starts, vec![Some(0), Some(2)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, g), before);
}

#[test]
fn blend_options_reject_top_level_null_starts_before_other_edits() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 40.0);
    let b = rect(&mut s, 220.0, 20.0, 40.0);
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "spacing": "steps", "value": 5})).unwrap());
    s.execute("object.blend.options", &json!({"id": g.0, "starts": [1]})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let before = node(&s, g);
    let undo = s.doc().unwrap().history.undo.len();
    let redo = s.doc().unwrap().history.redo.len();
    let defaults = s.prefs.blend_options;
    for params in [
        json!({"id": g.0, "starts": null, "spacing": "steps", "value": 12}),
        json!({"starts": null, "spacing": "steps", "value": 12}),
        json!({"defaults": true, "starts": null, "spacing": "steps", "value": 12}),
    ] {
        assert!(s.execute("object.blend.options", &params).is_err(), "{params}");
        assert_eq!(node(&s, g), before);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        assert_eq!(s.doc().unwrap().history.redo.len(), redo);
        assert_eq!(s.prefs.blend_options, defaults);
    }
}

#[test]
fn escape_drops_the_blend_tools_first_pick() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0), rect(&mut s, 400.0, 0.0, 40.0));
    s.select_tool("blend", ViewInfo::default()).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| s.pointer(&PointerEvent::new(PointerKind::Down, x, y), ViewInfo::default()).unwrap();
    let esc = |s: &mut Session| s.tool_key(ToolKey::Escape, Mods::default(), ViewInfo::default()).unwrap();
    click(&mut s, 20.0, 20.0);
    assert!(s.tool_busy());
    let (layers, depth) = (s.doc().unwrap().doc.layers.clone(), s.doc().unwrap().history.undo.len());
    assert!(esc(&mut s).is_empty());
    assert!(!s.tool_busy(), "Escape drops the pick");
    assert_eq!((&s.doc().unwrap().doc.layers, s.doc().unwrap().history.undo.len()), (&layers, depth), "and changes nothing");
    // The next two clicks blend b and c; a is not part of it.
    click(&mut s, 220.0, 20.0);
    assert_eq!(s.doc().unwrap().doc.layers, layers, "b is picked first");
    click(&mut s, 420.0, 20.0);
    let g = s.doc().unwrap().selection.objects[0];
    assert_eq!(spec(&s, g).0, vec![b, c]);
    // Escape after the blend is made: the next click starts a new blend instead of adding to it.
    esc(&mut s);
    click(&mut s, 20.0, 20.0);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(spec(&s, g).0, vec![b, c], "a was not added");
}

#[test]
fn an_edit_undo_or_redo_made_outside_the_blend_tool_drops_its_first_pick() {
    for case in ["edit", "undo", "redo", "group"] {
        let undo = case == "undo";
        let mut s = session();
        let (a, b, c) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0), rect(&mut s, 400.0, 0.0, 40.0));
        if case == "redo" {
            s.execute("paint.setFill", &json!({"ids": [c.0], "color": "#ff0000"})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
        }
        // In an open undo group, the edit after the pick is merged into the group's step.
        if case == "group" {
            s.begin_undo_group();
            s.execute("paint.setFill", &json!({"ids": [c.0], "color": "#00ff00"})).unwrap();
        }
        s.select_tool("blend", ViewInfo::default()).unwrap();
        let click = |s: &mut Session, x: f64, y: f64| s.pointer(&PointerEvent::new(PointerKind::Down, x, y), ViewInfo::default()).unwrap();
        // Undo takes away c, the object picked first; an edit or a redo recolors c, which is not picked.
        click(&mut s, if undo { 420.0 } else { 20.0 }, 20.0);
        assert!(!s.overlays(ViewInfo::default()).is_empty());
        match case {
            "undo" => s.execute("edit.undo", &json!({})).unwrap(),
            "redo" => s.execute("edit.redo", &json!({})).unwrap(),
            _ => s.execute("paint.setFill", &json!({"ids": [c.0], "color": "#ff0000"})).unwrap(),
        };
        assert!(s.overlays(ViewInfo::default()).is_empty(), "{case}: the pick is not marked");
        let (layers, depth) = (s.doc().unwrap().doc.layers.clone(), s.doc().unwrap().history.undo.len());
        click(&mut s, 220.0, 20.0);
        assert_eq!(s.doc().unwrap().selection.objects, vec![b], "{case}: b is picked first");
        assert_eq!((&s.doc().unwrap().doc.layers, s.doc().unwrap().history.undo.len()), (&layers, depth), "{case}: the click changes no art");
        click(&mut s, if undo { 20.0 } else { 420.0 }, 20.0);
        let g = s.doc().unwrap().selection.objects[0];
        assert_eq!(spec(&s, g).0, if undo { vec![a, b] } else { vec![b, c] }, "{case}");
    }
}

#[test]
fn two_picks_with_no_edit_between_them_blend() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0));
    s.select_tool("blend", ViewInfo::default()).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| s.pointer(&PointerEvent::new(PointerKind::Down, x, y), ViewInfo::default()).unwrap();
    click(&mut s, 20.0, 20.0);
    // Drawing the overlays between the picks does not drop the first one.
    assert!(!s.overlays(ViewInfo::default()).is_empty());
    click(&mut s, 220.0, 20.0);
    let g = s.doc().unwrap().selection.objects[0];
    assert_eq!(spec(&s, g).0, vec![a, b]);
}

#[test]
fn removing_the_blend_the_blend_tool_adds_to_ends_adding() {
    let mut s = session();
    let (a, b, c) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0), rect(&mut s, 400.0, 0.0, 40.0));
    let (d, e) = (rect(&mut s, 0.0, 300.0, 40.0), rect(&mut s, 200.0, 300.0, 40.0));
    let other = id_of(&s.execute("object.blend.make", &json!({"ids": [d.0, e.0]})).unwrap());
    s.select_tool("blend", ViewInfo::default()).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| s.pointer(&PointerEvent::new(PointerKind::Down, x, y), ViewInfo::default()).unwrap();
    click(&mut s, 20.0, 20.0);
    click(&mut s, 220.0, 20.0);
    let g = s.doc().unwrap().selection.objects[0];
    s.execute("edit.clear", &json!({"ids": [g.0]})).unwrap();
    sel(&mut s, &[other]);
    click(&mut s, 420.0, 20.0);
    assert_eq!(s.doc().unwrap().selection.objects, vec![c], "c is picked first");
    assert_eq!(spec(&s, other).0, vec![d, e], "c is not added to the selected blend");
    assert!([a, b, g].iter().all(|id| s.doc().unwrap().doc.node(*id).is_none()), "the blend went with its keys");
}

#[test]
fn a_selection_change_keeps_the_blend_tools_first_pick() {
    for drag in [false, true] {
        let mut s = session();
        let (a, b, c) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0), rect(&mut s, 400.0, 0.0, 40.0));
        let view = ViewInfo::default();
        s.select_tool("blend", view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 20.0, 20.0), view).unwrap();
        sel(&mut s, &[c]);
        // Cmd lends the selection tool: a click on c selects it, a drag moves it (an edit).
        let cmd = Mods { cmd: true, ..Mods::default() };
        let to = if drag { 440.0 } else { 420.0 };
        s.pointer(&PointerEvent::new(PointerKind::Down, 420.0, 20.0).with_mods(cmd), view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, to, 20.0).with_mods(cmd), view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, to, 20.0).with_mods(cmd), view).unwrap();
        assert_eq!(s.tool_id(), "blend");
        assert_eq!(s.overlays(view).is_empty(), drag, "drag {drag}");
        s.pointer(&PointerEvent::new(PointerKind::Down, 220.0, 20.0), view).unwrap();
        if drag {
            assert_eq!(s.doc().unwrap().selection.objects, vec![b], "the drag dropped the pick");
        } else {
            let g = s.doc().unwrap().selection.objects[0];
            assert_eq!(spec(&s, g).0, vec![a, b]);
        }
    }
}

#[test]
fn start_points_round_trip_and_old_blends_load() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0));
    s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "starts": [null, 3]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert_eq!(&back.layers, &d.layers);
    // A blend saved before start points has none.
    let old: BlendSpec = serde_json::from_value(json!({"spacing": {"steps": 4}, "orientation": "alignToPage"})).unwrap();
    assert!(old.starts.is_empty() && old.start(0).is_none());
    assert!(serde_json::to_value(&old).unwrap().get("starts").is_none());
}

#[test]
fn easing_is_set_validated_saved_and_old_blends_are_even() {
    let mut s = session();
    assert!(s.execute("object.blend.options", &json!({"ramp": 50})).is_err());
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0));
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3, "easingType": "easeIn", "ramp": 40})).unwrap());
    assert_eq!(spec(&s, g).1.ease.ramp, 0.4);
    sel(&mut s, &[g]);
    for kind in ["easeIn", "easeOut", "easeInOut", "easeOutIn"] {
        s.execute("object.blend.options", &json!({"easingType": kind, "colorShift": -50})).unwrap();
        let info = s.execute("object.blend.info", &json!({})).unwrap();
        assert_eq!((&info["easingType"], &info["ramp"], &info["colorShift"]), (&json!(kind), &json!(40.0), &json!(-50.0)));
    }
    let before = spec(&s, g).1;
    let depth = s.doc().unwrap().history.undo.len();
    for bad in [json!({"ramp": 101}), json!({"ramp": -1}), json!({"colorShift": "x"}), json!({"colorShift": 1e308}), json!({"easingType": "unknown"})]
    {
        assert!(s.execute("object.blend.options", &bad).is_err(), "{bad}");
        assert_eq!(spec(&s, g).1, before);
        assert_eq!(s.doc().unwrap().history.undo.len(), depth);
    }
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert_eq!(&back.layers, &d.layers);
    s.execute("object.blend.options", &json!({"ramp": 0})).unwrap();
    let zero = spec(&s, g).1;
    let back: BlendSpec = serde_json::from_value(serde_json::to_value(&zero).unwrap()).unwrap();
    assert_eq!(back.ease, zero.ease, "a chosen Type survives at Ramp 0");
    let old: BlendSpec = serde_json::from_value(json!({"spacing": {"steps": 4}})).unwrap();
    assert!(old.ease.is_linear() && old.color_shift == 0.0);
    let v = serde_json::to_value(&old).unwrap();
    assert!(v.get("ease").is_none() && v.get("colorShift").is_none());
}

#[test]
fn a_document_with_bad_blend_easing_numbers_opens_clamped_while_commands_refuse() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0));
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3, "easingType": "easeOut", "ramp": 40, "colorShift": -50})).unwrap());
    let text = String::from_utf8(vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let blend_of = |doc: &vectorcraft_doc::Document| match doc.node(g).unwrap().kind.clone() {
        NodeKind::Blend { spec, .. } => *spec,
        _ => panic!("not a blend"),
    };
    for (ramp, shift, want) in [("12.5", "-9000.0", (1.0, -100.0)), ("-3.0", "250.0", (0.0, 100.0)), ("null", "\"NaN\"", (0.0, 0.0))] {
        let t = text.replacen("\"ramp\":0.4", &format!("\"ramp\":{ramp}"), 1).replacen("\"colorShift\":-50.0", &format!("\"colorShift\":{shift}"), 1);
        assert!(t != text && t.contains("\"ramp\":") && t.contains(shift), "the saved blend carries ramp and colorShift");
        let doc = vectorcraft_format::load(t.as_bytes()).expect("one bad blend number must not fail the document");
        let spec = blend_of(&doc);
        assert_eq!((spec.ease.ramp, spec.color_shift), want, "{ramp} / {shift}");
    }
    // The commands still refuse the same values and leave the blend alone.
    sel(&mut s, &[g]);
    let before = spec(&s, g).1;
    for bad in [json!({"ramp": 1250}), json!({"ramp": -3}), json!({"colorShift": 250}), json!({"colorShift": "NaN"}), json!({"colorShift": 1e308})] {
        assert!(s.execute("object.blend.options", &bad).is_err(), "{bad}");
        assert_eq!(spec(&s, g).1, before);
    }
}

/// `object.blend.setEasing` sets one blend's easing and color shift, records no undo step when
/// nothing changes, and refuses bad values, a blend whose steps follow no spine (easing only), a
/// hidden or locked blend and a target that is not a blend, leaving the blend and the history alone.
#[test]
fn set_easing_edits_one_blend_and_refuses_what_it_cannot_set() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0));
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3})).unwrap());
    let depth = |s: &Session| s.doc().unwrap().history.undo.len();
    let d0 = depth(&s);
    // Align to Page along the straight lines between the keys: the steps follow no spine.
    for bad in [json!({"ramp": 30}), json!({"easingType": "easeOut"})] {
        let e = s.execute("object.blend.setEasing", &bad).unwrap_err().to_string();
        assert!(e.contains("the blend has no spine"), "{e}");
    }
    assert_eq!(depth(&s), d0);
    let r = s.execute("object.blend.setEasing", &json!({"colorShift": 25})).unwrap();
    assert_eq!(r, json!({"id": g.0, "easingType": "easeIn", "ramp": 0.0, "colorShift": 25.0, "changed": true}));
    assert_eq!((spec(&s, g).1.color_shift, depth(&s)), (25.0, d0 + 1));
    let r = s.execute("object.blend.setEasing", &json!({"colorShift": 25})).unwrap();
    assert_eq!((&r["changed"], depth(&s)), (&json!(false), d0 + 1), "an unchanged value records no undo step");
    // Along the spine each of the four types keeps its kind through a ramp change and its undo.
    s.execute("object.blend.options", &json!({"orientation": "path"})).unwrap();
    for kind in ["easeIn", "easeOut", "easeInOut", "easeOutIn"] {
        s.execute("object.blend.setEasing", &json!({"easingType": kind, "ramp": 60})).unwrap();
        let r = s.execute("object.blend.setEasing", &json!({"ramp": 20})).unwrap();
        assert_eq!((&r["easingType"], &r["ramp"], &r["colorShift"]), (&json!(kind), &json!(20.0), &json!(25.0)));
        s.execute("edit.undo", &json!({})).unwrap();
        let sp = spec(&s, g).1;
        assert_eq!((sp.ease.kind.id(), sp.ease.ramp, sp.color_shift), (kind, 0.6, 25.0));
    }
    let before = spec(&s, g).1;
    let d1 = depth(&s);
    for bad in [
        json!({"ramp": 101}),
        json!({"ramp": -1}),
        json!({"ramp": "x"}),
        json!({"colorShift": 1e308}),
        json!({"colorShift": -101}),
        json!({"easingType": "sideways"}),
        json!({"id": "abc", "ramp": 10}),
        json!({"id": a.0, "ramp": 10}),
    ] {
        assert!(s.execute("object.blend.setEasing", &bad).is_err(), "{bad}");
        assert_eq!((spec(&s, g).1, depth(&s)), (before.clone(), d1), "{bad}");
    }
    // An explicit id works with nothing selected; nothing selected and no id is an error.
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("object.blend.setEasing", &json!({"ramp": 10})).is_err());
    s.execute("object.blend.setEasing", &json!({"id": g.0, "ramp": 10})).unwrap();
    assert_eq!(spec(&s, g).1.ease.ramp, 0.1);
    // A hidden or locked blend is refused.
    for hide in [true, false] {
        s.edit("state", |d, _| {
            let n = d.node_mut(g).unwrap();
            (n.visible, n.locked) = (!hide, !hide);
            Ok(())
        })
        .unwrap();
        let (before, d2) = (spec(&s, g).1, depth(&s));
        let e = s.execute("object.blend.setEasing", &json!({"id": g.0, "colorShift": 5})).unwrap_err().to_string();
        assert!(e.contains("the object is hidden or locked"), "{e}");
        assert_eq!((spec(&s, g).1, depth(&s)), (before, d2));
    }
    // A blend made without a spine takes no easing, Align to Path included; its color shift still
    // changes.
    let (c, d) = (rect(&mut s, 0.0, 300.0, 40.0), rect(&mut s, 200.0, 300.0, 40.0));
    sel(&mut s, &[c, d]);
    let n = id_of(&s.execute("object.blend.make", &json!({"createSpine": "never", "orientation": "path"})).unwrap());
    let d3 = depth(&s);
    let e = s.execute("object.blend.setEasing", &json!({"id": n.0, "ramp": 30})).unwrap_err().to_string();
    assert!(e.contains("the blend has no spine"), "{e}");
    assert_eq!(depth(&s), d3);
    s.execute("object.blend.setEasing", &json!({"id": n.0, "colorShift": 10})).unwrap();
    assert_eq!(spec(&s, n).1.color_shift, 10.0);
    // Replace Spine gives it a spine, and it takes easing from then on.
    let path = id_of(&s.execute("path.create", &json!({"d": "M0 320 L200 320"})).unwrap());
    sel(&mut s, &[n, path]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let r = s.execute("object.blend.setEasing", &json!({"id": n.0, "easingType": "easeOut", "ramp": 30})).unwrap();
    assert_eq!((&r["easingType"], &r["ramp"], &r["changed"]), (&json!("easeOut"), &json!(30.0), &json!(true)));
}

/// Dragging a blend widget with the Selection tool or the Blend tool is one undo step; a click, a
/// drag that ends at its starting value and a drag canceled with Escape record none, and Escape
/// puts the value back.
#[test]
fn dragging_a_blend_widget_is_one_undo_step_and_a_click_or_escape_none() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0));
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3, "orientation": "path", "easingType": "easeOut"})).unwrap());
    let v = ViewInfo::default();
    let depth = |s: &Session| s.doc().unwrap().history.undo.len();
    let ptr = |s: &mut Session, kind: PointerKind, x: f64, y: f64| {
        s.pointer(&PointerEvent::new(kind, x, y), ViewInfo::default()).unwrap();
    };
    s.select_tool("selection", v).unwrap();
    sel(&mut s, &[g]);
    let d0 = depth(&s);
    // The Easing widget sits 16 px below the spine's halfway point (120, 20).
    ptr(&mut s, PointerKind::Down, 120.0, 36.0);
    ptr(&mut s, PointerKind::Drag, 135.0, 36.0);
    ptr(&mut s, PointerKind::Drag, 150.0, 36.0);
    ptr(&mut s, PointerKind::Up, 150.0, 36.0);
    let sp = spec(&s, g).1;
    assert_eq!((sp.ease.kind.id(), sp.ease.ramp, sp.color_shift, depth(&s)), ("easeOut", 0.3, 0.0, d0 + 1));
    assert_eq!(s.doc().unwrap().selection.objects, vec![g], "the blend stays selected");
    // A click, and a drag back to where it started.
    ptr(&mut s, PointerKind::Down, 120.0, 36.0);
    ptr(&mut s, PointerKind::Up, 120.0, 36.0);
    ptr(&mut s, PointerKind::Down, 120.0, 36.0);
    ptr(&mut s, PointerKind::Drag, 160.0, 36.0);
    ptr(&mut s, PointerKind::Drag, 120.0, 36.0);
    ptr(&mut s, PointerKind::Up, 120.0, 36.0);
    assert_eq!((spec(&s, g).1.ease.ramp, depth(&s)), (0.3, d0 + 1));
    // Escape during a drag puts the value back.
    ptr(&mut s, PointerKind::Down, 120.0, 36.0);
    ptr(&mut s, PointerKind::Drag, 170.0, 36.0);
    assert_eq!(spec(&s, g).1.ease.ramp, 0.8, "the drag previews");
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    ptr(&mut s, PointerKind::Up, 170.0, 36.0);
    assert_eq!((spec(&s, g).1.ease.ramp, depth(&s)), (0.3, d0 + 1));
    // The Blend tool drags the Appearance widget, 16 px above: the color shift alone.
    s.select_tool("blend", v).unwrap();
    sel(&mut s, &[g]);
    ptr(&mut s, PointerKind::Down, 120.0, 4.0);
    ptr(&mut s, PointerKind::Drag, 100.0, 4.0);
    ptr(&mut s, PointerKind::Up, 100.0, 4.0);
    let sp = spec(&s, g).1;
    assert_eq!((sp.ease.kind.id(), sp.ease.ramp, sp.color_shift, depth(&s)), ("easeOut", 0.3, -20.0, d0 + 2));
    assert_eq!(s.doc().unwrap().selection.objects, vec![g]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spec(&s, g).1.color_shift, 0.0);
}

/// A blend made without a spine has the Appearance widget alone: a drag of it with the Selection
/// tool or the Blend tool changes the color shift in one undo step, and there is no Easing widget
/// to drag.
#[test]
fn dragging_the_appearance_widget_of_a_blend_without_a_spine_is_one_undo_step() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 40.0), rect(&mut s, 200.0, 0.0, 40.0));
    sel(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.blend.make", &json!({"steps": 3, "createSpine": "never", "orientation": "path"})).unwrap());
    assert!(spec(&s, g).1.no_spine);
    let v = ViewInfo::default();
    let depth = |s: &Session| s.doc().unwrap().history.undo.len();
    let ptr = |s: &mut Session, kind: PointerKind, x: f64, y: f64| {
        s.pointer(&PointerEvent::new(kind, x, y), ViewInfo::default()).unwrap();
    };
    for (n, tool) in [(1.0, "selection"), (2.0, "blend")] {
        s.select_tool(tool, v).unwrap();
        sel(&mut s, &[g]);
        let d0 = depth(&s);
        // The Appearance widget sits 16 px above the halfway point (120, 20) of the line between
        // the key centers.
        ptr(&mut s, PointerKind::Down, 120.0, 4.0);
        ptr(&mut s, PointerKind::Drag, 135.0, 4.0);
        ptr(&mut s, PointerKind::Up, 135.0, 4.0);
        let sp = spec(&s, g).1;
        assert_eq!((sp.color_shift, sp.ease.ramp, depth(&s)), (15.0 * n, 0.0, d0 + 1), "{tool}");
        assert_eq!(s.doc().unwrap().selection.objects, vec![g], "{tool}: the blend stays selected");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spec(&s, g).1.color_shift, 15.0, "each drag is its own undo step");
    // 16 px below there is no widget: a drag there leaves the easing and the color shift alone.
    s.select_tool("selection", v).unwrap();
    sel(&mut s, &[g]);
    let before = spec(&s, g).1;
    ptr(&mut s, PointerKind::Down, 120.0, 36.0);
    ptr(&mut s, PointerKind::Drag, 150.0, 36.0);
    ptr(&mut s, PointerKind::Up, 150.0, 36.0);
    let after = spec(&s, g).1;
    assert_eq!((after.ease, after.color_shift), (before.ease, before.color_shift), "no Easing widget");
}

#[test]
fn native_blend_easing_values_clamp_and_non_finite_become_default() {
    for (bad, ramp, shift) in [
        (json!({"ease": {"ramp": 1e308}}), 1.0, 0.0),
        (json!({"ease": {"ramp": -0.1}}), 0.0, 0.0),
        (json!({"colorShift": 101}), 0.0, 100.0),
        (json!({"colorShift": -101}), 0.0, -100.0),
        (json!({"ease": {"ramp": null}, "colorShift": "NaN"}), 0.0, 0.0),
    ] {
        let spec: BlendSpec = serde_json::from_value(bad.clone()).unwrap_or_else(|e| panic!("{bad}: {e}"));
        assert_eq!((spec.ease.ramp, spec.color_shift), (ramp, shift), "{bad}");
    }
}

fn create_spine(s: &mut Session, p: Value) -> Value {
    s.execute("object.blend.createSpine", &p).unwrap()["mode"].clone()
}

/// Two squares 100 pt apart blended with `p`; the blend.
fn make(s: &mut Session, y: f64, p: Value) -> NodeId {
    let (a, b) = (rect(s, 0.0, y, 10.0), rect(s, 100.0, y, 10.0));
    let mut p = p;
    p["ids"] = json!([a.0, b.0]);
    p["steps"] = json!(3);
    id_of(&s.execute("object.blend.make", &p).unwrap())
}

#[test]
fn create_spine_sets_whether_new_blends_get_a_spine() {
    let mut s = session();
    assert_eq!(create_spine(&mut s, json!({})), "auto", "Auto until one is chosen");
    let spined = make(&mut s, 0.0, json!({}));
    assert!(!spec(&s, spined).1.no_spine);
    let depth = s.doc().unwrap().history.undo.len();
    assert_eq!(create_spine(&mut s, json!({"mode": "never"})), "never");
    assert_eq!(s.doc().unwrap().history.undo.len(), depth, "a tool setting, not an undo step");
    assert_eq!(create_spine(&mut s, json!({})), "never");
    // The Blend Options set with nothing selected keep it, and it keeps them.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("object.blend.options", &json!({"steps": 7})).unwrap();
    assert_eq!(create_spine(&mut s, json!({})), "never");
    assert_eq!(s.prefs.blend_options.unwrap().spacing, BlendSpacing::Steps(7));
    // A new blend has no spine; the blend made before keeps its own.
    let bare = make(&mut s, 50.0, json!({}));
    assert!(spec(&s, bare).1.no_spine);
    assert!(!spec(&s, spined).1.no_spine, "blends already made keep their spine");
    sel(&mut s, &[bare]);
    let info = s.execute("object.blend.info", &json!({})).unwrap();
    assert_eq!(info["hasSpine"], json!(false));
    assert!(info.get("spine").is_none(), "{info}");
    sel(&mut s, &[spined]);
    assert_eq!(s.execute("object.blend.info", &json!({})).unwrap()["hasSpine"], json!(true));
    // `createSpine` on Make chooses for that blend only.
    let forced = make(&mut s, 100.0, json!({"createSpine": "always"}));
    assert!(!spec(&s, forced).1.no_spine);
    assert_eq!(create_spine(&mut s, json!({})), "never");
    assert_eq!(create_spine(&mut s, json!({"mode": "always"})), "always");
    let always = make(&mut s, 150.0, json!({}));
    assert!(!spec(&s, always).1.no_spine);
    assert!(spec(&s, bare).1.no_spine, "blends already made keep having no spine");
    let none = make(&mut s, 200.0, json!({"createSpine": "never"}));
    assert!(spec(&s, none).1.no_spine);
    // The setting survives a round trip through the preferences file; Auto is not written.
    let back: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(back.blend_options.unwrap().create_spine, vectorcraft_doc::live::BlendSpineMode::Always);
    assert_eq!(s.prefs.to_json()["blendOptions"]["createSpine"], json!("always"));
    create_spine(&mut s, json!({"mode": "auto"}));
    assert!(s.prefs.to_json()["blendOptions"].get("createSpine").is_none());
    let mut odd = s.prefs.to_json();
    odd["blendOptions"]["createSpine"] = json!("sometimes");
    let unknown: Prefs = serde_json::from_value(odd).unwrap();
    assert_eq!(unknown.blend_options.unwrap().create_spine, vectorcraft_doc::live::BlendSpineMode::Auto, "an unknown value reads as Auto");
}

#[test]
fn create_spine_refuses_bad_values_and_changes_nothing() {
    let mut s = session();
    create_spine(&mut s, json!({"mode": "never"}));
    let prefs = s.prefs.blend_options;
    for bad in [json!({"mode": "sometimes"}), json!({"mode": 1}), json!({"mode": true}), json!({"mode": ["never"]}), json!({"mode": "Never"})] {
        let e = s.execute("object.blend.createSpine", &bad).unwrap_err().to_string();
        assert!(e.contains("`mode` must be one of auto, always, never"), "{bad}: {e}");
        assert_eq!(s.prefs.blend_options, prefs, "{bad}");
    }
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0));
    let depth = s.doc().unwrap().history.undo.len();
    for bad in [json!({"createSpine": "x"}), json!({"createSpine": 0}), json!({"createSpine": "never", "easingType": "easeIn"}), json!({"ramp": 30})]
    {
        let mut p = bad.clone();
        p["ids"] = json!([a.0, b.0]);
        assert!(s.execute("object.blend.make", &p).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().history.undo.len(), depth, "{bad}: nothing made");
    }
    assert!(s.execute("object.blend.createSpine", &json!({"spine": "never"})).is_err(), "an unknown key");
}

#[test]
fn a_blend_without_a_spine_has_none_to_edit_reverse_ease_or_release() {
    let mut s = session();
    let g = make(&mut s, 0.0, json!({"createSpine": "never"}));
    sel(&mut s, &[g]);
    let before = node(&s, g);
    let depth = s.doc().unwrap().history.undo.len();
    // Reverse Spine, easing and the spine point commands refuse it and change nothing.
    let refused = [
        ("object.blend.reverseSpine", json!({})),
        ("object.blend.options", json!({"easingType": "easeOut"})),
        ("object.blend.options", json!({"ramp": 40})),
        ("object.blend.spine.addAnchor", json!({"x": 50, "y": 5})),
        ("object.blend.spine.moveAnchor", json!({"anchor": 0, "x": 0, "y": 50})),
    ];
    for (cmd, p) in refused {
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains("the blend has no spine"), "{cmd}: {e}");
        assert_eq!((node(&s, g), s.doc().unwrap().history.undo.len()), (before.clone(), depth), "{cmd}");
    }
    // Spacing, Orientation and Shift still apply; Align to Path makes no spine.
    s.execute("object.blend.options", &json!({"steps": 2, "orientation": "path", "colorShift": 20})).unwrap();
    let sp = spec(&s, g).1;
    assert_eq!((sp.spacing, sp.orientation, sp.color_shift, sp.no_spine), (BlendSpacing::Steps(2), BlendOrientation::AlignToPath, 20.0, true));
    assert!(s.execute("object.blend.info", &json!({})).unwrap().get("spine").is_none());
    // Taking in another key keeps it without a spine, whatever Create Spine says.
    let c = rect(&mut s, 200.0, 0.0, 10.0);
    sel(&mut s, &[g, c]);
    create_spine(&mut s, json!({"mode": "always"}));
    let g = id_of(&s.execute("object.blend.make", &json!({})).unwrap());
    assert_eq!(spec(&s, g).0.len(), 3);
    assert!(spec(&s, g).1.no_spine && spec(&s, g).1.spine.is_none());
    // Release gives back the keys and no spine path.
    sel(&mut s, &[g]);
    let r = s.execute("object.blend.release", &json!({})).unwrap();
    assert_eq!((r["ids"].as_array().map(Vec::len), &r["spines"]), (Some(3), &json!([])));
    s.execute("edit.undo", &json!({})).unwrap();
    // Replace Spine gives it one: then it reverses and eases like any other.
    let line = id_of(&s.execute("path.create", &json!({"d": "M0 100 L200 150"})).unwrap());
    sel(&mut s, &[g, line]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let sp = spec(&s, g).1;
    assert!(!sp.no_spine && sp.spine.is_some());
    let info = s.execute("object.blend.info", &json!({})).unwrap();
    assert_eq!((&info["hasSpine"], &info["spine"]["explicit"]), (&json!(true), &json!(true)));
    s.execute("object.blend.reverseSpine", &json!({})).unwrap();
    s.execute("object.blend.options", &json!({"easingType": "easeOut", "ramp": 40})).unwrap();
    assert_eq!(spec(&s, g).1.ease.ramp, 0.4);
}

#[test]
fn a_blend_without_a_spine_draws_its_steps_where_one_with_a_spine_does() {
    let mut s = session();
    for orientation in ["page", "path"] {
        let spined = make(&mut s, 0.0, json!({"orientation": orientation}));
        let bare = make(&mut s, 0.0, json!({"orientation": orientation, "createSpine": "never"}));
        let boxes = |g: NodeId| -> Vec<_> { vectorcraft_doc::live::expand_live(&node(&s, g)).iter().map(|n| n.geometric_bounds()).collect() };
        assert_eq!(boxes(bare), boxes(spined), "{orientation}");
        assert!(boxes(bare).len() >= 3, "the three steps at least");
    }
    // Easing stored on a blend without a spine (a hand-edited file) leaves its steps evenly spaced.
    let bare = make(&mut s, 300.0, json!({"orientation": "path", "createSpine": "never"}));
    let even = vectorcraft_doc::live::expand_live(&node(&s, bare));
    let mut eased = node(&s, bare);
    if let NodeKind::Blend { spec, .. } = &mut eased.kind {
        spec.ease = vectorcraft_doc::live::BlendEase { kind: vectorcraft_doc::live::BlendEaseType::In, ramp: 1.0 };
    }
    let boxes = |v: &[Node]| -> Vec<_> { v.iter().map(|n| n.geometric_bounds()).collect() };
    assert_eq!(boxes(&vectorcraft_doc::live::expand_live(&eased)), boxes(&even));
}

#[test]
fn whether_a_blend_has_a_spine_is_saved_and_old_blends_have_one() {
    let mut s = session();
    let bare = make(&mut s, 0.0, json!({"createSpine": "never"}));
    let spined = make(&mut s, 50.0, json!({}));
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert_eq!(&back.layers, &d.layers);
    let saved = |g: NodeId| match &back.node(g).unwrap().kind {
        NodeKind::Blend { spec, .. } => spec.no_spine,
        _ => panic!("not a blend"),
    };
    assert!(saved(bare) && !saved(spined));
    assert_eq!(serde_json::to_value(spec(&s, bare).1).unwrap()["noSpine"], json!(true));
    assert!(serde_json::to_value(spec(&s, spined).1).unwrap().get("noSpine").is_none(), "a spine is not written");
    let old: BlendSpec = serde_json::from_value(json!({"spacing": {"steps": 4}})).unwrap();
    assert!(!old.no_spine, "a blend saved before Create Spine has a spine");
    for odd in [json!("yes"), json!(1), json!(null)] {
        let v: BlendSpec = serde_json::from_value(json!({"noSpine": odd.clone()})).unwrap_or_else(|e| panic!("{odd}: {e}"));
        assert!(!v.no_spine, "{odd}");
    }
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Two blends with different options, both selected: the first (Steps 3, along the path, Ease
/// Out at 20%, Shift 10%) and the second (Distance 12 pt, along the page, Ease In Out at 60%,
/// Shift -40%).
fn two_different_blends(s: &mut Session) -> (NodeId, NodeId) {
    let b1 = make(s, 0.0, json!({"spacing": "steps", "orientation": "path"}));
    let b2 = make(s, 100.0, json!({"spacing": "distance", "value": 12, "orientation": "path"}));
    s.execute("object.blend.setEasing", &json!({"id": b1.0, "easingType": "easeOut", "ramp": 20, "colorShift": 10})).unwrap();
    s.execute("object.blend.setEasing", &json!({"id": b2.0, "easingType": "easeInOut", "ramp": 60, "colorShift": -40})).unwrap();
    sel(s, &[b2]);
    s.execute("object.blend.options", &json!({"orientation": "page"})).unwrap();
    sel(s, &[b1, b2]);
    (b1, b2)
}

#[test]
fn options_on_several_blends_set_only_the_values_given() {
    let mut s = session();
    let (b1, b2) = two_different_blends(&mut s);
    let (before1, before2) = (spec(&s, b1).1, spec(&s, b2).1);
    assert_ne!(before1.spacing, before2.spacing);
    // Each value given goes to every selected blend; each keeps its own for the others.
    for (p, apply) in [
        (json!({"colorShift": 30}), (|sp: &mut BlendSpec| sp.color_shift = 30.0) as fn(&mut BlendSpec)),
        (json!({"ramp": 45}), |sp| sp.ease.ramp = 0.45),
        (json!({"easingType": "easeOutIn"}), |sp| sp.ease.kind = vectorcraft_doc::BlendEaseType::OutIn),
        (json!({"orientation": "path"}), |sp| sp.orientation = BlendOrientation::AlignToPath),
        (json!({"spacing": "steps", "value": 7}), |sp| sp.spacing = BlendSpacing::Steps(7)),
    ] {
        let (mut want1, mut want2) = (spec(&s, b1).1, spec(&s, b2).1);
        apply(&mut want1);
        apply(&mut want2);
        s.execute("object.blend.options", &p).unwrap();
        assert_eq!((spec(&s, b1).1, spec(&s, b2).1), (want1, want2), "{p}");
    }
    // A spacing mode without a count keeps the count of a blend already in that mode; a blend in
    // another mode takes the mode's starting count.
    s.execute("object.blend.options", &json!({"id": b2.0, "spacing": "distance", "value": 12})).unwrap();
    s.execute("object.blend.options", &json!({"spacing": "steps"})).unwrap();
    assert_eq!((spec(&s, b1).1.spacing, spec(&s, b2).1.spacing), (BlendSpacing::Steps(7), BlendSpacing::Steps(5)));
    s.execute("object.blend.options", &json!({"id": b2.0, "spacing": "steps", "value": 12})).unwrap();
    s.execute("object.blend.options", &json!({"spacing": "steps"})).unwrap();
    assert_eq!((spec(&s, b1).1.spacing, spec(&s, b2).1.spacing), (BlendSpacing::Steps(7), BlendSpacing::Steps(12)));
    // The whole edit of both blends is one undo step.
    let depth = undo_len(&s);
    s.execute("object.blend.options", &json!({"colorShift": -5, "ramp": 5})).unwrap();
    assert_eq!(undo_len(&s), depth + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((spec(&s, b1).1.color_shift, spec(&s, b2).1.color_shift), (30.0, 30.0));
}

#[test]
fn options_with_an_id_edit_that_blend_alone() {
    let mut s = session();
    let (b1, b2) = two_different_blends(&mut s);
    let before2 = spec(&s, b2).1;
    let mut want1 = spec(&s, b1).1;
    s.execute("object.blend.options", &json!({"id": b1.0, "spacing": "distance", "value": 15, "ramp": 50, "colorShift": -20})).unwrap();
    want1.spacing = BlendSpacing::Distance(15.0);
    want1.ease.ramp = 0.5;
    want1.color_shift = -20.0;
    assert_eq!(spec(&s, b1).1, want1, "only the values given change");
    assert_eq!(spec(&s, b2).1, before2, "a selected blend that is not `id` stays as it was");
    // `id` works with nothing selected, and does not set the options new blends start with.
    s.execute("select.none", &json!({})).unwrap();
    let defaults = s.execute("object.blend.info", &json!({})).unwrap();
    s.execute("object.blend.options", &json!({"id": b2.0, "orientation": "path"})).unwrap();
    assert_eq!(spec(&s, b2).1.orientation, BlendOrientation::AlignToPath);
    assert_eq!(s.execute("object.blend.info", &json!({})).unwrap(), defaults);
    // A hidden or locked blend and an object that is not a blend are errors that change nothing.
    for (visible, locked) in [(false, false), (true, true)] {
        s.edit("state", |d, _| {
            let n = d.node_mut(b1).unwrap();
            (n.visible, n.locked) = (visible, locked);
            Ok(())
        })
        .unwrap();
        let (before, depth) = (spec(&s, b1).1, undo_len(&s));
        let error = s.execute("object.blend.options", &json!({"id": b1.0, "colorShift": 25})).unwrap_err().to_string();
        assert!(error.contains("the object is hidden or locked"), "{error}");
        assert_eq!((spec(&s, b1).1, undo_len(&s)), (before, depth));
    }
    let other = rect(&mut s, 300.0, 0.0, 10.0);
    for id in [json!(other.0), json!(999_999)] {
        let error = s.execute("object.blend.options", &json!({"id": id, "colorShift": 25})).unwrap_err().to_string();
        assert!(error.contains("not a blend"), "{error}");
    }
    // The blend's own spine decides whether easing is allowed, whatever is selected.
    s.execute("object.blend.createSpine", &json!({"mode": "never"})).unwrap();
    let bare = make(&mut s, 300.0, json!({}));
    sel(&mut s, &[b2]);
    let error = s.execute("object.blend.options", &json!({"id": bare.0, "ramp": 30})).unwrap_err().to_string();
    assert!(error.contains("the blend has no spine"), "{error}");
    s.execute("object.blend.options", &json!({"id": b2.0, "ramp": 30})).unwrap();
    assert_eq!(spec(&s, b2).1.ease.ramp, 0.3);
}

#[test]
fn options_that_change_nothing_or_are_refused_record_no_undo_step() {
    let mut s = session();
    let (b1, b2) = two_different_blends(&mut s);
    let before = (spec(&s, b1).1, spec(&s, b2).1);
    let depth = undo_len(&s);
    // Values the blends already have, and no values at all.
    for p in [json!({}), json!({"smooth": false}), json!({"orientation": "page", "id": b2.0}), json!({"colorShift": 10, "id": b1.0})] {
        s.execute("object.blend.options", &p).unwrap();
        assert_eq!(undo_len(&s), depth, "{p}");
    }
    // An invalid value anywhere stops the whole call before anything changes.
    for p in [
        json!({"colorShift": 50, "ramp": 101}),
        json!({"colorShift": 50, "ramp": -1}),
        json!({"colorShift": 50, "ramp": "half"}),
        json!({"ramp": 50, "colorShift": -101}),
        json!({"ramp": 50, "easingType": "linear"}),
        json!({"ramp": 50, "spacing": "steps", "value": 0}),
        json!({"ramp": 50, "spacing": "distance", "value": -3}),
        json!({"ramp": 50, "id": "b1"}),
        json!({"ramp": 50, "orientation": "sideways"}),
        json!({"ramp": 50, "orientation": 1}),
        json!({"ramp": 50, "value": 3}),
        json!({"ramp": 50, "spacing": 123}),
    ] {
        assert!(s.execute("object.blend.options", &p).is_err(), "{p}");
        assert_eq!((spec(&s, b1).1, spec(&s, b2).1, undo_len(&s)), (before.0.clone(), before.1.clone(), depth), "{p}");
    }
    // Make and the options new blends start with refuse an unknown orientation too.
    let error = s.execute("object.blend.make", &json!({"orientation": "sideways"})).unwrap_err().to_string();
    assert!(error.contains("orientation must be page or path"), "{error}");
    assert_eq!(undo_len(&s), depth);
    s.execute("select.none", &json!({})).unwrap();
    let defaults = s.execute("object.blend.info", &json!({})).unwrap();
    assert!(s.execute("object.blend.options", &json!({"orientation": "sideways"})).is_err());
    assert_eq!(s.execute("object.blend.info", &json!({})).unwrap(), defaults);
}

/// A hexagon (6 anchors) and a circle (4 anchors) blended together.
fn hexagon_to_circle(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    let a = id_of(&s.execute("shape.polygon", &json!({"cx": 100, "cy": 100, "radius": 60, "sides": 6})).unwrap());
    let b = id_of(&s.execute("shape.ellipse", &json!({"x": 240, "y": 40, "width": 120, "height": 120})).unwrap());
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "steps": 2})).unwrap());
    (a, b, g)
}

/// A blend's key objects and spec.
fn keys_and_spec(s: &Session, g: NodeId) -> (Vec<std::sync::Arc<Node>>, BlendSpec) {
    match node(s, g).kind {
        NodeKind::Blend { children, spec } => (children, *spec),
        _ => panic!("not a blend"),
    }
}

/// The matches a blend of `keys` would work out with none stored.
fn best_matches(keys: &[std::sync::Arc<Node>]) -> Vec<BlendPairMatches> {
    vectorcraft_doc::blend::blend_matches(keys, &BlendSpec::default())
}

/// Store a match for blend `g`'s first pair of keys other than the best one, and return it.
fn store_other_match(s: &mut Session, g: NodeId) -> BlendMatch {
    let (_, sp) = keys_and_spec(s, g);
    let best = &sp.matches[0].contours[0];
    let other = BlendMatch { start: (best.start + 1) % 6, ..best.clone() };
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    match &mut doc.node_mut(g).unwrap().kind {
        NodeKind::Blend { spec, .. } => {
            spec.matches = vec![BlendPairMatches { contours: vec![other.clone()], ..sp.matches[0].clone() }];
        }
        _ => panic!("not a blend"),
    }
    other
}

#[test]
fn make_blend_stores_the_start_its_closed_contours_are_matched_to() {
    let mut s = session();
    let (a, b, g) = hexagon_to_circle(&mut s);
    let (keys, sp) = keys_and_spec(&s, g);
    assert_eq!(sp.matches.len(), 1, "one pair of keys");
    assert_eq!(sp.matches[0].keys, [a, b]);
    assert_eq!(sp.matches[0].contours.len(), 1, "one pair of closed contours");
    assert_eq!(sp.matches[0].contours[0].anchors, [6, 4]);
    assert_eq!(sp.matches, best_matches(&keys));
}

#[test]
fn an_added_anchor_saves_the_new_match_for_a_later_resize() {
    let mut s = session();
    let (_, _, g) = hexagon_to_circle(&mut s);
    let kept = store_other_match(&mut s, g);
    let last = id_of(&s.execute("shape.polygon", &json!({"cx": 500, "cy": 100, "radius": 60, "sides": 6})).unwrap());
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [g.0, last.0]})).unwrap());
    let original = keys_and_spec(&s, g).1.matches;
    s.execute("path.insertAnchor", &json!({"id": last.0, "segment": 0, "t": 0.5})).unwrap();
    let (keys, spec) = keys_and_spec(&s, g);
    let mut rematched = best_matches(&keys);
    assert_ne!(rematched[1].layout, original[1].layout);
    rematched[0].contours = vec![kept];
    assert_eq!(spec.matches, rematched, "the anchor edit saves its match immediately");

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(keys_and_spec(&s, g).1.matches, original);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(keys_and_spec(&s, g).1.matches, rematched);

    s.execute("object.transform", &json!({"ids": [g.0], "matrix": [2, 0, 0, 1, 0, 0]})).unwrap();
    let (keys, spec) = keys_and_spec(&s, g);
    assert_eq!(spec.matches, rematched, "the resize keeps the match saved by the anchor edit");
    assert_eq!(vectorcraft_doc::blend::blend_matches(&keys, &spec), rematched);
}

/// Make Blend of two blends keeps the matches of the pairs of keys in each of them.
#[test]
fn make_blend_of_two_blends_keeps_both_blends_matches() {
    let mut s = session();
    let (_, _, g1) = hexagon_to_circle(&mut s);
    let c = id_of(&s.execute("shape.polygon", &json!({"cx": 100, "cy": 300, "radius": 60, "sides": 6})).unwrap());
    let d = id_of(&s.execute("shape.ellipse", &json!({"x": 240, "y": 240, "width": 120, "height": 120})).unwrap());
    let g2 = id_of(&s.execute("object.blend.make", &json!({"ids": [c.0, d.0], "steps": 2})).unwrap());
    let first = store_other_match(&mut s, g1);
    let second = store_other_match(&mut s, g2);
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [g1.0, g2.0]})).unwrap());
    let (keys, sp) = keys_and_spec(&s, g);
    assert_eq!(keys.len(), 4);
    let contours = |i: usize| sp.matches.iter().find(|p| p.keys == [keys[i].id, keys[i + 1].id]).map(|p| p.contours.clone());
    assert_eq!(contours(0), Some(vec![first]), "the first blend's pair keeps its match");
    assert_eq!(contours(2), Some(vec![second]), "the second blend's pair keeps its match");
    assert_eq!(contours(1), Some(best_matches(&keys[1..3])[0].contours.clone()), "the new pair is matched");
}

/// After Reverse Front to Back each pair blends the other way, and its contours are matched again.
#[test]
fn reverse_front_to_back_matches_each_pair_again() {
    let mut s = session();
    let (_, _, g) = hexagon_to_circle(&mut s);
    sel(&mut s, &[g]);
    s.execute("object.blend.reverseFrontToBack", &json!({})).unwrap();
    let (keys, sp) = keys_and_spec(&s, g);
    assert_eq!(sp.matches.first().and_then(|m| m.contours.first()).map(|m| m.anchors), Some([4, 6]));
    assert_eq!(sp.matches, best_matches(&keys));
}

/// A blend that takes in another key keeps the match its own keys were made with, even where the
/// keys would now match elsewhere, and matches the new pair.
#[test]
fn a_blend_taking_more_keys_keeps_its_pairs_matches() {
    let mut s = session();
    let (_, _, g) = hexagon_to_circle(&mut s);
    let kept = store_other_match(&mut s, g);
    let (keys, _) = keys_and_spec(&s, g);
    assert_ne!(Some(kept.start), best_matches(&keys).first().map(|p| p.contours[0].start), "the kept start is not the best one");
    let c = id_of(&s.execute("shape.polygon", &json!({"cx": 500, "cy": 100, "radius": 60, "sides": 5})).unwrap());
    let g2 = id_of(&s.execute("object.blend.make", &json!({"ids": [g.0, c.0]})).unwrap());
    let (keys, sp) = keys_and_spec(&s, g2);
    assert_eq!(keys.len(), 3);
    assert_eq!(sp.matches[0].contours, vec![kept], "the first pair keeps its match");
    assert_eq!(sp.matches[1], best_matches(&keys[1..])[0], "the new pair is matched");
}

/// A start picked for a key in Blend Options matches the pairs it is in again and leaves the
/// other pairs' matches as they are; picking the start it already has records no undo step.
#[test]
fn a_picked_start_matches_its_pairs_again() {
    let mut s = session();
    let (_, _, g) = hexagon_to_circle(&mut s);
    let c = id_of(&s.execute("shape.polygon", &json!({"cx": 500, "cy": 100, "radius": 60, "sides": 6})).unwrap());
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [g.0, c.0]})).unwrap());
    let kept = store_other_match(&mut s, g);
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("object.blend.options", &json!({"id": g.0, "starts": [null, null, 1]})).unwrap();
    let (keys, sp) = keys_and_spec(&s, g);
    assert_eq!(sp.starts, vec![None, None, Some(1)]);
    let picked = vectorcraft_doc::blend::blend_matches(&keys, &BlendSpec { starts: sp.starts.clone(), ..BlendSpec::default() });
    assert_eq!(sp.matches.len(), 2);
    assert_eq!(sp.matches[0].contours, vec![kept], "the other pair keeps its match");
    assert_eq!(sp.matches[1], picked[1], "the pair with the picked start is matched again");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("object.blend.options", &json!({"id": g.0, "starts": [null, null, 1]})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "an unchanged start recorded an undo step");
}

/// `rings` is off for a new blend, set per blend by `object.blend.options` as one undo step (and
/// none when it does not change), refused unless it is a boolean, reported by `object.blend.info`,
/// kept in the native file, and with nothing selected it is what new blends start with.
#[test]
fn rings_is_a_blend_option_new_blends_start_without() {
    let mut s = session();
    let g = make(&mut s, 0.0, json!({}));
    assert!(!spec(&s, g).1.rings, "off by default");
    sel(&mut s, &[g]);
    assert_eq!(s.execute("object.blend.info", &json!({})).unwrap()["rings"], json!(false));
    let depth = s.doc().unwrap().history.undo.len();
    for bad in [json!({"rings": "yes"}), json!({"rings": 1})] {
        assert!(s.execute("object.blend.options", &bad).is_err(), "{bad}");
        assert!(!spec(&s, g).1.rings, "{bad}");
    }
    s.execute("object.blend.options", &json!({"rings": true})).unwrap();
    assert!(spec(&s, g).1.rings);
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1, "one undo step");
    s.execute("object.blend.options", &json!({"rings": true})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1, "no undo step when nothing changes");
    assert_eq!(s.execute("object.blend.info", &json!({})).unwrap()["rings"], json!(true));
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert_eq!(&back.layers, &d.layers);
    let old: BlendSpec = serde_json::from_value(json!({"spacing": {"steps": 4}, "orientation": "alignToPage"})).unwrap();
    assert!(!old.rings && serde_json::to_value(&old).unwrap().get("rings").is_none());
    s.execute("select.none", &json!({})).unwrap();
    s.execute("object.blend.options", &json!({"rings": true})).unwrap();
    assert!(s.prefs.blend_options.is_some_and(|d| d.rings));
    assert_eq!(s.execute("object.blend.info", &json!({})).unwrap()["rings"], json!(true));
    let made = make(&mut s, 100.0, json!({}));
    assert!(spec(&s, made).1.rings, "a new blend takes the setting");
    let off = make(&mut s, 200.0, json!({"rings": false}));
    assert!(!spec(&s, off).1.rings, "an explicit value wins");
}

#[test]
fn adding_keys_keeps_the_blends_rings_option_unless_overridden() {
    let mut s = session();
    let on = make(&mut s, 0.0, json!({"rings": true}));
    let key = rect(&mut s, 200.0, 0.0, 10.0);
    sel(&mut s, &[on, key]);
    let extended = id_of(&s.execute("object.blend.make", &json!({})).unwrap());
    assert!(spec(&s, extended).1.rings, "the blend keeps rings on with the default off");

    let key = rect(&mut s, 300.0, 0.0, 10.0);
    sel(&mut s, &[extended, key]);
    let off = id_of(&s.execute("object.blend.make", &json!({"rings": false})).unwrap());
    assert!(!spec(&s, off).1.rings, "an explicit value turns rings off");

    s.execute("object.blend.options", &json!({"defaults": true, "rings": true})).unwrap();
    let key = rect(&mut s, 400.0, 0.0, 10.0);
    sel(&mut s, &[off, key]);
    let extended = id_of(&s.execute("object.blend.make", &json!({})).unwrap());
    assert!(!spec(&s, extended).1.rings, "the blend keeps rings off with the default on");
}

/// `strokeEdges` is off for a new blend, set per blend by `object.blend.options` as one undo step
/// (and none when it does not change), refused unless it is a boolean, reported by
/// `object.blend.info`, kept in the native file, and with nothing selected it is what new blends
/// start with.
#[test]
fn stroke_edges_is_a_blend_option_new_blends_start_without() {
    let mut s = session();
    let g = make(&mut s, 0.0, json!({}));
    assert!(!spec(&s, g).1.stroke_edges, "off by default");
    sel(&mut s, &[g]);
    assert_eq!(s.execute("object.blend.info", &json!({})).unwrap()["strokeEdges"], json!(false));
    let depth = s.doc().unwrap().history.undo.len();
    assert!(s.execute("object.blend.options", &json!({"strokeEdges": "yes"})).is_err());
    assert!(!spec(&s, g).1.stroke_edges);
    s.execute("object.blend.options", &json!({"strokeEdges": true})).unwrap();
    assert!(spec(&s, g).1.stroke_edges && !spec(&s, g).1.rings);
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1, "one undo step");
    s.execute("object.blend.options", &json!({"strokeEdges": true})).unwrap();
    s.execute("object.blend.options", &json!({"rings": false})).unwrap();
    assert!(spec(&s, g).1.stroke_edges, "a call without it leaves it on");
    assert_eq!(s.doc().unwrap().history.undo.len(), depth + 1, "no undo step when nothing changes");
    assert_eq!(s.execute("object.blend.info", &json!({})).unwrap()["strokeEdges"], json!(true));
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert_eq!(&back.layers, &d.layers);
    let old: BlendSpec = serde_json::from_value(json!({"spacing": {"steps": 4}, "orientation": "alignToPage"})).unwrap();
    assert!(!old.stroke_edges && serde_json::to_value(&old).unwrap().get("strokeEdges").is_none());
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("object.blend.options", &json!({"strokeEdges": 1})).is_err());
    s.execute("object.blend.options", &json!({"strokeEdges": true})).unwrap();
    assert_eq!(s.execute("object.blend.info", &json!({})).unwrap()["strokeEdges"], json!(true));
    let made = make(&mut s, 100.0, json!({}));
    assert!(spec(&s, made).1.stroke_edges, "a new blend takes the setting");
    let off = make(&mut s, 200.0, json!({"strokeEdges": false}));
    assert!(!spec(&s, off).1.stroke_edges, "an explicit value wins");
}

#[test]
fn adding_keys_keeps_the_blends_stroke_edges_option_unless_overridden() {
    let mut s = session();
    let on = make(&mut s, 0.0, json!({"strokeEdges": true}));
    let key = rect(&mut s, 200.0, 0.0, 10.0);
    sel(&mut s, &[on, key]);
    let extended = id_of(&s.execute("object.blend.make", &json!({})).unwrap());
    assert!(spec(&s, extended).1.stroke_edges, "the blend keeps it on with the default off");
    let key = rect(&mut s, 300.0, 0.0, 10.0);
    sel(&mut s, &[extended, key]);
    let off = id_of(&s.execute("object.blend.make", &json!({"strokeEdges": false})).unwrap());
    assert!(!spec(&s, off).1.stroke_edges, "an explicit value turns it off");
}
