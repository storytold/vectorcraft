//! Tests for the cutting commands: Mirror & Cut, Line Cut and Rectangle Cut.

use craft_geom::{FillRule, PathData, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn path(s: &mut Session, pts: &[(f64, f64)], closed: bool) -> NodeId {
    let anchors: Vec<Value> = pts.iter().map(|(x, y)| json!({"x": x, "y": y})).collect();
    id_of(&s.execute("path.create", &json!({"anchors": anchors, "closed": closed})).unwrap())
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

fn ids(v: &Value) -> Vec<NodeId> {
    v["ids"].as_array().unwrap().iter().map(|x| NodeId(x.as_u64().unwrap())).collect()
}

fn geometry(s: &Session, id: NodeId) -> (PathData, FillRule) {
    let n = s.doc().unwrap().doc.node(id).cloned().unwrap();
    match &n.kind {
        NodeKind::Path { path, rule, .. } => (path.clone(), *rule),
        NodeKind::Compound { children, rule } => {
            (PathData::new(children.iter().flat_map(|c| c.path_data().unwrap().subpaths.clone()).collect()), *rule)
        }
        _ => panic!("not a path"),
    }
}

fn area(s: &Session, id: NodeId) -> f64 {
    let (p, r) = geometry(s, id);
    craft_pathops::area(&p, r)
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    geometry(s, id).0.bounds().unwrap()
}

fn near(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(p, q)| (p - q).abs() < 0.05)
}

fn undo_depth(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// How many undo and redo steps the document has.
fn steps(s: &Session) -> (usize, usize) {
    (undo_depth(s), s.doc().unwrap().history.redo.len())
}

/// The object that `command` makes of `params`, selected and without a fill, so that the erasers take an open path as a line.
fn unfilled(s: &mut Session, command: &str, params: &Value) -> NodeId {
    let id = id_of(&s.execute(command, params).unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "none": true})).unwrap();
    select(s, &[id]);
    id
}

/// How many anchors each contour of `id` has.
fn anchor_counts(s: &Session, id: NodeId) -> Vec<usize> {
    geometry(s, id).0.subpaths.iter().map(|sp| sp.anchors.len()).collect()
}

#[test]
fn line_cut_splits_a_shape_in_one_undo_step() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    select(&mut s, &[r]);
    let before = undo_depth(&s);
    let out = s.execute("path.lineCut", &json!({"from": [30, -10], "to": [30, 10]})).unwrap();
    let pieces = ids(&out);
    assert_eq!(pieces.len(), 2);
    let mut areas: Vec<f64> = pieces.iter().map(|id| area(&s, *id)).collect();
    areas.sort_by(f64::total_cmp);
    assert!((areas[0] - 3000.0).abs() < 1.0 && (areas[1] - 7000.0).abs() < 1.0, "{areas:?}");
    // The pieces are selected, and the cut is one undo step.
    assert_eq!(s.doc().unwrap().selection.len(), 2);
    assert_eq!(undo_depth(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!((area(&s, r) - 10_000.0).abs() < 1.0);
}

#[test]
fn line_cut_keeps_compound_holes_and_splits_open_paths() {
    let mut s = session();
    let outer = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    // Wound against the outer rectangle, so the non-zero compound has a hole.
    let hole = path(&mut s, &[(40.0, 40.0), (40.0, 60.0), (60.0, 60.0), (60.0, 40.0)], true);
    select(&mut s, &[outer, hole]);
    let c = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    assert!((area(&s, c) - 9600.0).abs() < 1.0);
    let line = path(&mut s, &[(0.0, 200.0), (100.0, 200.0)], false);
    select(&mut s, &[c, line]);
    // A vertical line at x = 20 misses the hole: the right piece keeps it.
    let out = s.execute("path.lineCut", &json!({"from": [20, 0], "to": [20, 300]})).unwrap();
    let pieces = ids(&out);
    assert_eq!(pieces.len(), 4, "two compound pieces and two line pieces");
    let doc = &s.doc().unwrap().doc;
    let compounds: Vec<NodeId> = pieces.iter().copied().filter(|id| matches!(doc.node(*id).unwrap().kind, NodeKind::Compound { .. })).collect();
    assert_eq!(compounds.len(), 2, "both pieces of a compound path stay compound paths");
    let mut areas: Vec<f64> = compounds.iter().map(|id| area(&s, *id)).collect();
    areas.sort_by(f64::total_cmp);
    assert!((areas[0] - 2000.0).abs() < 1.0 && (areas[1] - 7600.0).abs() < 1.0, "{areas:?}");
    let open: Vec<Rect> = pieces.iter().filter(|id| !compounds.contains(id)).map(|id| bounds(&s, *id)).collect();
    assert!(open.iter().any(|b| (b.x1 - 20.0).abs() < 0.01) && open.iter().any(|b| (b.x0 - 20.0).abs() < 0.01), "{open:?}");
}

#[test]
fn line_cut_that_misses_changes_nothing() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    select(&mut s, &[r]);
    let before = undo_depth(&s);
    let out = s.execute("path.lineCut", &json!({"from": [200, 0], "to": [200, 10]})).unwrap();
    assert!(ids(&out).is_empty());
    assert_eq!(undo_depth(&s), before);
    assert!(s.execute("path.lineCut", &json!({"from": [5, 5], "to": [5, 5]})).is_err());
    assert!(s.execute("path.lineCut", &json!({"from": [5, 5]})).is_err());
}

#[test]
fn rect_cut_rejects_non_numeric_rectangle_elements_without_modifying_art() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    select(&mut s, &[id]);
    let original = bounds(&s, id);
    let history = undo_depth(&s);
    // The old parser dropped the string and used the four remaining values.
    for params in [json!([0, "ignored", 10, 50, 50]), json!([0, 10, 50, null, 50]), json!([0, 10, 50, 50, 5])] {
        assert!(s.execute("path.rectCut", &json!({"rect": params})).is_err());
        assert!(near(bounds(&s, id), original), "failed cut must not change geometry");
        assert_eq!(undo_depth(&s), history, "failed cut must not add undo history");
    }
    // Proper rectangular cuts still work.
    s.execute("path.rectCut", &json!({"rect": [10, 10, 70, 70]})).unwrap();
    assert!(near(bounds(&s, id), Rect::new(10.0, 10.0, 80.0, 80.0)));
}

#[test]
fn rect_cut_crops_to_real_geometry() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let outside = rect(&mut s, 300.0, 300.0, 10.0, 10.0);
    let inside = rect(&mut s, 60.0, 20.0, 10.0, 10.0);
    let line = path(&mut s, &[(0.0, 50.0), (200.0, 50.0)], false);
    select(&mut s, &[a, outside, inside, line]);
    let out = s.execute("path.rectCut", &json!({"rect": [50, 0, 100, 200]})).unwrap();
    assert_eq!(out["removed"], 1);
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(outside).is_none(), "art wholly outside is deleted");
    assert!(matches!(doc.node(a).unwrap().kind, NodeKind::Path { .. }), "no clipping mask");
    assert!(near(bounds(&s, a), Rect::new(50.0, 0.0, 100.0, 100.0)));
    assert!((area(&s, a) - 5000.0).abs() < 1.0);
    assert!(near(bounds(&s, inside), Rect::new(60.0, 20.0, 70.0, 30.0)), "art inside is untouched");
    assert!(near(bounds(&s, line), Rect::new(50.0, 50.0, 150.0, 50.0)));
    // Two corners work too.
    select(&mut s, &[a]);
    s.execute("path.rectCut", &json!({"from": [100, 100], "to": [75, 50]})).unwrap();
    assert!(near(bounds(&s, a), Rect::new(75.0, 50.0, 100.0, 100.0)));
    assert!(s.execute("path.rectCut", &json!({"rect": [0, 0, 0, 10]})).is_err());
    assert!(s.execute("path.rectCut", &json!({"rect": [0, 0, 10]})).is_err());
}

#[test]
fn rect_cut_keeps_a_long_line_through_a_narrow_rectangle() {
    // With 24 even t samples, this straight cubic was sampled at x = 400 and about 412.47,
    // so a narrow rectangle between those points kept nothing of it.
    let mut s = session();
    let line = path(&mut s, &[(300.0, 150.0), (500.0, 150.0)], false);
    select(&mut s, &[line]);
    s.execute("path.rectCut", &json!({"rect": [402, 100, 4, 100]})).unwrap();
    assert!(near(bounds(&s, line), Rect::new(402.0, 150.0, 406.0, 150.0)));
}

#[test]
fn rect_cut_keeps_a_very_long_line_through_a_narrow_rectangle() {
    // The straight cubic has handles on its endpoints, so its 4096 even t samples are about
    // 3.66 pt apart near the midpoint. A 1 pt rectangle between them used to keep nothing.
    let mut s = session();
    let line = path(&mut s, &[(0.0, 150.0), (10000.0, 150.0)], false);
    select(&mut s, &[line]);
    let original = geometry(&s, line);
    let undo = undo_depth(&s);
    assert!(s.execute("path.rectCut", &json!({"rect": [5001, 100, 0, 100]})).is_err());
    assert_eq!(geometry(&s, line), original, "a rejected rectangle keeps the long line");
    assert_eq!(undo_depth(&s), undo);
    s.execute("path.rectCut", &json!({"rect": [-1, 100, 10002, 100]})).unwrap();
    assert_eq!(geometry(&s, line), original, "a containing rectangle keeps the long line");
    assert_eq!(undo_depth(&s), undo);
    s.execute("path.rectCut", &json!({"rect": [5001, 100, 1, 100]})).unwrap();
    assert!(near(bounds(&s, line), Rect::new(5001.0, 150.0, 5002.0, 150.0)), "{:?}", bounds(&s, line));
    assert_eq!(undo_depth(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(geometry(&s, line), original, "undo restores the long line");
}

#[test]
fn mirror_cut_makes_a_symmetric_shape() {
    let mut s = session();
    // A right triangle: mirrored at x = 50 keeping the left, it becomes a house-like pentagon.
    let t = path(&mut s, &[(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)], true);
    select(&mut s, &[t]);
    let out = s.execute("path.mirrorCut", &json!({"axis": "vertical", "from": [50, 0]})).unwrap();
    assert_eq!(ids(&out), vec![t]);
    let (pd, _) = geometry(&s, t);
    assert_eq!(pd.subpaths.len(), 1, "both halves are joined into one closed path");
    assert!(pd.subpaths[0].closed);
    assert!((area(&s, t) - 7500.0).abs() < 1.0);
    assert!(near(bounds(&s, t), Rect::new(0.0, 0.0, 100.0, 100.0)));
    // Keeping the right half instead.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("path.mirrorCut", &json!({"axis": "vertical", "from": [50, 0], "keep": "right"})).unwrap();
    assert!((area(&s, t) - 2500.0).abs() < 1.0);
    assert!(near(bounds(&s, t), Rect::new(0.0, 0.0, 100.0, 50.0)));
}

#[test]
fn mirror_cut_axes_and_sides() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 40.0, 100.0);
    let gone = rect(&mut s, 300.0, 0.0, 10.0, 10.0);
    select(&mut s, &[a, gone]);
    // A free axis at x = 50 (drawn upward): art on the discarded side is deleted.
    let out = s.execute("path.mirrorCut", &json!({"axis": "free", "from": [50, 100], "to": [50, 0], "keep": "left"})).unwrap();
    assert_eq!(out["removed"], 1);
    assert!(s.doc().unwrap().doc.node(gone).is_none());
    // Wholly on the kept side: the shape and its reflection, one object.
    let (pd, _) = geometry(&s, a);
    assert_eq!(pd.subpaths.len(), 2);
    assert!(near(bounds(&s, a), Rect::new(0.0, 0.0, 100.0, 100.0)));
    // A horizontal axis through the selection's centre keeps the top by default.
    let b = rect(&mut s, 0.0, 200.0, 100.0, 60.0);
    select(&mut s, &[b]);
    s.execute("path.mirrorCut", &json!({"axis": "horizontal"})).unwrap();
    assert!(near(bounds(&s, b), Rect::new(0.0, 200.0, 100.0, 260.0)));
    assert!(s.execute("path.mirrorCut", &json!({"axis": "vertical", "keep": "top"})).is_err());
    assert!(s.execute("path.mirrorCut", &json!({"axis": "diagonal"})).is_err());
    assert!(s.execute("path.mirrorCut", &json!({"axis": "free", "from": [1, 1], "to": [1, 1]})).is_err());
}

#[test]
fn mirror_cut_closes_an_open_half() {
    let mut s = session();
    let p = path(&mut s, &[(50.0, 0.0), (0.0, 50.0), (50.0, 100.0)], false);
    select(&mut s, &[p]);
    s.execute("path.mirrorCut", &json!({"axis": "vertical", "from": [50, 0]})).unwrap();
    let (pd, _) = geometry(&s, p);
    assert_eq!(pd.subpaths.len(), 1);
    assert!(pd.subpaths[0].closed);
    assert_eq!(pd.subpaths[0].anchors.len(), 4);
    assert!(near(bounds(&s, p), Rect::new(0.0, 0.0, 100.0, 100.0)));
}

/// Line Cut across a clip group whose clipping path is a compound path keeps every piece of the
/// compound path in the clipping path, so the art each piece clips stays visible.
#[test]
fn line_cut_keeps_a_compound_clipping_path_whole() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 300.0, 300.0);
    s.execute("paint.setFill", &json!({"ids": [art.0], "color": "#0000ff"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [art.0], "none": true})).unwrap();
    let left = rect(&mut s, 50.0, 50.0, 90.0, 200.0);
    let right = rect(&mut s, 160.0, 50.0, 90.0, 200.0);
    select(&mut s, &[left, right]);
    let mask = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    select(&mut s, &[art, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(&mut s, &[group]);
    let before = undo_depth(&s);
    s.execute("path.lineCut", &json!({"from": [0, 150], "to": [300, 150]})).unwrap();
    assert_eq!(undo_depth(&s), before + 1);
    let doc = &s.doc().unwrap().doc;
    let children: Vec<NodeId> = doc.node(group).unwrap().children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(children.len(), 3, "the mask and the two pieces of the art: {children:?}");
    assert_eq!(children.last(), Some(&mask), "the mask stays on top");
    assert_eq!(doc.node(group).unwrap().clipping_path().map(|n| n.id), Some(mask), "the compound path stays the clipping path");
    assert!(matches!(&doc.node(mask).unwrap().kind, NodeKind::Compound { children, .. } if children.len() == 4), "every piece stays in the mask");
    let image = vectorcraft_render::Renderer::new().render(doc, 300, 300, craft_geom::Affine::IDENTITY, &Default::default());
    for (x, y) in [(100, 100), (100, 200), (200, 100), (200, 200)] {
        assert_eq!(image.pixel(x, y), [0, 0, 255, 255], "clipped art shows at ({x}, {y})");
    }
    for (x, y) in [(150, 100), (20, 20), (280, 280)] {
        assert_eq!(image.pixel(x, y)[3], 0, "nothing shows outside the mask at ({x}, {y})");
    }
}

/// Blue art clipped by the open path `d`: the group, the art and the clipping path, which is selected.
fn open_mask(s: &mut Session, d: &str) -> [NodeId; 3] {
    let art = rect(s, 0.0, 0.0, 300.0, 300.0);
    let mask = id_of(&s.execute("path.create", &json!({ "d": d })).unwrap());
    select(s, &[art, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    select(s, &[mask]);
    [group, art, mask]
}

/// Every command that cuts a path into pieces keeps those of a clipping path in it: a piece beside it would be clipped art.
#[test]
fn cut_commands_keep_the_pieces_of_a_clipping_path_in_it() {
    let anchor = |mask: NodeId, i: usize| json!({"items": [{"id": mask.0, "anchors": [[0, i]]}]});
    for command in ["path.split", "path.cutAtAnchors", "path.deleteAnchors", "addon.pathtools.divideDashes"] {
        let mut s = session();
        let [group, art, mask] = open_mask(&mut s, "M50 50L150 50L250 50L250 250L50 250");
        let params = match command {
            "path.split" => json!({"id": mask.0, "anchor": 2}),
            "addon.pathtools.divideDashes" => json!({"dash": 60, "gap": 10}),
            _ => {
                s.execute("select.anchorsMany", &anchor(mask, 2)).unwrap();
                json!({})
            }
        };
        let before = undo_depth(&s);
        s.execute(command, &params).unwrap();
        assert_eq!(undo_depth(&s), before + 1, "{command}");
        let doc = &s.doc().unwrap().doc;
        let children: Vec<NodeId> = doc.node(group).unwrap().children().unwrap().iter().map(|n| n.id).collect();
        assert_eq!(children, [art, mask], "{command}: no piece beside the mask");
        assert_eq!(doc.node(group).unwrap().clipping_path().map(|n| n.id), Some(mask), "{command}");
        assert!(geometry(&s, mask).0.subpaths.len() > 1, "{command}: the pieces are subpaths of the mask");
    }
}

/// A blend of path `d` and a triangle far to its right: the key that `d` makes, selected.
fn blend_key(s: &mut Session, d: &str) -> NodeId {
    let [key, other] = [d, "M600 100L620 100L620 120Z"].map(|d| id_of(&s.execute("path.create", &json!({"d": d})).unwrap()));
    s.execute("object.blend.make", &json!({"ids": [key.0, other.0], "steps": 1})).unwrap();
    select(s, &[key]);
    key
}

/// The areas of the contours of `id`, sorted.
fn contour_areas(s: &Session, id: NodeId) -> Vec<f64> {
    let mut areas: Vec<f64> = geometry(s, id).0.subpaths.iter().map(|sp| sp.area().abs()).collect();
    areas.sort_by(f64::total_cmp);
    areas
}

/// Line Cut and Rectangle Cut leave the pieces of earlier cuts in a key of a blend apart.
#[test]
fn later_cuts_keep_the_pieces_of_a_blend_key_apart() {
    let line = |x: i32| ("path.lineCut", json!({"from": [x, 0], "to": [x, 10]}));
    let knife = ("path.knife", json!({"points": [[130, 90], [130, 210]]}));
    // Cuts out the rectangle from (140, 150) to (160, 180).
    let loop_cut = ("path.knife", json!({"points": [[90, 150], [160, 150], [160, 180], [140, 180], [140, 120]]}));
    let crop = ("path.rectCut", json!({"rect": [110, 110, 60, 60]}));
    let left_part = ("path.rectCut", json!({"rect": [90, 90, 40, 120]}));
    let square = "M100 100H200V200H100Z";
    let reversed = "M100 100V200H200V100Z";
    for (d, cuts, want) in [
        (square, vec![knife.clone(), line(170)], vec![3000.0, 3000.0, 4000.0]),
        (square, vec![line(130), line(170)], vec![3000.0, 3000.0, 4000.0]),
        (square, vec![line(130), crop], vec![1200.0, 2400.0]),
        (square, vec![knife, left_part], vec![3000.0]),
        // The piece cut out, the hole it leaves in the middle strip, and the three strips.
        (reversed, vec![loop_cut, line(120), line(170)], vec![600.0, 600.0, 2000.0, 3000.0, 5000.0]),
    ] {
        let mut s = session();
        let key = blend_key(&mut s, d);
        for (command, params) in &cuts {
            s.execute(command, params).unwrap();
        }
        let areas = contour_areas(&s, key);
        assert_eq!(areas.len(), want.len(), "{cuts:?}: {areas:?}");
        for (got, want) in areas.iter().zip(&want) {
            assert!((got - want).abs() < 1e-3, "{cuts:?}: {areas:?}");
        }
    }
}

/// A line along the edge that two pieces of a key share splits neither of them.
#[test]
fn line_cut_along_an_earlier_cut_changes_nothing() {
    // Upright, and at an angle, where the ends of the shared edge are rounded.
    for cut in [json!({"from": [130, 0], "to": [130, 10]}), json!({"from": [90, 95], "to": [207, 211]})] {
        let mut s = session();
        let key = blend_key(&mut s, "M100 100H200V200H100Z");
        s.execute("path.lineCut", &cut).unwrap();
        let (before, undo) = (geometry(&s, key), undo_depth(&s));
        assert_eq!(before.0.subpaths.len(), 2, "{cut}");
        let out = s.execute("path.lineCut", &cut).unwrap();
        assert!(ids(&out).is_empty(), "{cut}: {out}");
        assert_eq!((geometry(&s, key), undo_depth(&s)), (before, undo), "{cut}");
    }
}

/// Mirror & Cut joins the kept half and its reflection into one shape, so it unites the pieces of an earlier cut.
#[test]
fn mirror_cut_joins_the_pieces_of_a_blend_key() {
    let mut s = session();
    let key = blend_key(&mut s, "M100 100H200V200H100Z");
    s.execute("path.lineCut", &json!({"from": [130, 0], "to": [130, 10]})).unwrap();
    s.execute("path.mirrorCut", &json!({"axis": "vertical", "from": [150, 0]})).unwrap();
    let areas = contour_areas(&s, key);
    assert!(areas.len() == 1 && (areas[0] - 10_000.0).abs() < 1e-3, "{areas:?}");
}

/// The pieces of a compound clipping path stay apart through a second Line Cut and a Rectangle Cut.
#[test]
fn later_cuts_keep_the_pieces_of_a_compound_clipping_path_apart() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 300.0, 300.0);
    let sides = [50.0, 160.0].map(|x| rect(&mut s, x, 50.0, 90.0, 200.0));
    select(&mut s, &sides);
    let mask = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    select(&mut s, &[art, mask]);
    let group = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    for (command, params, want) in [
        ("path.lineCut", json!({"from": [0, 150], "to": [300, 150]}), [100.0; 4].to_vec()),
        ("path.lineCut", json!({"from": [0, 100], "to": [300, 100]}), vec![50.0, 50.0, 50.0, 50.0, 100.0, 100.0]),
        ("path.rectCut", json!({"rect": [0, 0, 300, 200]}), vec![50.0; 6]),
    ] {
        select(&mut s, &[group]);
        s.execute(command, &params).unwrap();
        // Every piece is 90 pt wide.
        let heights: Vec<f64> = contour_areas(&s, mask).iter().map(|area| area / 90.0).collect();
        assert_eq!(heights.len(), want.len(), "{command}: {heights:?}");
        assert!(heights.iter().zip(&want).all(|(got, want)| (got - want).abs() < 1e-3), "{command}: {heights:?}");
    }
}

/// The same cut made again keeps the document, the selection and the undo and redo steps.
#[test]
fn a_cut_made_again_changes_nothing() {
    let curve = "M20 30C80 10 90 150 180 120";
    let closed = "M20 60C40 0 150 10 170 80C190 160 60 180 20 60Z";
    let two = "M10 10L100 40M10 60C40 20 80 90 100 60";
    let drag = json!([[90, 0], [100, 200]]);
    for (d, command, params) in [
        (curve, "path.lineCut", json!({"from": [60, 0], "to": [100, 200]})),
        (two, "path.lineCut", json!({"from": [50, 0], "to": [61, 100]})),
        (two, "path.rectCut", json!({"rect": [30, 0, 40, 200]})),
        (curve, "path.mirrorCut", json!({"axis": "free", "from": [60, 0], "to": [100, 200]})),
        (two, "path.mirrorCut", json!({"axis": "free", "from": [50, 0], "to": [61, 100]})),
        ("M20 30L180 120", "path.mirrorCut", json!({"axis": "vertical", "from": [90.3, 0]})),
        // Both ends are on the axis, so the first cut closes the path and the second one cuts a filled shape.
        ("M60 20C10 60 30 140 80 190", "path.mirrorCut", json!({"axis": "free", "from": [60, 20], "to": [80, 190]})),
        // The second cut can leave a short segment along the axis at each end of the filled shape.
        ("M50.5 0C49.5 0 49.5 100 50.5 100", "path.mirrorCut", json!({"axis": "vertical", "from": [50, 0], "keep": "left"})),
        (closed, "path.mirrorCut", json!({"axis": "free", "from": [60, 0], "to": [100, 200]})),
        (closed, "path.mirrorCut", json!({"axis": "free", "from": [10, 40], "to": [180, 110]})),
        (curve, "path.eraseSegments", json!({"points": drag, "width": 8})),
        (closed, "path.eraseSegments", json!({"points": drag, "width": 8})),
        (two, "path.eraseSegments", json!({"points": drag, "width": 8})),
        (curve, "path.eraseRegion", json!({"points": drag, "size": 10})),
        (two, "path.eraseRegion", json!({"rect": [50, 0, 20, 200]})),
    ] {
        let mut s = session();
        unfilled(&mut s, "path.create", &json!({"d": d}));
        let whole = s.doc().unwrap().doc.clone();
        s.execute(command, &params).unwrap();
        assert!(!s.doc().unwrap().same_content(&whole), "{command} {params} cuts {d}");
        s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        let st = s.doc().unwrap();
        let (cut, selected, count) = (st.doc.clone(), st.selection.objects.clone(), steps(&s));
        assert_eq!(count.1, 1, "the move can be redone");
        s.execute(command, &params).unwrap();
        let st = s.doc().unwrap();
        assert!(st.same_content(&cut), "{command} {params} on {d}");
        assert_eq!((&st.selection.objects, steps(&s)), (&selected, count), "{command} {params} on {d}");
    }
}

#[test]
fn rect_cut_trims_a_short_open_path_to_the_edge() {
    let mut s = session();
    let id = unfilled(&mut s, "path.create", &json!({"d": "M10 20L10.00008 20"}));
    let params = json!({"rect": [10.00005, 0, 50, 50]});
    let before = undo_depth(&s);
    s.execute("path.rectCut", &params).unwrap();
    let outline = geometry(&s, id);
    let anchors = &outline.0.subpaths[0].anchors;
    assert_eq!(anchors.len(), 2);
    assert!((anchors[0].p.x - 10.00005).abs() <= 2e-9, "{:?}", anchors[0].p);
    assert_eq!(anchors[1].p.x, 10.00008);
    assert_eq!(undo_depth(&s), before + 1);
    let st = s.doc().unwrap();
    let (cut, selected, count) = (st.doc.clone(), st.selection.objects.clone(), steps(&s));
    s.execute("path.rectCut", &params).unwrap();
    let st = s.doc().unwrap();
    assert!(st.same_content(&cut));
    assert_eq!((&st.selection.objects, steps(&s)), (&selected, count));
}

#[test]
fn mirror_cut_keeps_an_open_path_near_the_axis_apart_from_its_reflection() {
    let mut s = session();
    let id = unfilled(&mut s, "path.create", &json!({"d": "M49.9995 20L49.9995 200"}));
    let params = json!({"axis": "vertical", "from": [50, 0], "keep": "left"});
    let before = undo_depth(&s);
    s.execute("path.mirrorCut", &params).unwrap();
    let (outline, _) = geometry(&s, id);
    assert_eq!(outline.subpaths.len(), 2);
    for (sp, x) in outline.subpaths.iter().zip([49.9995, 50.0005]) {
        assert!(!sp.closed);
        assert_eq!(sp.anchors.len(), 2);
        assert!(sp.anchors.iter().all(|a| (a.p.x - x).abs() <= 1e-9));
    }
    assert_eq!(undo_depth(&s), before + 1);
    let st = s.doc().unwrap();
    let (cut, selected, count) = (st.doc.clone(), st.selection.objects.clone(), steps(&s));
    s.execute("path.mirrorCut", &params).unwrap();
    let st = s.doc().unwrap();
    assert!(st.same_content(&cut));
    assert_eq!((&st.selection.objects, steps(&s)), (&selected, count));
}

#[test]
fn mirror_cut_joins_a_near_axis_open_path_at_its_end_on_the_axis() {
    let mut s = session();
    let id = unfilled(&mut s, "path.create", &json!({"d": "M49.9995 20L50 30"}));
    let params = json!({"axis": "vertical", "from": [50, 0], "keep": "left"});
    s.execute("path.mirrorCut", &params).unwrap();
    let (outline, _) = geometry(&s, id);
    assert_eq!(outline.subpaths.len(), 1);
    let sp = &outline.subpaths[0];
    assert!(!sp.closed);
    assert_eq!(sp.anchors.len(), 3);
    let join = sp.anchors[1].p;
    assert_eq!((join.x, join.y), (50.0, 30.0));
    assert!(sp.anchors[0].p.x < join.x && join.x < sp.anchors[2].p.x);
    let st = s.doc().unwrap();
    let (cut, selected, count) = (st.doc.clone(), st.selection.objects.clone(), steps(&s));
    s.execute("path.mirrorCut", &params).unwrap();
    let st = s.doc().unwrap();
    assert!(st.same_content(&cut));
    assert_eq!((&st.selection.objects, steps(&s)), (&selected, count));
}

/// A path that lies on the cutting line is not split by it, and one on the axis is its own reflection.
#[test]
fn a_path_on_the_line_of_the_cut_stays_as_it_is() {
    // The distances of points on a slanted line from that line are rounding errors on either side.
    let slanted = json!({"axis": "free", "from": [10, 10], "to": [97, 61.3]});
    for (d, command, params) in [
        ("M10 10L97 61.3", "path.lineCut", json!({"from": [10, 10], "to": [97, 61.3]})),
        ("M10 10L97 61.3", "path.lineCut", json!({"from": [97, 61.3], "to": [10, 10]})),
        ("M10 10L97 61.3", "path.mirrorCut", slanted),
        ("M50.1 20L50.1 200", "path.mirrorCut", json!({"axis": "vertical", "from": [50.1, 0]})),
    ] {
        let mut s = session();
        let id = unfilled(&mut s, "path.create", &json!({"d": d}));
        let (whole, before) = (geometry(&s, id), undo_depth(&s));
        let out = s.execute(command, &params).unwrap();
        assert_eq!((geometry(&s, id), undo_depth(&s)), (whole, before), "{command} {params}");
        assert_eq!(out["removed"], 0, "{command} {params}");
        // A line cut names only the objects that it splits.
        let named = if command == "path.mirrorCut" { vec![id] } else { vec![] };
        assert_eq!(ids(&out), named, "{command} {params}");
    }
}

/// The halves meet in the same points on the axis, so they become one contour also where those points are rounded.
#[test]
fn mirror_cut_joins_both_halves_across_a_slanted_axis() {
    let triangle = json!({"cx": 120, "cy": 90, "radius": 44, "sides": 3});
    let frame = json!({"x": 30, "y": 40, "width": 140, "height": 90});
    for (command, params, from, to) in [
        ("shape.polygon", triangle.clone(), [60, 0], [100, 200]),
        ("shape.polygon", triangle, [90, 0], [140, 200]),
        ("shape.ellipse", frame.clone(), [60, 0], [140, 200]),
        ("shape.rectangle", frame, [60, 0], [140, 200]),
    ] {
        let mut s = session();
        let id = unfilled(&mut s, command, &params);
        s.execute("path.mirrorCut", &json!({"axis": "free", "from": from, "to": to})).unwrap();
        assert_eq!(anchor_counts(&s, id).len(), 1, "{command} {params} across {from:?} to {to:?}");
    }
}

/// An open path and its reflection share one anchor on the axis, and a straight one gets no handles there, however often
/// it is cut.
#[test]
fn mirror_cut_adds_one_anchor_to_an_open_path_at_the_axis() {
    for (d, handles) in [("M20 30L180 120", false), ("M20 30C80 10 90 150 180 120", true)] {
        for params in [json!({"axis": "vertical", "from": [90.3, 0]}), json!({"axis": "free", "from": [60, 0], "to": [100, 200]})] {
            let mut s = session();
            let id = unfilled(&mut s, "path.create", &json!({"d": d}));
            for turn in 1..=3 {
                s.execute("path.mirrorCut", &params).unwrap();
                assert_eq!(anchor_counts(&s, id), [3], "{d} {params}, run {turn}");
                let joint = geometry(&s, id).0.subpaths[0].anchors[1];
                assert_eq!((joint.has_in(), joint.has_out()), (handles, handles), "{d} {params}, run {turn}");
            }
        }
    }
}

/// Of several objects, one that is its own reflection already keeps its outline. It stays selected and among the ids.
#[test]
fn mirror_cut_keeps_an_object_that_is_its_own_reflection() {
    let mut s = session();
    let params = json!({"axis": "vertical", "from": [90.3, 0]});
    let done = unfilled(&mut s, "path.create", &json!({"d": "M20 60C40 0 150 10 170 80C190 160 60 180 20 60Z"}));
    s.execute("path.mirrorCut", &params).unwrap();
    let outline = geometry(&s, done);
    let other = path(&mut s, &[(40.0, 200.0), (120.0, 220.0), (40.0, 260.0)], true);
    select(&mut s, &[done, other]);
    let before = undo_depth(&s);
    let out = s.execute("path.mirrorCut", &params).unwrap();
    assert_eq!((ids(&out), &out["removed"]), (vec![done, other], &json!(0)));
    assert_eq!(s.doc().unwrap().selection.objects, [done, other]);
    assert_eq!((geometry(&s, done), undo_depth(&s)), (outline, before + 1));
    assert!(near(bounds(&s, other), Rect::new(40.0, 200.0, 140.6, 260.0)), "{:?}", bounds(&s, other));
}

#[test]
fn cut_commands_need_paths() {
    let mut s = session();
    assert!(s.execute("path.lineCut", &json!({"from": [0, 0], "to": [1, 1]})).is_err(), "nothing selected");
    let t = id_of(&s.execute("text.create", &json!({"x": 10, "y": 10, "text": "A"})).unwrap());
    select(&mut s, &[t]);
    assert!(s.execute("path.lineCut", &json!({"from": [0, 0], "to": [1, 1]})).is_err());
}

mod tools {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

    use super::*;
    use crate::tooling::ViewInfo;

    fn view() -> ViewInfo {
        ViewInfo { smart_guides: false, ..Default::default() }
    }

    fn press(s: &mut Session, kind: PointerKind, x: f64, y: f64) {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(Mods::default()), view()).unwrap();
    }

    #[test]
    fn line_cut_tool_previews_live_and_commits_one_step() {
        let mut s = session();
        let r = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        select(&mut s, &[r]);
        let before = undo_depth(&s);
        s.select_tool("lineCut", view()).unwrap();
        press(&mut s, PointerKind::Down, 50.0, -20.0);
        press(&mut s, PointerKind::Drag, 50.0, 40.0);
        // The preview already shows the cut.
        assert!(s.in_interaction());
        assert_eq!(s.doc().unwrap().selection.len(), 2);
        press(&mut s, PointerKind::Drag, 50.0, 120.0);
        press(&mut s, PointerKind::Up, 50.0, 120.0);
        assert!(!s.in_interaction());
        assert_eq!(undo_depth(&s), before + 1);
        assert_eq!(s.journal.last().map(|j| j.0.as_str()), Some("path.lineCut"));
        assert!((area(&s, r) - 5000.0).abs() < 1.0);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!((area(&s, r) - 10_000.0).abs() < 1.0);
    }

    #[test]
    fn rect_and_mirror_tools_cut_and_escape_restores() {
        let mut s = session();
        let r = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        select(&mut s, &[r]);
        s.select_tool("rectCut", view()).unwrap();
        press(&mut s, PointerKind::Down, 50.0, 50.0);
        press(&mut s, PointerKind::Drag, 150.0, 150.0);
        assert!(near(bounds(&s, r), Rect::new(50.0, 50.0, 100.0, 100.0)));
        s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        assert!(!s.in_interaction());
        assert!(near(bounds(&s, r), Rect::new(0.0, 0.0, 100.0, 100.0)));
        // Mirror & Cut with a vertical axis placed by a click at x = 80.
        s.select_tool("mirrorCut", view()).unwrap();
        s.set_tool_option("axis", &json!("vertical"));
        press(&mut s, PointerKind::Down, 80.0, 50.0);
        press(&mut s, PointerKind::Up, 80.0, 50.0);
        assert!(near(bounds(&s, r), Rect::new(0.0, 0.0, 160.0, 100.0)));
        assert_eq!(s.journal.last().map(|j| j.0.as_str()), Some("path.mirrorCut"));
    }
}
