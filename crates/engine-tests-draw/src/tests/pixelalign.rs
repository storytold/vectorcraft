//! Transform panel › Align to Pixel Grid (`object.setPixelAligned`): a pixel-aligned path keeps its
//! horizontal and vertical segments on the pixel grid through transforms.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

fn new_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

/// A closed path from SVG path data `d`, selected, with a stroke of `weight` points.
fn path(s: &mut Session, d: &str, weight: f64) -> u64 {
    let id = s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("stroke.set", &json!({"weight": weight})).unwrap();
    id
}

/// The anchor points of path object `id`, every subpath's in order.
fn points(s: &Session, id: u64) -> Vec<(f64, f64)> {
    let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
    n.path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
}

fn aligned(s: &Session, id: u64) -> bool {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().pixel_aligned
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Whether every coordinate is a whole number of points (within rounding error).
fn whole(points: &[(f64, f64)]) -> bool {
    points.iter().all(|(x, y)| (x - x.round()).abs() < 1e-9 && (y - y.round()).abs() < 1e-9)
}

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
}

/// Turning it on sets the property and snaps the path's horizontal and vertical edges to whole
/// points, in one undo step; turning it on again changes nothing and makes no undo step; undo
/// puts the path and the property back.
#[test]
fn turning_it_on_snaps_the_path_in_one_undo_step() {
    let mut s = new_doc();
    let id = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let before = points(&s, id);
    let steps = undo_len(&s);
    let r = s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    assert_eq!(r["ids"], json!([id]));
    assert!(aligned(&s, id));
    assert_eq!(points(&s, id), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
    assert_eq!(undo_len(&s), steps + 1);
    let r = s.execute("object.setPixelAligned", &json!({"ids": [id]})).unwrap();
    assert_eq!(r["ids"], json!([]));
    assert_eq!(undo_len(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!aligned(&s, id));
    assert_eq!(points(&s, id), before);
    // An odd stroke weight centered on the path puts the edges on half points, and the stroke
    // weight becomes whole.
    s.execute("stroke.set", &json!({"weight": 1.2})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    assert_eq!(points(&s, id), [(10.5, 20.5), (40.5, 20.5), (40.5, 30.5), (10.5, 30.5)]);
    assert_eq!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke_width(), 1.0);
    // Off keeps the geometry.
    s.execute("object.setPixelAligned", &json!({"on": false})).unwrap();
    assert!(!aligned(&s, id));
    assert_eq!(points(&s, id), [(10.5, 20.5), (40.5, 20.5), (40.5, 30.5), (10.5, 30.5)]);
}

/// A pixel-aligned path stays on the pixel grid after a fractional move, a scale, a rotation about
/// a fractional point, a reflection, Transform Each and a move of its group; one that is not
/// moves exactly as before.
#[test]
fn it_stays_aligned_through_transforms() {
    let mut s = new_doc();
    let id = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    let other = path(&mut s, "M10 121 L41 121 L41 130 L10 130 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [id]})).unwrap();
    s.execute("select.set", &json!({"ids": [id, other]})).unwrap();
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.45})).unwrap();
    assert_eq!(points(&s, id), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
    assert!(close(points(&s, other)[0], (10.3, 121.45)), "{:?}", points(&s, other));
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    for (cmd, p) in [
        ("object.move", json!({"dx": 5.7, "dy": -2.2})),
        ("object.scale", json!({"sx": 133, "sy": 71})),
        ("object.rotate", json!({"angle": 90, "origin": [20.2, 20.7]})),
        ("object.reflect", json!({"axis": "horizontal", "origin": [0.3, 0.3]})),
        ("object.transformEach", json!({"moveH": 0.4, "moveV": 0.35})),
        ("object.setBounds", json!({"width": 17.3})),
    ] {
        s.execute(cmd, &p).unwrap();
        let pts = points(&s, id);
        assert!(whole(&pts), "{cmd}: {pts:?}");
        let xs: Vec<f64> = pts.iter().map(|p| p.0).collect();
        assert!(xs.iter().any(|x| (x - xs[0]).abs() >= 1.0), "{cmd}: the path collapsed: {pts:?}");
    }
    // In a group that moves.
    s.execute("select.set", &json!({"ids": [id, other]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let before = points(&s, other);
    s.execute("object.move", &json!({"dx": 0.25, "dy": 0.0})).unwrap();
    assert!(whole(&points(&s, id)), "{:?}", points(&s, id));
    assert!(close(points(&s, other)[0], (before[0].0 + 0.25, before[0].1)));
}

/// A width or height given to `object.setBounds` (the Transform fields) that is not a whole number
/// of points gives a pixel-aligned path the whole size nearest it, with and without Use Preview
/// Bounds, about the reference point. Snapping each edge on its own gave 2 mm (5.67 pt) as 5 pt.
/// An aligned ellipse, which has no straight segments to snap, takes the size as given.
#[test]
fn set_bounds_gives_a_pixel_aligned_path_the_nearest_whole_size() {
    let width = |s: &Session, id: u64| s.transform_box(&[NodeId(id)]).unwrap().rect.width();
    for (preview, asked, got) in [(false, 5.669_291, 6.0), (false, 6.4, 6.0), (true, 5.669_291, 6.0), (true, 7.2, 7.0)] {
        let mut s = new_doc();
        let id = path(&mut s, "M10.5 20.5 L13.5 20.5 L13.5 40.5 L10.5 40.5 Z", 1.0);
        s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
        s.execute("object.setBounds", &json!({"width": asked, "reference": 4})).unwrap();
        assert!((width(&s, id) - got).abs() < 1e-9, "preview {preview}, {asked}: {}", width(&s, id));
        let pts = points(&s, id);
        assert!(pts.iter().all(|(x, y)| (x - x.floor() - 0.5).abs() < 1e-9 && (y - y.floor() - 0.5).abs() < 1e-9), "{pts:?}");
        // About the center: it stays within half a point of where it was.
        let centre = (pts[0].0 + pts[1].0) / 2.0;
        assert!((centre - 12.0).abs() <= 0.5 + 1e-9, "preview {preview}, {asked}: centre {centre}");
    }
    // With `proportional`, the height follows the whole width: 3 × 20 pt scaled to 6 pt wide is 40 pt tall.
    let mut s = new_doc();
    let id = path(&mut s, "M10.5 20.5 L13.5 20.5 L13.5 40.5 L10.5 40.5 Z", 1.0);
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("object.setBounds", &json!({"width": 5.669_291, "proportional": true})).unwrap();
    let r = s.transform_box(&[NodeId(id)]).unwrap().rect;
    assert!((r.width() - 6.0).abs() < 1e-9 && (r.height() - 40.0).abs() < 1e-9, "{r:?}");
    let mut s = new_doc();
    let id = s.execute("shape.ellipse", &json!({"x": 10.2, "y": 20.3, "width": 3.1, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [id]})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.setBounds", &json!({"width": 5.669_291})).unwrap();
    assert!((width(&s, id) - 5.669_291).abs() < 1e-9, "{}", width(&s, id));
}

#[test]
fn bounds_warn_only_when_aligned_ellipse_art_snaps() {
    let mut s = new_doc();
    let id = s.execute("shape.ellipse", &json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    let move_right = json!({"basis": "page", "reference": 0, "x": 10.25});
    let resize = json!({"basis": "page", "reference": 0, "width": 45.0, "proportional": true, "strokes": true});

    let moved = s.execute("object.setBounds", &move_right).unwrap();
    assert!(moved.get("warning").is_none(), "{moved}");
    assert!((s.selection_page_bounds().unwrap().x0 - 10.25).abs() < 1e-9);

    // A stored weight without paint can round without changing the drawn ellipse.
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    s.begin_interaction("Transform").unwrap();
    let preview = s.preview("object.setBounds", &resize).unwrap();
    assert!(preview.get("warning").is_none(), "{preview}");
    assert!((s.selection_page_bounds().unwrap().width() - 45.0).abs() < 1e-9);
    let stroke = s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke().unwrap();
    assert!(stroke.paint.is_none() && stroke.width == 5.0);
    s.cancel_interaction().unwrap();

    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let moved = s.execute("object.setBounds", &json!({"basis": "page", "reference": 0, "x": 10.5})).unwrap();
    assert!(moved.get("warning").is_none(), "{moved}");
    let resized = s.execute("object.setBounds", &resize).unwrap();
    assert!(resized["warning"].is_string(), "{resized}");
    assert_eq!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke_width(), 5.0);
}

#[test]
fn page_bounds_ignore_a_live_star_snap_with_unchanged_bounds() {
    let mut s = new_doc();
    let id = s.execute("shape.star", &json!({"cx": 100, "cy": 100, "radius1": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    let p = points(&s, id);
    // Make the first edge horizontal. Its height is strictly inside the star's bounds.
    let angle = (p[1].1 - p[0].1).atan2(p[1].0 - p[0].0);
    let xf = craft_geom::Affine::rotate_about(-angle, craft_geom::Point::new(100.0, 100.0));
    s.execute("object.transform", &json!({"matrix": xf.as_coeffs()})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let before = points(&s, id);
    let b = s.selection_page_bounds().unwrap();
    assert!((before[0].1 - before[1].1).abs() < 1e-9 && b.y0 < before[0].1 && before[0].1 < b.y1);
    let dy = before[0].1.round() + 0.25 - before[0].1;
    let reply = s.execute("object.setBounds", &json!({"basis": "page", "reference": 0, "y": b.y0 + dy})).unwrap();
    assert!(before.iter().zip(points(&s, id)).all(|(&(x, y), after)| close((x, y + dy), after)));
    assert!(reply.get("warning").is_none(), "{reply}");
}

#[test]
fn bounds_warning_follows_the_resulting_segments_in_a_compound() {
    let mut s = new_doc();
    let diagonal = path(&mut s, "M10.25 10 L20.25 20", 2.0);
    let horizontal = path(&mut s, "M30 10 H40", 2.0);
    s.execute("select.set", &json!({"ids": [diagonal, horizontal]})).unwrap();
    let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [compound]})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    s.execute("select.set", &json!({"ids": [diagonal]})).unwrap();
    let moved = s.execute("object.setBounds", &json!({"basis": "page", "reference": 0, "x": 12.25})).unwrap();
    assert!(moved.get("warning").is_none(), "{moved}");
    assert!(close(points(&s, diagonal)[0], (12.25, 10.0)));

    // Moving one selected anchor can make the diagonal segment horizontal. Both ends then
    // snap if their shared height is fractional.
    s.execute("select.anchors", &json!({"id": diagonal, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let diagonal_move = s.execute("object.setBounds", &json!({"basis": "page", "x": 12.5, "y": 19.0})).unwrap();
    assert!(diagonal_move.get("warning").is_none(), "{diagonal_move}");
    s.execute("select.anchors", &json!({"id": diagonal, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let moved = s.execute("object.setBounds", &json!({"basis": "page", "y": 19.25})).unwrap();
    assert!(moved.get("warning").is_none(), "{moved}");
    s.execute("select.anchors", &json!({"id": diagonal, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let snapped = s.execute("object.setBounds", &json!({"basis": "page", "y": 19.25})).unwrap();
    assert!(snapped["warning"].is_string(), "{snapped}");
    assert!(points(&s, diagonal).iter().all(|(_, y)| (*y - 19.0).abs() < 1e-9));
}

#[test]
fn page_bounds_report_when_pixel_alignment_takes_precedence() {
    let mut s = new_doc();
    let id = path(&mut s, "M100 100 H111 V150 H100 Z", 2.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let original = points(&s, id);
    let kept = json!({"width": 22, "basis": "page", "origin": [105.5, 125.0]});
    let resized = s.execute("object.setBounds", &kept).unwrap();
    assert!(resized.get("warning").is_none(), "{resized}");
    let p = points(&s, id);
    assert!(close(p[0], (94.5, 100.0)), "{p:?}");
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let no_op = s.execute("object.setBounds", &json!({"width": 11, "basis": "page"})).unwrap();
    assert!(no_op.get("warning").is_none(), "{no_op}");
    let warning = |reply: Value| {
        assert!(reply["warning"].as_str().is_some_and(|message| message.contains("Pixel alignment takes precedence")), "{reply}");
    };
    warning(s.execute("object.setBounds", &kept).unwrap());
    let p = points(&s, id);
    assert!(whole(&p));
    assert!((p[1].0 - p[0].0 - 22.0).abs() < 1e-9, "{p:?}");
    assert!(((p[1].0 + p[0].0) / 2.0 - 105.5).abs() > 0.1, "{p:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(points(&s, id), original);

    let width_only = json!({"width": 22, "basis": "page", "reference": 4});
    warning(s.execute("object.setBounds", &width_only).unwrap());
    assert_eq!(points(&s, id), p, "the default center follows the same snapping rule as an explicit origin");
    s.execute("edit.undo", &json!({})).unwrap();

    let positioned = json!({"x": 105.75, "width": 22, "basis": "page", "reference": 4});
    s.begin_interaction("Transform").unwrap();
    warning(s.preview("object.setBounds", &positioned).unwrap());
    s.commit_interaction().unwrap();
    assert!(whole(&points(&s, id)));
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("select.anchors", &json!({"id": id, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    let steps = undo_len(&s);
    assert!(s.execute("object.setBounds", &kept).is_err(), "an explicit origin is invalid for direct-selected anchors");
    assert_eq!(undo_len(&s), steps);
    assert_eq!(points(&s, id), original);
    let diagonal_sides = s.execute("object.setBounds", &json!({"width": 22, "basis": "page"})).unwrap();
    assert!(diagonal_sides.get("warning").is_none(), "{diagonal_sides}");
    s.execute("edit.undo", &json!({})).unwrap();
    warning(s.execute("object.setBounds", &json!({"width": 22, "y": 100.25, "basis": "page"})).unwrap());
}

/// `object.setBounds` rounds only the sides given: a move of two pixel-aligned paths whose snap
/// changes their combined width does not scale them, and with `proportional`, a null width counts
/// as omitted, so the height given leads and comes out whole.
#[test]
fn set_bounds_rounds_only_the_sides_given() {
    let mut s = new_doc();
    let a = path(&mut s, "M0.5 0.5 L2.5 0.5 L2.5 10.5 L0.5 10.5 Z", 1.0);
    let b = path(&mut s, "M8 0 L10 0 L10 10 L8 10 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [a, b]})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.setBounds", &json!({"x": 1, "reference": 0, "strokes": false})).unwrap();
    // The move by 0.5 pt snaps A to 1.5 and B back to 8: a retry scaled for a whole combined width
    // would move B to 9.
    assert_eq!(points(&s, a), [(1.5, 0.5), (3.5, 0.5), (3.5, 10.5), (1.5, 10.5)]);
    assert_eq!(points(&s, b), [(8.0, 0.0), (10.0, 0.0), (10.0, 10.0), (8.0, 10.0)]);
    let mut s = new_doc();
    let id = path(&mut s, "M10.5 20.5 L30.5 20.5 L30.5 23.5 L10.5 23.5 Z", 1.0);
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("object.setBounds", &json!({"height": 5.669_291, "proportional": true})).unwrap();
    let r = s.transform_box(&[NodeId(id)]).unwrap().rect;
    assert!((r.height() - 6.0).abs() < 1e-9 && (r.width() - 40.0).abs() < 1e-9, "{r:?}");
    // A height not given does not count toward how near a size is: 5.49 pt snaps to 6 × 2 pt, and the
    // retry's 4.5 × 2.5 pt is further from the width given, so the 6 pt width stays.
    let mut s = new_doc();
    let a = path(&mut s, "M1.5 0.5 L3.5 0.5 L3.5 2.5 L1.5 2.5 Z", 1.0);
    let b = path(&mut s, "M0 0 L3 0 L3 2 L0 2 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [a, b]})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.setBounds", &json!({"width": 5.49, "x": 2.49, "reference": 4, "strokes": true})).unwrap();
    let r = s.transform_box(&[NodeId(a), NodeId(b)]).unwrap().rect;
    assert!((r.width() - 6.0).abs() < 1e-9, "{r:?}");
}

/// A width and height given to `object.setBounds` in the proportion of a pixel-aligned path (as
/// Replace with Top Object's proportional fit gives them) keep that proportion when the width is
/// rounded: 3 × 20 pt asked for 5.67 × 37.8 pt becomes 6 × 40 pt, not 6 × 38 pt.
#[test]
fn set_bounds_keeps_a_size_given_in_proportion_in_proportion() {
    let mut s = new_doc();
    let id = path(&mut s, "M10.5 20.5 L13.5 20.5 L13.5 40.5 L10.5 40.5 Z", 1.0);
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    let w = 5.669_291;
    s.execute("object.setBounds", &json!({"width": w, "height": 20.0 * w / 3.0, "strokes": false})).unwrap();
    let r = s.transform_box(&[NodeId(id)]).unwrap().rect;
    assert!((r.width() - 6.0).abs() < 1e-9 && (r.height() - 40.0).abs() < 1e-9, "{r:?}");
}

/// With `typeAreas`, `object.setBounds` of a pixel-aligned path and area type reshapes the type
/// area, keeping the type's size, and the selection comes within half a point of the width asked
/// for, with and without Use Preview Bounds.
#[test]
fn set_bounds_with_type_areas_reshapes_area_type_beside_a_pixel_aligned_path() {
    for preview in [false, true] {
        for asked in [20.03, 28.43, 31.67] {
            let mut s = new_doc();
            let area = json!({"x": 15, "y": 20, "size": 12, "area": {"width": 8, "height": 20}, "text": "WWWWWWW"});
            let t = s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap();
            let id = path(&mut s, "M10.5 20.5 L13.5 20.5 L13.5 40.5 L10.5 40.5 Z", 1.0);
            s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
            s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
            s.execute("select.set", &json!({"ids": [id, t]})).unwrap();
            s.execute("object.setBounds", &json!({"width": asked, "reference": 2, "typeAreas": true})).unwrap();
            let w = s.transform_box(&[NodeId(id), NodeId(t)]).unwrap().rect.width();
            assert!((w - asked).abs() <= 0.5 + 1e-9, "preview {preview}, {asked}: {w}");
            let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(t)).unwrap().kind else { panic!("not type") };
            assert_eq!(text.xf.as_coeffs()[..4], [1.0, 0.0, 0.0, 1.0], "preview {preview}, {asked}: the type keeps its size");
        }
    }
}

/// The frame stays area type about a valid origin. An out-of-range origin rejects the edit
/// instead of scaling the text.
#[test]
fn set_bounds_checks_area_type_at_the_requested_origin() {
    let mut s = new_doc();
    s.prefs.use_preview_bounds = false;
    let area = json!({"x": 15, "y": 20, "size": 12, "area": {"width": 80, "height": 20}, "text": "Area type"});
    let id = NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
    let bounds = |s: &Session| s.transform_box(&[id]).unwrap().rect;
    let before = bounds(&s);
    let invalid = json!({"width": 40, "origin": [10_000_000, 20], "basis": "page", "typeAreas": true});
    assert!(s.execute("object.setBounds", &invalid).unwrap_err().to_string().contains("area type frame"));
    assert_eq!(bounds(&s), before);
    s.begin_interaction("Set Bounds").unwrap();
    assert!(s.preview("object.setBounds", &invalid).unwrap_err().to_string().contains("area type frame"));
    s.cancel_interaction().unwrap();
    assert_eq!(bounds(&s), before);
    s.execute("object.setBounds", &json!({"width": 40, "origin": [50, 20], "basis": "page", "typeAreas": true})).unwrap();
    let after = bounds(&s);
    assert!((after.width() - 40.0).abs() < 1e-6 && (after.x0 - (before.x0 + 50.0) / 2.0).abs() < 1e-6, "{after:?}");
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("not text") };
    assert_eq!(t.xf.as_coeffs()[..4], [1.0, 0.0, 0.0, 1.0]);
}

#[test]
fn set_bounds_does_not_require_a_degenerate_area_frame_to_reflow() {
    let mut s = new_doc();
    s.prefs.use_preview_bounds = false;
    let area = json!({"x": 15, "y": 20, "size": 12, "area": {"width": 80, "height": 20}, "text": "Area type"});
    let id = NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
    let text = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    let NodeKind::Text(t) = &mut text.kind else { panic!("expected area type") };
    t.xf *= craft_geom::Affine::scale_non_uniform(1e-13, 1.0);
    let rect = NodeId(path(&mut s, "M100 100 L180 100 L180 140 L100 140 Z", 1.0));
    s.execute("select.set", &json!({"ids": [id.0, rect.0]})).unwrap();
    let params = json!({"width": 120, "origin": [0, 0], "basis": "page", "typeAreas": true});
    s.execute("object.setBounds", &params).unwrap();
    let selection = s.transform_box(&[id, rect]).unwrap().rect;
    assert!((selection.width() - 120.0).abs() < 1e-6, "{selection:?}");
}

/// A path of a pixel-aligned compound path given a width on its own (Group Selection) snaps with
/// the compound path, and `object.setBounds` measures it after that snap: 3 pt asked for 5.67 pt
/// comes out 6 pt wide, not the 5 pt that snapping each edge gives.
#[test]
fn set_bounds_gives_a_path_of_an_aligned_compound_path_the_nearest_whole_size() {
    let mut s = new_doc();
    let a = path(&mut s, "M100 100 L103 100 L103 120 L100 120 Z", 2.0);
    let b = path(&mut s, "M200 100 L210 100 L210 110 L200 110 Z", 2.0);
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [c]})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    // The 3 pt wide path: about its center at 101.5, 5.67 pt spans 98.67 to 104.33, which snaps to 99 to 104.
    let n = s.doc().unwrap().doc.node(NodeId(c)).unwrap().clone();
    let Some(member) = n.children().unwrap().iter().find(|m| m.geometric_bounds().is_some_and(|b| (b.width() - 3.0).abs() < 1e-9)).map(|m| m.id.0)
    else {
        panic!("no 3 pt path in the compound path");
    };
    s.execute("select.set", &json!({"ids": [member]})).unwrap();
    s.execute("object.setBounds", &json!({"width": 5.669_291, "reference": 4, "strokes": false})).unwrap();
    let r = s.transform_box(&[NodeId(member)]).unwrap().rect;
    assert!((r.width() - 6.0).abs() < 1e-9, "{r:?}");
    assert!(whole(&compound_points(&s, c)), "{:?}", compound_points(&s, c));
}

/// `object.setBounds` measures a size it may round after the snap of a pixel-aligned symbol's
/// instance that the scale leaves at its natural size. A 3 pt aligned path beside a 0.34 pt instance
/// at 1/1.9 of its natural width, asked for 5.7 pt: the scale by 1.9 leaves the path 5 pt wide and
/// the instance at its natural size, centered at x = 14.52. The instance then moves to x = 15, so
/// the result is 5.67 pt wide, not the 6 pt a retry gives when that snap is left out of the measure.
#[test]
fn set_bounds_measures_the_snap_of_a_pixel_aligned_symbol_instance() {
    let mut s = new_doc();
    s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 0.34, "height": 0.34})).unwrap();
    let inst = s.execute("symbol.new", &json!({"name": "Dot", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap();
    let [na, _, _, nd, e, f] = instance_xf(&s, inst).as_coeffs();
    let pts = placed_points(&s, inst);
    let (left, top) = pts.iter().fold((f64::INFINITY, f64::INFINITY), |(x, y), p| (x.min(p.0), y.min(p.1)));
    // The instance's position is the center of its art.
    assert!((left + 0.17 - e).abs() < 1e-9, "{left} {e}");
    // Its center at x = 12 + 2.52/1.9, at 1/1.9 of its natural width, inside the path's box.
    let wanted = craft_geom::Affine::new([na / 1.9, 0.0, 0.0, nd, 12.0 + 2.52 / 1.9, f + 25.0 - top]);
    s.execute("select.set", &json!({"ids": [inst]})).unwrap();
    s.execute("object.transform", &json!({"matrix": (wanted * instance_xf(&s, inst).inverse()).as_coeffs()})).unwrap();
    let id = path(&mut s, "M10.5 20.5 L13.5 20.5 L13.5 40.5 L10.5 40.5 Z", 1.0);
    s.execute("object.setPixelAligned", &json!({"ids": [id]})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    s.execute("select.set", &json!({"ids": [id, inst]})).unwrap();
    s.execute("object.setBounds", &json!({"width": 5.7, "reference": 4, "strokes": false})).unwrap();
    let w = s.transform_box(&[NodeId(id), NodeId(inst)]).unwrap().rect.width();
    assert!((w - 5.67).abs() < 1e-6, "{w} {:?} {:?}", points(&s, id), placed_points(&s, inst));
}

#[test]
fn set_bounds_tries_the_nearest_width_inside_a_pixel_aligned_symbol() {
    let mut s = new_doc();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 20, "width": 10, "height": 10})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Box", "alignToPixelGrid": true})).unwrap()["id"].clone();
    s.execute("symbol.edit", &json!({"id": instance})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    let art = s.doc().unwrap().selection.objects[0];
    let before = s.transform_box(&[art]).unwrap().rect;
    assert_eq!((before.x0, before.x1), (100.0, 110.0));

    let reply = s.execute("object.setBounds", &json!({"basis": "page", "width": 11.2, "origin": [105.5, 25], "strokes": false})).unwrap();
    let after = s.transform_box(&[art]).unwrap().rect;
    assert_eq!((after.x0, after.x1), (99.0, 110.0), "{after:?}");
    assert!(reply["warning"].as_str().is_some(), "{reply}");
}

/// Art moved with its artboard stays on the pixel grid.
#[test]
fn it_stays_aligned_when_its_artboard_moves() {
    let mut s = new_doc();
    let id = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    s.execute("artboard.move", &json!({"index": 0, "dx": 0.4, "dy": 0.3, "moveArt": true})).unwrap();
    assert_eq!(points(&s, id), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
    s.execute("artboard.move", &json!({"index": 0, "dx": 0.6, "dy": 0.7, "moveArt": true})).unwrap();
    assert_eq!(points(&s, id), [(11.0, 22.0), (42.0, 22.0), (42.0, 31.0), (11.0, 31.0)]);
}

/// Diagonal segments and curves keep their shape: only the anchors that horizontal and vertical
/// segments share move, each with its handles.
#[test]
fn diagonal_segments_and_curves_keep_their_shape() {
    let mut s = new_doc();
    // A triangle: a horizontal base and two diagonal sides. Only the base's y snaps.
    let tri = path(&mut s, "M0.2 0.2 L20.4 0.2 L10.3 15.7 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    let pts = points(&s, tri);
    assert!(close(pts[0], (0.2, 0.0)) && close(pts[1], (20.4, 0.0)) && close(pts[2], (10.3, 15.7)), "{pts:?}");
    s.execute("object.move", &json!({"dx": 0.5, "dy": 0.3})).unwrap();
    let pts = points(&s, tri);
    assert!(close(pts[0], (0.7, 0.0)) && close(pts[1], (20.9, 0.0)) && close(pts[2], (10.8, 16.0)), "{pts:?}");
    // A curve between two horizontal segments: its ends move with them and its handles with its
    // ends.
    let curved = path(&mut s, "M100.3 100.3 L120.3 100.3 C125 105 125 115 120.3 120.3 L100.3 120.3 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(curved)).unwrap().clone();
    let sp = &n.path_data().unwrap().subpaths[0];
    let a = &sp.anchors;
    assert!(close((a[0].p.x, a[0].p.y), (100.0, 100.0)) && close((a[3].p.x, a[3].p.y), (100.0, 120.0)));
    assert!(close((a[1].p.x, a[1].p.y), (120.3, 100.0)) && close((a[1].h_out.x, a[1].h_out.y), (125.0, 104.7)));
    assert!(close((a[2].p.x, a[2].p.y), (120.3, 120.0)) && close((a[2].h_in.x, a[2].h_in.y), (125.0, 114.7)));
    // A rectangle turned 45° has no horizontal or vertical segment, and stays as it is.
    let turned = path(&mut s, "M200.5 200 L210.5 210.3 L200.5 220.6 L190.5 210.3 Z", 2.0);
    let before = points(&s, turned);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    assert_eq!(points(&s, turned), before);
}

/// Live shapes stay live, and compound paths snap each of their paths.
#[test]
fn live_shapes_and_compound_paths_snap() {
    let mut s = new_doc();
    let rect = s.execute("shape.rectangle", &json!({"x": 10.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
    s.execute("stroke.set", &json!({"weight": 2})).unwrap();
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(rect)).unwrap().clone();
    assert!(n.live_shape().is_some());
    let b = n.geometric_bounds().unwrap();
    assert_eq!((b.x0, b.y0, b.x1, b.y1), (10.0, 21.0, 41.0, 30.0));
    s.execute("object.move", &json!({"dx": 0.4, "dy": 0.4})).unwrap();
    let b = s.doc().unwrap().doc.node(NodeId(rect)).unwrap().geometric_bounds().unwrap();
    assert_eq!((b.x0, b.y0, b.x1, b.y1), (10.0, 21.0, 41.0, 30.0));
    let a = path(&mut s, "M100.2 100.2 L110.6 100.2 L110.6 110.6 L100.2 110.6 Z", 2.0);
    let b = path(&mut s, "M200.2 100.2 L210.6 100.2 L210.6 110.6 L200.2 110.6 Z", 2.0);
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [c]})).unwrap();
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.0})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(c)).unwrap().clone();
    let pts: Vec<(f64, f64)> =
        n.children().unwrap().iter().flat_map(|k| k.path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect::<Vec<_>>()).collect();
    assert_eq!(pts.len(), 8);
    assert!(whole(&pts), "{pts:?}");
}

/// The anchor points of every path in compound path `id`.
fn compound_points(s: &Session, id: u64) -> Vec<(f64, f64)> {
    let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
    n.children().unwrap().iter().flat_map(|k| k.path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect::<Vec<_>>()).collect()
}

/// A stroke edit on a pixel-aligned path rounds a new weight of 1 pt or more and snaps the path
/// again: a 1.2 pt weight becomes 1 pt with the edges on half points, a centered 3 pt stroke keeps
/// the edges on half points, and Stroke Weight Up keeps the weight whole; all in the stroke edit's
/// one undo step.
#[test]
fn stroke_edits_keep_it_aligned() {
    let mut s = new_doc();
    let id = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    assert_eq!(points(&s, id), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
    let steps = undo_len(&s);
    s.execute("stroke.set", &json!({"weight": 1.2})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke_width(), 1.0);
    assert_eq!(points(&s, id), [(10.5, 21.5), (41.5, 21.5), (41.5, 30.5), (10.5, 30.5)]);
    assert_eq!(undo_len(&s), steps + 1);
    s.execute("stroke.set", &json!({"weight": 2})).unwrap();
    assert!(whole(&points(&s, id)), "{:?}", points(&s, id));
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    let pts = points(&s, id);
    assert_eq!(pts.len(), 4, "{pts:?}");
    assert!(pts.iter().all(|(x, y)| (x - x.floor() - 0.5).abs() < 1e-9 && (y - y.floor() - 0.5).abs() < 1e-9), "{pts:?}");
    // Inside alignment puts the stroke within the path, so the anchors go back to whole points.
    s.execute("stroke.set", &json!({"align": "inside"})).unwrap();
    assert!(whole(&points(&s, id)), "{:?}", points(&s, id));
    s.execute("stroke.set", &json!({"align": "center", "weight": 1.4})).unwrap();
    s.execute("stroke.weightUp", &json!({})).unwrap();
    let w = s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke_width();
    assert_eq!(w, w.round(), "{w}");
    // A path that is not pixel-aligned takes the weight as given.
    let plain = path(&mut s, "M110.3 20.6 L140.7 20.6 L140.7 30.3 L110.3 30.3 Z", 0.8);
    assert_eq!(s.doc().unwrap().doc.node(NodeId(plain)).unwrap().appearance.stroke_width(), 0.8);
    assert_eq!(points(&s, plain), [(110.3, 20.6), (140.7, 20.6), (140.7, 30.3), (110.3, 30.3)]);
}

/// Make Compound Path from pixel-aligned paths gives a pixel-aligned compound path whose paths do
/// not keep the property; they snap with the compound path's stroke, so a centered 1 pt stroke puts
/// them on half points after a move. Release gives each path the property back.
#[test]
fn a_compound_path_of_aligned_paths_is_aligned() {
    let mut s = new_doc();
    let a = path(&mut s, "M100.2 100.2 L110.6 100.2 L110.6 110.6 L100.2 110.6 Z", 1.0);
    let b = path(&mut s, "M200.2 100.2 L210.6 100.2 L210.6 110.6 L200.2 110.6 Z", 1.0);
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(aligned(&s, c));
    let n = s.doc().unwrap().doc.node(NodeId(c)).unwrap().clone();
    assert!(n.children().unwrap().iter().all(|k| !k.extras().pixel_aligned));
    let half = |pts: &[(f64, f64)]| pts.iter().all(|(x, y)| (x - x.floor() - 0.5).abs() < 1e-9 && (y - y.floor() - 0.5).abs() < 1e-9);
    assert!(half(&compound_points(&s, c)), "{:?}", compound_points(&s, c));
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.2})).unwrap();
    let pts = compound_points(&s, c);
    assert_eq!(pts.len(), 8);
    assert!(half(&pts), "{pts:?}");
    // A path inside the compound path cannot take the property alone.
    let member = n.children().unwrap()[0].id.0;
    let e = s.execute("object.setPixelAligned", &json!({"ids": [member]})).unwrap_err().to_string();
    assert!(e.contains("only paths and compound paths"), "{e}");
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("object.compoundPath.release", &json!({})).unwrap();
    let released = s.doc().unwrap().selection.objects.clone();
    assert_eq!(released.len(), 2);
    assert!(released.iter().all(|id| aligned(&s, id.0)));
}

/// Make Compound Path from a pixel-aligned compound path and another path gives a pixel-aligned
/// compound path, which keeps snapping after a move.
#[test]
fn a_compound_path_of_an_aligned_compound_path_is_aligned() {
    let mut s = new_doc();
    let a = path(&mut s, "M100.2 100.2 L110.6 100.2 L110.6 110.6 L100.2 110.6 Z", 2.0);
    let b = path(&mut s, "M200.2 100.2 L210.6 100.2 L210.6 110.6 L200.2 110.6 Z", 2.0);
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [c]})).unwrap();
    let other = path(&mut s, "M300.2 100.2 L310.6 100.2 L310.6 110.6 L300.2 110.6 Z", 2.0);
    s.execute("select.set", &json!({"ids": [c, other]})).unwrap();
    let joined = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(aligned(&s, joined));
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.4})).unwrap();
    let pts = compound_points(&s, joined);
    assert_eq!(pts.len(), 12);
    assert!(whole(&pts), "{pts:?}");
}

/// A stroke with no paint does not count: a fill-only path whose stroke item keeps an odd weight
/// snaps to whole points.
#[test]
fn a_stroke_without_paint_snaps_to_whole_points() {
    let mut s = new_doc();
    let id = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 1.0);
    // An imported file can hold a stroke item without paint that keeps its weight.
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(id)).unwrap();
    let Some(vectorcraft_doc::AppearanceItem::Stroke(st)) =
        n.appearance.items.iter_mut().find(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_)))
    else {
        panic!("no stroke");
    };
    st.paint = vectorcraft_color::Paint::None;
    assert_eq!(st.width, 1.0);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    assert_eq!(points(&s, id), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
}

/// With direct-selected anchors in the selection, a move snaps the pixel-aligned path whose anchors
/// moved and the pixel-aligned object selected whole.
#[test]
fn moving_direct_selected_anchors_keeps_it_aligned() {
    let mut s = new_doc();
    let a = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let b = path(&mut s, "M110.3 20.6 L140.7 20.6 L140.7 30.3 L110.3 30.3 Z", 2.0);
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("select.anchors", &json!({"id": a, "anchors": [[0, 1], [0, 2]], "mode": "add"})).unwrap();
    s.execute("path.moveAnchors", &json!({"dx": 0.4, "dy": 0.0})).unwrap();
    assert_eq!(points(&s, a), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
    assert_eq!(points(&s, b), [(110.0, 21.0), (141.0, 21.0), (141.0, 30.0), (110.0, 30.0)]);
    s.execute("path.moveAnchors", &json!({"dx": 0.7, "dy": 0.0})).unwrap();
    assert_eq!(points(&s, a), [(10.0, 21.0), (42.0, 21.0), (42.0, 30.0), (10.0, 30.0)]);
    assert_eq!(points(&s, b), [(111.0, 21.0), (142.0, 21.0), (142.0, 30.0), (111.0, 30.0)]);
}

/// A path with Live Corners snaps the outline its corners are cut from, inner edges included, and
/// keeps its Live Corners.
#[test]
fn a_path_with_live_corners_snaps_its_inner_edges() {
    let mut s = new_doc();
    let id = path(&mut s, "M10 10 L40 10 L40 20.3 L25 20.3 L25 40 L10 40 Z", 2.0);
    s.execute("object.setLiveShape", &json!({"id": id, "radius": 2})).unwrap();
    let base = |s: &Session| {
        let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
        let NodeKind::Path { live: Some(live), .. } = &n.kind else { panic!("no Live Corners") };
        let vectorcraft_doc::LiveShape::Path { base, .. } = &**live else { panic!("not a path with Live Corners") };
        base.anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect::<Vec<_>>()
    };
    assert!(base(&s).iter().any(|p| close(*p, (40.0, 20.3))));
    s.execute("object.setPixelAligned", &json!({"ids": [id]})).unwrap();
    assert_eq!(base(&s), [(10.0, 10.0), (40.0, 10.0), (40.0, 20.0), (25.0, 20.0), (25.0, 40.0), (10.0, 40.0)]);
    let pts = points(&s, id);
    assert!(pts.iter().all(|p| (p.1 - 20.3).abs() > 1e-6), "{pts:?}");
}

/// With relative radii, a move that bends a straightened corner and that the snap takes back
/// leaves the path, its stored radius and the undo history as they were, and the corner rounds at
/// its radius when a later move bends it.
#[test]
fn a_snap_that_takes_back_a_move_keeps_a_straightened_corners_relative_radius() {
    let mut s = new_doc();
    let id = path(&mut s, "M10 10 L40 20 L70 10 L70 40 L10 40 Z", 2.0);
    s.execute("object.setLiveShape", &json!({"id": id, "corners": [1], "radius": 4})).unwrap();
    // The corner's two anchors as drawn are 1 and 2: straighten it.
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("select.anchors", &json!({"id": id, "anchors": [[0, 1], [0, 2]], "mode": "add"})).unwrap();
    s.execute("path.moveAnchors", &json!({"dx": 0.0, "dy": -10.0})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id, "relativeRadii": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [id]})).unwrap();
    let live = |s: &Session| {
        let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
        let NodeKind::Path { path, live: Some(live), .. } = &n.kind else { panic!("no Live Corners") };
        (path.clone(), live.clone())
    };
    let (path_before, live_before) = live(&s);
    assert_eq!(points(&s, id), [(10.0, 10.0), (40.0, 10.0), (70.0, 10.0), (70.0, 40.0), (10.0, 40.0)]);
    let undo = undo_len(&s);
    // The straight corner and the anchor after it: the move bends the corner, the snap undoes it.
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("select.anchors", &json!({"id": id, "anchors": [[0, 1], [0, 2]], "mode": "add"})).unwrap();
    s.execute("path.moveAnchors", &json!({"dx": 0.0, "dy": 0.3})).unwrap();
    let (path_after, live_after) = live(&s);
    assert_eq!(path_after, path_before);
    assert_eq!(live_after, live_before, "the stored radius is unchanged");
    assert_eq!(undo_len(&s), undo, "no undo step for a move the snap took back");
    // Bend it again: it rounds at 4 points.
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("select.anchors", &json!({"id": id, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    s.execute("path.moveAnchors", &json!({"dx": 0.0, "dy": 10.0})).unwrap();
    let (path, live) = live(&s);
    let c = vectorcraft_doc::LiveCorners::new(&path, Some(&*live)).unwrap();
    assert!((c.drawn_radius(1) - 4.0).abs() < 1e-6, "{live:?}");
}

/// `path.setAnchors` and `object.setLiveShape` snap a pixel-aligned path again after they replace
/// its geometry.
#[test]
fn geometry_edits_keep_it_aligned() {
    let mut s = new_doc();
    let id = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [id]})).unwrap();
    let anchors = json!([{"x": 10.3, "y": 21.4}, {"x": 41.3, "y": 21.4}, {"x": 41.3, "y": 30.4}, {"x": 10.3, "y": 30.4}]);
    s.execute("path.setAnchors", &json!({"id": id, "subpaths": [{"anchors": anchors, "closed": true}]})).unwrap();
    assert_eq!(points(&s, id), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
    let poly = s.execute("shape.polygon", &json!({"cx": 100, "cy": 100, "radius": 50, "sides": 6})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [poly]})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": poly, "sides": 5})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(poly)).unwrap().clone();
    let b = n.geometric_bounds().unwrap();
    let on_grid = |v: f64| ((v - 0.5) - (v - 0.5).round()).abs() < 1e-9 || (v - v.round()).abs() < 1e-9;
    assert!(on_grid(b.y1), "{b:?}");
}

/// Any other edit of a pixel-aligned path, here Object › Path › Average, snaps it again too.
#[test]
fn other_path_edits_keep_it_aligned() {
    let mut s = new_doc();
    let a = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    let b = path(&mut s, "M60.3 50 L80 50 L80 60 L60.3 60 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [a]})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("select.anchors", &json!({"id": a, "anchors": [[0, 1], [0, 2]], "mode": "add"})).unwrap();
    s.execute("select.anchors", &json!({"id": b, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    s.execute("path.average", &json!({"axis": "vertical"})).unwrap();
    assert_eq!(points(&s, a), [(10.0, 21.0), (47.0, 21.0), (47.0, 30.0), (10.0, 30.0)]);
    assert!((points(&s, b)[0].0 - (41.0 + 41.0 + 60.3) / 3.0).abs() < 1e-9, "{:?}", points(&s, b));
}

/// A stroke edit that Global Edit carries to the other members snaps the pixel-aligned ones.
#[test]
fn global_edit_keeps_its_members_aligned() {
    let mut s = new_doc();
    let a = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    // The same shape at twice the size.
    let b = path(&mut s, "M110 21 L172 21 L172 39 L110 39 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [a, b]})).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let r = s.execute("select.globalEdit", &json!({})).unwrap();
    assert_eq!(r["active"], true);
    s.execute("stroke.set", &json!({"weight": 1})).unwrap();
    assert_eq!(strokes(&s, b)[0].1, 1.0);
    assert_eq!(points(&s, a), [(10.5, 21.5), (41.5, 21.5), (41.5, 30.5), (10.5, 30.5)]);
    assert!(halves(&points(&s, b)), "{:?}", points(&s, b));
}

/// Align with direct-selected anchors snaps the pixel-aligned path whose anchors moved.
#[test]
fn aligning_direct_selected_anchors_keeps_it_aligned() {
    let mut s = new_doc();
    let a = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    let b = path(&mut s, "M60.4 50.3 L80 50.3 L80 60 L60.4 60 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [a]})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("select.anchors", &json!({"id": a, "anchors": [[0, 1], [0, 2]], "mode": "add"})).unwrap();
    s.execute("select.anchors", &json!({"id": b, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    s.execute("object.align", &json!({"horizontal": "right"})).unwrap();
    assert_eq!(points(&s, a), [(10.0, 21.0), (60.0, 21.0), (60.0, 30.0), (10.0, 30.0)]);
    assert!(close(points(&s, b)[0], (60.4, 50.3)), "{:?}", points(&s, b));
}

/// The art of a linked opacity mask moves and scales with a path that snaps, and a placed gradient
/// keeps its place too.
#[test]
fn a_linked_opacity_mask_follows_a_snap() {
    let mut s = new_doc();
    let o = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let m = path(&mut s, "M12 23 L39 23 L39 28 L12 28 Z", 2.0);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [o, m]})).unwrap();
    let mask_bounds = |s: &Session| {
        let n = s.doc().unwrap().doc.node(NodeId(o)).unwrap().clone();
        n.extras().mask.clone().expect("an opacity mask").art.geometric_bounds().unwrap()
    };
    let (from, mask) = (s.doc().unwrap().doc.node(NodeId(o)).unwrap().geometric_bounds().unwrap(), mask_bounds(&s));
    s.execute("object.setPixelAligned", &json!({"ids": [o]})).unwrap();
    let to = s.doc().unwrap().doc.node(NodeId(o)).unwrap().geometric_bounds().unwrap();
    assert_eq!(points(&s, o), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
    let at = |r: craft_geom::Rect, x: f64, y: f64| ((x - r.x0) / r.width(), (y - r.y0) / r.height());
    let after = mask_bounds(&s);
    assert!(close(at(to, after.x0, after.y0), at(from, mask.x0, mask.y0)), "{after:?} from {mask:?}");
    assert!(close(at(to, after.x1, after.y1), at(from, mask.x1, mask.y1)), "{after:?} from {mask:?}");
}

/// `path.moveAnchor` (the Anchor Point tool, Smart Pen) snaps a pixel-aligned path again: two moves
/// that leave a horizontal segment off the grid put it back on whole points.
#[test]
fn moving_one_anchor_keeps_it_aligned() {
    let mut s = new_doc();
    let id = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    s.execute("path.moveAnchor", &json!({"id": id, "anchor": 0, "x": 10, "y": 21.3})).unwrap();
    s.execute("path.moveAnchor", &json!({"id": id, "anchor": 1, "x": 41, "y": 21.3})).unwrap();
    assert_eq!(points(&s, id), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
}

/// A path of a pixel-aligned compound path moved on its own (Group Selection) snaps with the
/// compound path.
#[test]
fn moving_a_path_of_an_aligned_compound_path_keeps_it_aligned() {
    let mut s = new_doc();
    let a = path(&mut s, "M100 100 L110 100 L110 110 L100 110 Z", 2.0);
    let b = path(&mut s, "M200 100 L210 100 L210 110 L200 110 Z", 2.0);
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [c]})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(c)).unwrap().clone();
    let member = n.children().unwrap()[0].id.0;
    s.execute("select.set", &json!({"ids": [member]})).unwrap();
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.4})).unwrap();
    let pts = compound_points(&s, c);
    assert_eq!(pts.len(), 8);
    assert!(whole(&pts), "{pts:?}");
}

/// A path that Paste in Front puts inside a pixel-aligned compound path, or that an object slice
/// move moves there, snaps with the compound path's stroke, and a pasted path drops its own
/// property there.
#[test]
fn paths_added_to_or_moved_in_an_aligned_compound_path_keep_it_aligned() {
    let mut s = new_doc();
    let a = path(&mut s, "M100 100 L110 100 L110 110 L100 110 Z", 1.0);
    let b = path(&mut s, "M200 100 L210 100 L210 110 L200 110 Z", 1.0);
    let loose = path(&mut s, "M300 100 L310 100 L310 110 L300 110 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [loose]})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [c]})).unwrap();
    assert!(halves(&compound_points(&s, c)));
    let member = s.doc().unwrap().doc.node(NodeId(c)).unwrap().children().unwrap()[0].id.0;
    s.execute("select.set", &json!({"ids": [loose]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [member]})).unwrap();
    s.execute("edit.pasteInFront", &json!({})).unwrap();
    let pasted = s.doc().unwrap().selection.objects[0];
    assert_eq!(s.doc().unwrap().doc.parent_of(pasted), Some(NodeId(c)));
    assert!(!aligned(&s, pasted.0));
    let pts = compound_points(&s, c);
    assert_eq!(pts.len(), 12);
    assert!(halves(&pts), "paste: {pts:?}");
    s.execute("object.slice.make", &json!({"ids": [member]})).unwrap();
    s.execute("object.slice.move", &json!({"slices": [member], "dx": 0.3, "dy": 0.4})).unwrap();
    let pts = compound_points(&s, c);
    assert!(halves(&pts), "slice: {pts:?}");
}

/// A path that `node.move` puts into a pixel-aligned compound path snaps with it, though neither
/// the path nor where it came from was pixel-aligned.
#[test]
fn a_path_node_move_puts_into_an_aligned_compound_path_snaps() {
    let mut s = new_doc();
    let a = path(&mut s, "M100 100 L110 100 L110 110 L100 110 Z", 1.0);
    let b = path(&mut s, "M200 100 L210 100 L210 110 L200 110 Z", 1.0);
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [c]})).unwrap();
    let loose = path(&mut s, "M300.25 100 L310 100 L310 110 L300.25 110 Z", 1.0);
    assert!(!aligned(&s, loose));
    s.execute("node.move", &json!({"id": loose, "parent": c, "index": 99})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(loose)), Some(NodeId(c)));
    let pts = compound_points(&s, c);
    assert_eq!(pts.len(), 12);
    assert!(halves(&pts), "{pts:?}");
}

/// Art moved by Artboard Options with Move Artwork with Artboard, and the art copies of an
/// artboard copied with its art, stay on the pixel grid.
#[test]
fn artboard_options_and_artboard_copies_keep_it_aligned() {
    let mut s = new_doc();
    let id = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    let r = s.doc().unwrap().doc.artboards[0].rect;
    s.execute("artboard.setProps", &json!({"index": 0, "x": r.x0 + 0.4, "y": r.y0 + 0.3, "moveArt": true})).unwrap();
    assert_eq!(points(&s, id), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
    let out = s.execute("artboard.move", &json!({"index": 0, "dx": 500.4, "dy": 0.3, "copy": true, "moveArt": true})).unwrap();
    let copies = out["moved"].as_array().unwrap();
    assert_eq!(copies.len(), 1);
    let copy = copies[0].as_u64().unwrap();
    assert!(aligned(&s, copy));
    assert!(whole(&points(&s, copy)), "{:?}", points(&s, copy));
    assert_eq!(points(&s, id), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
}

/// Type, images and groups cannot be aligned: the command is an error and nothing changes, also
/// for a path selected with one of them.
#[test]
fn type_and_images_cannot_be_aligned() {
    let mut s = new_doc();
    let p = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let before = points(&s, p);
    let text = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    let png = crate::tests_links::png(4, 4, [255, 0, 0]);
    s.execute("file.place", &json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    let image = {
        let st = s.doc().unwrap();
        let id = st.selection.objects[0];
        assert!(matches!(st.doc.node(id).unwrap().kind, NodeKind::Image(_)));
        id.0
    };
    let steps = undo_len(&s);
    for ids in [json!([text]), json!([image]), json!([p, text])] {
        let e = s.execute("object.setPixelAligned", &json!({"ids": ids})).unwrap_err().to_string();
        assert!(e.contains("only paths and compound paths"), "{ids}: {e}");
        assert_eq!(undo_len(&s), steps, "{ids}");
        assert!(!aligned(&s, p));
        assert_eq!(points(&s, p), before);
    }
    let e = s.execute("object.setPixelAligned", &json!({"ids": [p], "on": "yes"})).unwrap_err().to_string();
    assert!(e.contains("`on` must be true or false"), "{e}");
    assert_eq!(undo_len(&s), steps);
}

/// The property is saved in the native file and read back; an object without it is saved without
/// the key and reads back off.
#[test]
fn the_property_is_saved_and_read_back() {
    let mut s = new_doc();
    let a = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let b = path(&mut s, "M110.3 20.6 L140.7 20.6 L140.7 30.3 L110.3 30.3 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [a]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert!(back.node(NodeId(a)).unwrap().extras().pixel_aligned);
    assert!(!back.node(NodeId(b)).unwrap().extras().pixel_aligned);
    let plain: Value = serde_json::to_value(d.node(NodeId(b)).unwrap()).unwrap();
    assert!(plain.get("pixel_aligned").is_none(), "{plain}");
    let node = s.execute("document.node", &json!({"id": a})).unwrap();
    assert_eq!(node["pixel_aligned"], true, "{node}");
}

/// A copy of a pixel-aligned path that Duplicate or Paste moves by a fractional offset is snapped
/// to the pixel grid and keeps the property, and so is a pixel-aligned object slice that moves.
#[test]
fn duplicates_and_pastes_keep_it_aligned() {
    let mut s = new_doc();
    let id = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [id]})).unwrap();
    s.execute("edit.duplicate", &json!({"dx": 100.3, "dy": 0.4})).unwrap();
    let copy = s.doc().unwrap().selection.objects[0].0;
    assert_ne!(copy, id);
    assert!(aligned(&s, copy));
    assert_eq!(points(&s, copy), [(110.0, 21.0), (141.0, 21.0), (141.0, 30.0), (110.0, 30.0)]);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({"dx": 0.3, "dy": 50.4})).unwrap();
    let pasted = s.doc().unwrap().selection.objects[0].0;
    assert!(pasted != id && pasted != copy);
    assert!(aligned(&s, pasted));
    assert_eq!(points(&s, pasted), [(10.0, 71.0), (41.0, 71.0), (41.0, 80.0), (10.0, 80.0)]);
    // Moving an object slice moves its object, which snaps too.
    s.execute("object.slice.make", &json!({"ids": [pasted]})).unwrap();
    s.execute("object.slice.move", &json!({"slices": [pasted], "dx": 0.3, "dy": 0.4})).unwrap();
    assert_eq!(points(&s, pasted), [(10.0, 71.0), (41.0, 71.0), (41.0, 80.0), (10.0, 80.0)]);
}

/// Pixel-aligned art of a linked opacity mask snaps when its object moves.
#[test]
fn the_art_of_a_linked_opacity_mask_keeps_it_aligned() {
    let mut s = new_doc();
    let o = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    let m = path(&mut s, "M12 23 L39 23 L39 28 L12 28 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [m]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [o, m]})).unwrap();
    let mask_points = |s: &Session, id: u64| {
        let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
        let mask = n.extras().mask.clone().expect("an opacity mask");
        assert!(mask.art.extras().pixel_aligned);
        mask.art.path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect::<Vec<_>>()
    };
    s.execute("select.set", &json!({"ids": [o]})).unwrap();
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.4})).unwrap();
    assert_eq!(mask_points(&s, o), [(12.0, 23.0), (39.0, 23.0), (39.0, 28.0), (12.0, 28.0)]);
    // A pixel-aligned compound path made with the masked path at the back takes its mask.
    // The masked path in front keeps its own mask inside it.
    let other = path(&mut s, "M110 21 L141 21 L141 30 L110 30 Z", 2.0);
    let om = path(&mut s, "M112 23 L139 23 L139 28 L112 28 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [om]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [other, om]})).unwrap();
    s.execute("select.set", &json!({"ids": [o, other]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [c]})).unwrap();
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.4})).unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(o)).unwrap().extras().mask.is_none());
    assert!(whole(&mask_points(&s, c)), "{:?}", mask_points(&s, c));
    assert!(whole(&mask_points(&s, other)), "{:?}", mask_points(&s, other));
}

/// The start point of path object `id`'s placed gradient fill.
fn gradient_start(s: &Session, id: u64) -> (f64, f64) {
    let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
    let Some(vectorcraft_color::Paint::Gradient(g)) = n.appearance.paint_at(None, true) else { panic!("no gradient fill") };
    let p = g.geom.expect("a placed gradient").start;
    (p.x, p.y)
}

/// A placed gradient moves with a pixel-aligned path when a stroke edit snaps it.
#[test]
fn placed_gradients_follow_the_snapped_path() {
    let mut s = new_doc();
    let id = path(&mut s, "M10 21 L41 21 L41 30 L10 30 Z", 2.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}, "ids": [id]})).unwrap();
    {
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(id)).unwrap();
        let bounds = n.geometric_bounds().unwrap();
        let Some(vectorcraft_doc::AppearanceItem::Fill(f)) = n.appearance.items.iter_mut().find(|i| i.is_fill()) else { panic!("no fill") };
        let vectorcraft_color::Paint::Gradient(g) = &mut f.paint else { panic!("no gradient fill") };
        g.pin(bounds);
    }
    s.execute("object.setPixelAligned", &json!({"ids": [id]})).unwrap();
    let before = gradient_start(&s, id);
    let i = strokes(&s, id)[0].0;
    s.execute("appearance.setItem", &json!({"ids": [id], "index": i, "weight": 1})).unwrap();
    assert_eq!(points(&s, id), [(10.5, 21.5), (41.5, 21.5), (41.5, 30.5), (10.5, 30.5)]);
    assert!(close(gradient_start(&s, id), (before.0 + 0.5, before.1 + 0.5)), "{:?} from {before:?}", gradient_start(&s, id));
}

/// The paint-order indices of path object `id`'s strokes, and their weights.
fn strokes(s: &Session, id: u64) -> Vec<(usize, f64)> {
    let n = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
    n.appearance
        .items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| match it {
            vectorcraft_doc::AppearanceItem::Stroke(st) => Some((i, st.width)),
            _ => None,
        })
        .collect()
}

/// Whether every coordinate is a whole number of points plus a half (within rounding error).
fn halves(points: &[(f64, f64)]) -> bool {
    points.iter().all(|(x, y)| ((x - 0.5) - (x - 0.5).round()).abs() < 1e-9 && ((y - 0.5) - (y - 0.5).round()).abs() < 1e-9)
}

/// Appearance edits that add, remove, hide, repaint or reweigh a stroke snap a pixel-aligned path
/// again: Appearance panel item edits, Remove Item, Add New Stroke, Clear Appearance, Reduce to
/// Basic Appearance, Show All Hidden Attributes, moving or copying an appearance,
/// `paint.setStroke`, a graphic style and the Eyedropper. The edges go to half
/// points while a visible, painted centered stroke has an odd weight, otherwise to whole points.
#[test]
fn appearance_edits_keep_it_aligned() {
    let mut s = new_doc();
    let b = path(&mut s, "M110.3 20.6 L140.7 20.6 L140.7 30.3 L110.3 30.3 Z", 2.2);
    let c = path(&mut s, "M210.3 20.6 L240.7 20.6 L240.7 30.3 L210.3 30.3 Z", 1.0);
    s.execute("graphicStyle.new", &json!({"id": c, "name": "One"})).unwrap();
    let a = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"ids": [a]})).unwrap();
    assert!(whole(&points(&s, a)));
    let top = |s: &Session| strokes(s, a).last().map(|(i, _)| *i).unwrap();
    let i = top(&s);
    s.execute("appearance.setItem", &json!({"ids": [a], "index": i, "weight": 3.3})).unwrap();
    assert_eq!(strokes(&s, a).last().unwrap().1, 3.0);
    assert!(halves(&points(&s, a)), "weight: {:?}", points(&s, a));
    // Hiding and showing the stroke again puts the path back where it was.
    let shown = points(&s, a);
    for _ in 0..2 {
        s.execute("appearance.setItem", &json!({"ids": [a], "index": i, "visible": false})).unwrap();
        assert!(whole(&points(&s, a)), "hidden: {:?}", points(&s, a));
        s.execute("appearance.setItem", &json!({"ids": [a], "index": i, "visible": true})).unwrap();
        assert_eq!(points(&s, a), shown);
    }
    s.execute("paint.setStroke", &json!({"ids": [a], "none": true})).unwrap();
    assert!(whole(&points(&s, a)), "no paint: {:?}", points(&s, a));
    s.execute("paint.setStroke", &json!({"ids": [a], "color": "#00ff00"})).unwrap();
    assert_eq!(strokes(&s, a).last().unwrap().1, 1.0);
    assert!(halves(&points(&s, a)), "painted: {:?}", points(&s, a));
    let i = top(&s);
    s.execute("appearance.removeItem", &json!({"ids": [a], "index": i})).unwrap();
    assert!(strokes(&s, a).is_empty());
    assert!(whole(&points(&s, a)), "removed: {:?}", points(&s, a));
    s.execute("appearance.addStroke", &json!({"ids": [a]})).unwrap();
    assert!(halves(&points(&s, a)), "added: {:?}", points(&s, a));
    s.execute("appearance.clear", &json!({"ids": [a]})).unwrap();
    assert!(whole(&points(&s, a)), "cleared: {:?}", points(&s, a));
    s.execute("graphicStyle.apply", &json!({"ids": [a], "name": "One"})).unwrap();
    assert!(halves(&points(&s, a)), "style: {:?}", points(&s, a));
    s.execute("appearance.copyFrom", &json!({"source": b, "ids": [a]})).unwrap();
    assert_eq!(strokes(&s, a).last().unwrap().1, 2.0);
    assert!(whole(&points(&s, a)), "eyedropper: {:?}", points(&s, a));
    // A 1 pt stroke below a 2 pt one: half points, and whole points once Reduce to Basic Appearance
    // keeps only the top stroke.
    let i = top(&s);
    s.execute("appearance.setItem", &json!({"ids": [a], "index": i, "weight": 1})).unwrap();
    s.execute("appearance.addStroke", &json!({"ids": [a]})).unwrap();
    let i = top(&s);
    s.execute("appearance.setItem", &json!({"ids": [a], "index": i, "weight": 2})).unwrap();
    assert_eq!(strokes(&s, a).iter().map(|(_, w)| *w).collect::<Vec<_>>(), [1.0, 2.0]);
    assert!(halves(&points(&s, a)), "two strokes: {:?}", points(&s, a));
    s.execute("appearance.reduceToBasic", &json!({"ids": [a]})).unwrap();
    assert_eq!(strokes(&s, a).iter().map(|(_, w)| *w).collect::<Vec<_>>(), [2.0]);
    assert!(whole(&points(&s, a)), "reduced: {:?}", points(&s, a));
    // Show All Hidden Attributes, and moving or copying an appearance onto or off the path.
    let i = top(&s);
    s.execute("appearance.setItem", &json!({"ids": [a], "index": i, "weight": 1})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [a], "index": i, "visible": false})).unwrap();
    assert!(whole(&points(&s, a)), "hidden: {:?}", points(&s, a));
    s.execute("appearance.showAllHidden", &json!({"ids": [a]})).unwrap();
    assert!(halves(&points(&s, a)), "show all: {:?}", points(&s, a));
    s.execute("appearance.transfer", &json!({"source": b, "target": a, "copy": true})).unwrap();
    assert!(whole(&points(&s, a)), "copied onto: {:?}", points(&s, a));
    let i = top(&s);
    s.execute("appearance.setItem", &json!({"ids": [a], "index": i, "weight": 1})).unwrap();
    assert!(halves(&points(&s, a)), "1 pt: {:?}", points(&s, a));
    s.execute("appearance.transfer", &json!({"source": a, "target": c})).unwrap();
    assert!(whole(&points(&s, a)), "moved off: {:?}", points(&s, a));
    // A path that is not aligned keeps its coordinates through the same edits.
    let before = points(&s, b);
    s.execute("appearance.setItem", &json!({"ids": [b], "index": strokes(&s, b)[0].0, "weight": 3.3})).unwrap();
    s.execute("appearance.addStroke", &json!({"ids": [b]})).unwrap();
    assert_eq!(points(&s, b), before);
}

#[test]
fn patterns_follow_the_snap_with_transform_patterns() {
    let mut s = new_doc();
    let tile = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [tile], "color": "#ff0000"})).unwrap();
    s.execute("select.set", &json!({"ids": [tile]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    let a = path(&mut s, "M 100 100 L 150 100 L 150 150 L 100 150 Z", 2.0);
    s.execute("paint.setFill", &json!({"ids": [a], "swatch": "Dots"})).unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [a]})).unwrap();
    let tiles = |s: &Session| {
        let n = s.doc().unwrap().doc.node(NodeId(a)).unwrap().clone();
        let vectorcraft_color::Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("no pattern fill") };
        xf.as_coeffs()
    };
    let (before, xf) = (points(&s, a), tiles(&s));
    // The move snaps the path back to where it was, and its tiles go back with it.
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.0, "patterns": true})).unwrap();
    assert_eq!(points(&s, a), before);
    assert!(tiles(&s).iter().zip(xf).all(|(t, x)| (t - x).abs() < 1e-9), "tiles: {:?}, before {xf:?}", tiles(&s));
    // A move that the snap keeps moves the tiles as far as the path.
    s.execute("object.move", &json!({"dx": 0.7, "dy": 0.0, "patterns": true})).unwrap();
    assert_eq!(points(&s, a)[0], (before[0].0 + 1.0, before[0].1));
    assert!((tiles(&s)[4] - (xf[4] + 1.0)).abs() < 1e-9, "tiles: {:?}, before {xf:?}", tiles(&s));
}

#[test]
fn objects_on_path_members_stay_on_the_grid() {
    let mut s = new_doc();
    let spine = s.execute("path.create", &json!({"d": "M 0.3 100.4 L 300.3 100.4"})).unwrap()["id"].as_u64().unwrap();
    let a = path(&mut s, "M 10 10 L 30 10 L 30 30 L 10 30 Z", 2.0);
    s.execute("object.objectsOnPath.attach", &json!({"path": spine, "ids": [a]})).unwrap();
    assert!(!whole(&points(&s, a)), "placed: {:?}", points(&s, a));
    // Placing the member on the path after the edit must not move it off the grid again.
    s.execute("object.setPixelAligned", &json!({"ids": [a]})).unwrap();
    assert!(whole(&points(&s, a)), "aligned: {:?}", points(&s, a));
    // Editing the path places the member again, and it goes back on the grid.
    let anchors = json!([{"x": 0.6, "y": 120.7}, {"x": 300.6, "y": 120.7}]);
    s.execute("path.setAnchors", &json!({"id": spine, "subpaths": [{"anchors": anchors, "closed": false}]})).unwrap();
    let placed = points(&s, a);
    assert_eq!(placed.len(), 4, "{placed:?}");
    assert!(whole(&placed), "path edited: {placed:?}");
    assert!(placed.iter().all(|(_, y)| *y > 105.0), "followed the path: {placed:?}");
}

fn align_new(s: &Session) -> bool {
    s.doc().unwrap().doc.setup.align_new_objects_to_pixel_grid
}

/// Align New Objects to Pixel Grid (`document.setup`): while it is on, a rectangle and an open path
/// drawn in the document are pixel-aligned and snapped in the step that makes them, and type is
/// not; art already in the document, duplicates and pastes keep their own setting; turning it off
/// leaves the next drawing as it is drawn, and the object's own setting can be turned off while
/// the document's stays on.
#[test]
fn align_new_objects_makes_new_paths_pixel_aligned() {
    let mut s = new_doc();
    assert!(!align_new(&s));
    assert_eq!(s.execute("document.setup", &json!({})).unwrap()["alignNewObjectsToPixelGrid"], false);
    let old = path(&mut s, "M10.3 120.6 L40.7 120.6 L40.7 130.3 L10.3 130.3 Z", 2.0);
    let old_points = points(&s, old);
    let steps = undo_len(&s);
    let r = s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    assert_eq!(r["alignNewObjectsToPixelGrid"], true);
    assert!(align_new(&s));
    assert_eq!(undo_len(&s), steps + 1, "one undo step");
    // Art already in the document stays as it was.
    assert!(!aligned(&s, old));
    assert_eq!(points(&s, old), old_points);
    // A rectangle is drawn pixel-aligned: with the 2 pt stroke `path` left as the current one, its
    // edges go to whole points.
    let steps = undo_len(&s);
    let rect = s.execute("shape.rectangle", &json!({"x": 10.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
    assert!(aligned(&s, rect));
    assert_eq!(points(&s, rect), [(10.0, 21.0), (41.0, 21.0), (41.0, 30.0), (10.0, 30.0)]);
    assert_eq!(undo_len(&s), steps + 1, "made and snapped in one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(rect)).is_none());
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(aligned(&s, rect));
    // An open path from the Pen.
    let line = s.execute("path.create", &json!({"anchors": [{"x": 50.3, "y": 60.2}, {"x": 90.6, "y": 60.2}]})).unwrap()["id"].as_u64().unwrap();
    assert!(aligned(&s, line));
    // Its horizontal segment goes to a whole point.
    assert_eq!(points(&s, line).len(), 2);
    assert!(points(&s, line).iter().all(|(_, y)| *y == 60.0), "{:?}", points(&s, line));
    // Type cannot be pixel-aligned.
    let text = s.execute("text.create", &json!({"x": 10.3, "y": 200.6, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    assert!(!aligned(&s, text));
    // A duplicate and a paste of art that is not pixel-aligned keep it so.
    s.execute("select.set", &json!({"ids": [old]})).unwrap();
    s.execute("edit.duplicate", &json!({"dx": 100.3, "dy": 0.4})).unwrap();
    let copy = s.doc().unwrap().selection.objects[0].0;
    assert!(copy != old && !aligned(&s, copy));
    s.execute("select.set", &json!({"ids": [old]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let pasted = s.doc().unwrap().selection.objects[0].0;
    assert!(pasted != old && pasted != copy && !aligned(&s, pasted));
    // The object's own setting turns off while the document's stays on.
    s.execute("object.setPixelAligned", &json!({"ids": [rect], "on": false})).unwrap();
    assert!(!aligned(&s, rect) && align_new(&s));
    // Off: the next rectangle is drawn as it is given, and the first one stays pixel-aligned.
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": false})).unwrap();
    let plain = s.execute("shape.rectangle", &json!({"x": 10.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
    assert!(!aligned(&s, plain));
    let drawn = [(10.3, 20.6), (40.7, 20.6), (40.7, 30.3), (10.3, 30.3)];
    assert_eq!(points(&s, plain).len(), drawn.len());
    assert!(points(&s, plain).iter().zip(drawn).all(|(a, b)| close(*a, b)), "{:?}", points(&s, plain));
    assert!(aligned(&s, line));
    // A value that is not true or false changes nothing.
    let steps = undo_len(&s);
    assert!(s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": "yes"})).is_err());
    assert!(!align_new(&s));
    assert_eq!(undo_len(&s), steps);
}

/// While Align New Objects to Pixel Grid is on, the paths of a new rectangular grid, polar grid
/// and flare are pixel-aligned (the group is not), and a new 3D Box add-on shape is snapped as
/// Align to Pixel Grid snaps the same box drawn without it.
#[test]
fn align_new_objects_reaches_grids_flares_and_add_on_shapes() {
    let mut s = new_doc();
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    let doc = |s: &Session| s.doc().unwrap().doc.clone();
    let children = |s: &Session, id: u64| -> Vec<u64> { doc(s).node(NodeId(id)).unwrap().children().unwrap().iter().map(|c| c.id.0).collect() };
    let grid = s.execute("shape.rectangularGrid", &json!({"x": 10.3, "y": 20.6, "width": 100.4, "height": 50.7})).unwrap()["id"].as_u64().unwrap();
    assert!(!aligned(&s, grid));
    let lines = children(&s, grid);
    assert!(!lines.is_empty() && lines.iter().all(|id| aligned(&s, *id)));
    // Under the 1 pt stroke, a divider sits on a half point across its length, and the frame
    // has every corner on half points.
    let half = |v: f64| ((v - 0.5) - (v - 0.5).round()).abs() < 1e-9;
    let snapped =
        |p: &[(f64, f64)]| halves(p) || (p.iter().all(|q| q.1 == p[0].1) && half(p[0].1)) || (p.iter().all(|q| q.0 == p[0].0) && half(p[0].0));
    assert!(lines.iter().all(|id| snapped(&points(&s, *id))), "{:?}", lines.iter().map(|id| points(&s, *id)).collect::<Vec<_>>());
    let polar = s.execute("shape.polarGrid", &json!({"x": 200.3, "y": 20.6, "width": 80.4, "height": 80.7})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(children(&s, polar).len(), 11, "the outer ellipse, five rings and five spokes");
    assert!(!aligned(&s, polar) && children(&s, polar).iter().all(|id| aligned(&s, *id)));
    let flare = s.execute("shape.flare", &json!({"cx": 100.3, "cy": 200.6})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(children(&s, flare).len(), 13, "the halo, the rays, the center and ten rings");
    assert!(!aligned(&s, flare) && children(&s, flare).iter().all(|id| aligned(&s, *id)));
    // Seen straight on, the box's front face has horizontal and vertical edges to snap.
    let params = json!({"x": 20.3, "y": 300.6, "width": 60.4, "height": 40.7, "angleX": 0, "angleY": 0, "angleZ": 0});
    let drawn = s.execute("addon.shapes.box3d", &params).unwrap()["id"].as_u64().unwrap();
    assert!(aligned(&s, drawn));
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": false})).unwrap();
    let later = s.execute("addon.shapes.box3d", &params).unwrap()["id"].as_u64().unwrap();
    assert!(!aligned(&s, later));
    let unaligned = points(&s, later);
    s.execute("object.setPixelAligned", &json!({"ids": [later]})).unwrap();
    assert_eq!(points(&s, drawn), points(&s, later));
    assert_ne!(points(&s, drawn), unaligned, "the box has segments to snap");
}

/// A stroke weight below 1 pt on a pixel-aligned path is kept as it was set, by `stroke.set`, by
/// Stroke Weight Down from 1 pt and for art drawn with it, and the path still snaps, its horizontal
/// and vertical segments on whole points (the painted edges of the thin stroke fall between grid
/// lines); a weight of 1 pt or more still becomes whole. Covers the lines of a rectangular
/// grid drawn while Align New Objects to Pixel Grid is on (#11244).
#[test]
fn a_stroke_weight_below_one_point_is_kept() {
    let mut s = new_doc();
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    let grid = s.execute("shape.rectangularGrid", &json!({"x": 10.3, "y": 20.6, "width": 100.4, "height": 50.7})).unwrap()["id"].as_u64().unwrap();
    let lines: Vec<u64> = s.doc().unwrap().doc.node(NodeId(grid)).unwrap().children().unwrap().iter().map(|c| c.id.0).collect();
    assert!(lines.len() > 1, "the grid has a frame and dividers: {lines:?}");
    s.execute("select.set", &json!({"ids": [grid]})).unwrap();
    let steps = undo_len(&s);
    s.execute("stroke.set", &json!({"weight": 0.5})).unwrap();
    assert_eq!(undo_len(&s), steps + 1);
    assert!(
        lines.iter().all(|id| aligned(&s, *id) && !strokes(&s, *id).is_empty() && strokes(&s, *id).iter().all(|(_, w)| *w == 0.5)),
        "{:?}",
        lines.iter().map(|id| strokes(&s, *id)).collect::<Vec<_>>()
    );
    // A weight that is not odd puts a divider on a whole point across its length, and the frame
    // has every corner on whole points.
    let on_whole = |p: &[(f64, f64)]| {
        whole(p) || (p.iter().all(|q| q.1 == p[0].1) && p[0].1 == p[0].1.round()) || (p.iter().all(|q| q.0 == p[0].0) && p[0].0 == p[0].0.round())
    };
    assert!(lines.iter().all(|id| on_whole(&points(&s, *id))), "{:?}", lines.iter().map(|id| points(&s, *id)).collect::<Vec<_>>());
    // A rectangle drawn with the 0.5 pt stroke keeps it.
    let rect = s.execute("shape.rectangle", &json!({"x": 10.3, "y": 200.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
    assert!(aligned(&s, rect));
    assert_eq!(strokes(&s, rect).iter().map(|(_, w)| *w).collect::<Vec<_>>(), [0.5]);
    assert_eq!(points(&s, rect), [(10.0, 201.0), (41.0, 201.0), (41.0, 210.0), (10.0, 210.0)]);
    // Stroke Weight Down from 1 pt goes below it.
    s.execute("stroke.set", &json!({"weight": 1})).unwrap();
    s.execute("stroke.weightDown", &json!({})).unwrap();
    let w = s.doc().unwrap().doc.node(NodeId(rect)).unwrap().appearance.stroke_width();
    assert!(w > 0.0 && w < 1.0, "{w}");
    // 1 pt or more still becomes whole.
    s.execute("stroke.set", &json!({"weight": 1.4})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(NodeId(rect)).unwrap().appearance.stroke_width(), 1.0);
    // Turning the property on keeps a weight below 1 pt too.
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": false})).unwrap();
    let plain = path(&mut s, "M110.3 20.6 L140.7 20.6 L140.7 30.3 L110.3 30.3 Z", 0.3);
    assert!(!aligned(&s, plain));
    s.execute("object.setPixelAligned", &json!({"ids": [plain]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(NodeId(plain)).unwrap().appearance.stroke_width(), 0.3);
    assert_eq!(points(&s, plain), [(110.0, 21.0), (141.0, 21.0), (141.0, 30.0), (110.0, 30.0)]);
}

/// The document's Align New Objects to Pixel Grid is saved in the native file only when on and
/// read back; a file from before it opens with it off.
#[test]
fn align_new_objects_is_saved_and_read_back() {
    let mut s = new_doc();
    let off = serde_json::to_value(&s.doc().unwrap().doc.setup).unwrap();
    assert!(off.get("alignNewObjectsToPixelGrid").is_none(), "{off}");
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert!(!back.setup.align_new_objects_to_pixel_grid);
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    let on = serde_json::to_value(&s.doc().unwrap().doc.setup).unwrap();
    assert_eq!(on["alignNewObjectsToPixelGrid"], true);
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert!(back.setup.align_new_objects_to_pixel_grid);
    let mut older = on;
    older.as_object_mut().unwrap().remove("alignNewObjectsToPixelGrid");
    assert!(!serde_json::from_value::<vectorcraft_doc::DocSetup>(older).unwrap().align_new_objects_to_pixel_grid);
}

fn selected_ids(s: &Session) -> Vec<u64> {
    let mut ids: Vec<u64> = s.doc().unwrap().selection.objects.iter().map(|i| i.0).collect();
    ids.sort_unstable();
    ids
}

/// Select › Object › Not Aligned to Pixel Grid selects the paths and compound paths whose
/// property is off, whole coordinates or not, in groups too, and replaces the selection; a compound
/// path counts as one object; type, guides and aligned paths stay out; the art, its property and
/// the undo history stay as they are.
#[test]
fn not_aligned_to_pixel_grid_selects_paths_without_the_property() {
    let mut s = new_doc();
    let fractional = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 1.0);
    let whole_but_off = path(&mut s, "M50 50 L60 50 L60 60 L50 60 Z", 1.0);
    let on = path(&mut s, "M70.4 70 L80 70 L80 80 L70.4 80 Z", 1.0);
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let guide = path(&mut s, "M0 200 L400 200", 1.0);
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("text.create", &json!({"x": 100, "y": 100, "text": "type"})).unwrap();
    let m1 = path(&mut s, "M100 100 L120 100 L120 120 L100 120 Z", 1.0);
    let m2 = path(&mut s, "M130 100 L150 100 L150 120 L130 120 Z", 1.0);
    s.execute("select.set", &json!({"ids": [m1, m2]})).unwrap();
    let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    let grouped = path(&mut s, "M200 200 L210 200 L210 210 L200 210 Z", 1.0);
    s.execute("object.group", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [on]})).unwrap();
    let before = points(&s, fractional);
    let steps = undo_len(&s);
    let r = s.execute("select.object.notAlignedToPixelGrid", &json!({})).unwrap();
    let mut want = vec![fractional, whole_but_off, compound, grouped];
    want.sort_unstable();
    assert_eq!(r["count"], 4);
    assert_eq!(selected_ids(&s), want);
    assert!(!selected_ids(&s).contains(&guide));
    assert_eq!(points(&s, fractional), before);
    assert!(!aligned(&s, fractional) && aligned(&s, on));
    assert_eq!(undo_len(&s), steps);
    // With every such object aligned, nothing is selected.
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let r = s.execute("select.object.notAlignedToPixelGrid", &json!({})).unwrap();
    assert_eq!(r["count"], 0);
    assert!(selected_ids(&s).is_empty());
}

/// Not Aligned to Pixel Grid leaves out hidden and locked paths and, in isolation mode, the art
/// outside the isolated group.
#[test]
fn not_aligned_to_pixel_grid_leaves_out_what_cant_be_selected() {
    let mut s = new_doc();
    let hidden = path(&mut s, "M10 10 L20 10 L20 20 L10 20 Z", 1.0);
    s.execute("object.setProps", &json!({"ids": [hidden], "visible": false})).unwrap();
    let locked = path(&mut s, "M30 10 L40 10 L40 20 L30 20 Z", 1.0);
    s.execute("object.setProps", &json!({"ids": [locked], "locked": true})).unwrap();
    let outside = path(&mut s, "M50 10 L60 10 L60 20 L50 20 Z", 1.0);
    let inside = path(&mut s, "M70 10 L80 10 L80 20 L70 20 Z", 1.0);
    let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.execute("select.object.notAlignedToPixelGrid", &json!({})).unwrap()["count"], 2);
    assert_eq!(selected_ids(&s), {
        let mut v = vec![outside, inside];
        v.sort_unstable();
        v
    });
    s.execute("object.isolate", &json!({"id": g})).unwrap();
    assert_eq!(s.execute("select.object.notAlignedToPixelGrid", &json!({})).unwrap()["count"], 1);
    assert_eq!(selected_ids(&s), vec![inside]);
}

/// Run Not Aligned to Pixel Grid with `before` selected, check that it makes no undo step and that
/// its count is the number of objects it selected → the selected ids, sorted.
fn not_aligned(s: &mut Session, before: &[u64]) -> Vec<u64> {
    s.execute("select.set", &json!({ "ids": before })).unwrap();
    let steps = undo_len(s);
    let r = s.execute("select.object.notAlignedToPixelGrid", &json!({})).unwrap();
    let ids = selected_ids(s);
    assert_eq!(r["count"], json!(ids.len()), "{r}");
    assert_eq!(undo_len(s), steps);
    ids
}

fn sorted(mut ids: Vec<u64>) -> Vec<u64> {
    ids.sort_unstable();
    ids
}

/// What Select All selects, sorted.
fn all_ids(s: &mut Session) -> Vec<u64> {
    s.execute("select.all", &json!({})).unwrap();
    selected_ids(s)
}

fn kind(s: &Session, id: u64) -> NodeKind {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind.clone()
}

/// Images, symbol instances, point type, area type and type on a path cannot take the property, so
/// Not Aligned to Pixel Grid leaves them out though Select All selects them; the path a symbol was
/// made from is the symbol's art, not an object of the document.
#[test]
fn not_aligned_to_pixel_grid_leaves_out_images_symbol_instances_and_type() {
    let mut s = new_doc();
    let p = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 1.0);
    let png = crate::tests_links::png(4, 4, [255, 0, 0]);
    s.execute("file.place", &json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    let image = s.doc().unwrap().selection.objects[0].0;
    let art = path(&mut s, "M60.5 60 L80 60 L80 80 L60.5 80 Z", 1.0);
    let made = s.execute("symbol.new", &json!({"name": "Mark", "ids": [art]})).unwrap()["id"].as_u64().unwrap();
    let placed = s.execute("symbol.place", &json!({"name": "Mark", "x": 200.3, "y": 200.3})).unwrap()["id"].as_u64().unwrap();
    let point = s.execute("text.create", &json!({"x": 100, "y": 100, "text": "point"})).unwrap()["id"].as_u64().unwrap();
    let frame = json!({"width": 80.5, "height": 40.5});
    let area = s.execute("text.create", &json!({"x": 100, "y": 150, "text": "area", "area": frame})).unwrap()["id"].as_u64().unwrap();
    let on_path = path(&mut s, "M10.5 300 C100 250 200 350 300.5 300", 1.0);
    let on_path = s.execute("text.createInPath", &json!({"path": on_path, "mode": "onPath", "text": "on a path"})).unwrap()["id"].as_u64().unwrap();
    let in_path = path(&mut s, "M250.5 20.5 L350 20.5 L350 90 L250.5 90 Z", 1.0);
    let in_path = s.execute("text.createInPath", &json!({"path": in_path, "mode": "area", "text": "in a path"})).unwrap()["id"].as_u64().unwrap();
    assert!(matches!(kind(&s, image), NodeKind::Image(_)));
    for id in [made, placed] {
        assert!(matches!(kind(&s, id), NodeKind::SymbolInstance { .. }), "{id}");
    }
    for id in [point, area, on_path, in_path] {
        assert!(matches!(kind(&s, id), NodeKind::Text(_)), "{id}");
    }
    assert!(s.doc().unwrap().doc.node(NodeId(art)).is_none());
    assert_eq!(all_ids(&mut s), sorted(vec![p, image, made, placed, point, area, on_path, in_path]));
    assert_eq!(not_aligned(&mut s, &[image, made, point]), vec![p]);
    // With the path aligned, nothing is left to select.
    s.execute("object.setPixelAligned", &json!({"ids": [p]})).unwrap();
    assert_eq!(not_aligned(&mut s, &[placed]), Vec::<u64>::new());
}

/// Paths on a template layer, in a hidden or locked sublayer or on a locked artboard are left out,
/// as Select All leaves them out; paths in an unlocked visible sublayer are selected.
#[test]
fn not_aligned_to_pixel_grid_leaves_out_template_layers_locked_sublayers_and_locked_artboards() {
    let mut s = new_doc();
    s.execute("artboard.new", &json!({"x": 500, "y": 0, "width": 100, "height": 100})).unwrap();
    let main = s.doc().unwrap().doc.layers[0].id.0;
    let free = path(&mut s, "M10 10 L20 10 L20 20 L10 20 Z", 1.0);
    let on_locked_board = path(&mut s, "M510 10 L520 10 L520 20 L510 20 Z", 1.0);
    let template = s.execute("layer.new", &json!({"name": "Trace"})).unwrap()["id"].as_u64().unwrap();
    let traced = path(&mut s, "M30 10 L40 10 L40 20 L30 20 Z", 1.0);
    s.execute("layer.setProps", &json!({"id": template, "template": true})).unwrap();
    let sub = |s: &mut Session, name: &str, d: &str| {
        let l = s.execute("layer.newSublayer", &json!({"parent": main, "name": name})).unwrap()["id"].as_u64().unwrap();
        s.execute("layer.setCurrent", &json!({"id": l})).unwrap();
        (l, path(s, d, 1.0))
    };
    let (_, in_sublayer) = sub(&mut s, "Open", "M50 10 L60 10 L60 20 L50 20 Z");
    let (hidden, in_hidden) = sub(&mut s, "Hidden", "M70 10 L80 10 L80 20 L70 20 Z");
    let (locked, in_locked) = sub(&mut s, "Locked", "M90 10 L100 10 L100 20 L90 20 Z");
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    s.execute("layer.setProps", &json!({"id": locked, "locked": true})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    let all = all_ids(&mut s);
    for id in [traced, in_hidden, in_locked, on_locked_board] {
        assert!(!all.contains(&id), "{id}");
    }
    assert_eq!(not_aligned(&mut s, &[free]), sorted(vec![free, in_sublayer]));
    // Unlocked, the artboard's path is selected again.
    s.execute("artboard.setProps", &json!({"index": 1, "locked": false})).unwrap();
    assert_eq!(not_aligned(&mut s, &[free]), sorted(vec![free, in_sublayer, on_locked_board]));
}

/// A clipping path and the paths it clips are selected, not their clip group; a path with a drop
/// shadow or a Gaussian Blur is selected as the path it is, and its effects are not objects.
#[test]
fn not_aligned_to_pixel_grid_selects_clipping_paths_and_paths_with_effects() {
    let mut s = new_doc();
    let clipped = path(&mut s, "M10.5 10 L60 10 L60 60 L10.5 60 Z", 1.0);
    let clip = path(&mut s, "M20.5 20 L50 20 L50 50 L20.5 50 Z", 1.0);
    s.execute("select.set", &json!({"ids": [clipped, clip]})).unwrap();
    let group = s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    let shadowed = path(&mut s, "M100.5 10 L150 10 L150 60 L100.5 60 Z", 1.0);
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [shadowed]})).unwrap();
    let blurred = path(&mut s, "M200.5 10 L250 10 L250 60 L200.5 60 Z", 1.0);
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}, "ids": [blurred]})).unwrap();
    assert!(matches!(kind(&s, group), NodeKind::Group { .. }));
    for id in [shadowed, blurred] {
        assert!(!s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.effects.is_empty(), "{id}");
    }
    let want = sorted(vec![clipped, clip, shadowed, blurred]);
    assert_eq!(not_aligned(&mut s, &[group]), want);
    // Object › Align to Pixel Grid takes each object selected; then nothing is left to select.
    s.execute("object.setPixelAligned", &json!({"ids": want})).unwrap();
    assert_eq!(not_aligned(&mut s, &[group]), Vec::<u64>::new());
}

/// The filter looks into blends, envelopes, repeats and Intertwine groups and selects the paths
/// they are made of, not the objects that hold them; Align to Pixel Grid takes that selection, and
/// then nothing is left to select.
#[test]
fn not_aligned_to_pixel_grid_selects_the_paths_of_blends_envelopes_repeats_and_intertwines() {
    let mut s = new_doc();
    let b1 = path(&mut s, "M10.5 10 L30 10 L30 30 L10.5 30 Z", 1.0);
    let b2 = path(&mut s, "M80.5 10 L100 10 L100 30 L80.5 30 Z", 1.0);
    s.execute("select.set", &json!({"ids": [b1, b2]})).unwrap();
    let blend = s.execute("object.blend.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    let warped = path(&mut s, "M10.5 100 L100 100 L100 150 L10.5 150 Z", 1.0);
    let envelope = s.execute("object.envelope.makeWithWarp", &json!({"ids": [warped]})).unwrap()["id"].as_u64().unwrap();
    let tile = path(&mut s, "M200.5 10 L220 10 L220 30 L200.5 30 Z", 1.0);
    let repeat = s.execute("object.repeat.grid", &json!({"ids": [tile], "rows": 2, "cols": 2})).unwrap()["id"].as_u64().unwrap();
    let i1 = path(&mut s, "M200.5 200 L260 200 L260 230 L200.5 230 Z", 1.0);
    let i2 = path(&mut s, "M220.5 180 L240 180 L240 250 L220.5 250 Z", 1.0);
    let intertwine = s.execute("object.intertwine.make", &json!({"ids": [i1, i2]})).unwrap()["id"].as_u64().unwrap();
    assert!(matches!(kind(&s, blend), NodeKind::Blend { .. }));
    assert!(matches!(kind(&s, envelope), NodeKind::Envelope { .. }));
    assert!(matches!(kind(&s, repeat), NodeKind::Repeat(_)));
    assert!(matches!(kind(&s, intertwine), NodeKind::Intertwine { .. }));
    let want = sorted(vec![b1, b2, warped, tile, i1, i2]);
    assert_eq!(not_aligned(&mut s, &[blend, envelope]), want);
    s.execute("object.setPixelAligned", &json!({})).unwrap();
    for id in &want {
        assert!(aligned(&s, *id), "{id}");
    }
    assert_eq!(not_aligned(&mut s, &[repeat, intertwine]), Vec::<u64>::new());
}

/// Gradient meshes, placed documents and ruler guides are left out; a live shape is a path and is
/// selected.
#[test]
fn not_aligned_to_pixel_grid_leaves_out_meshes_placed_documents_and_guides_but_takes_live_shapes() {
    let mut s = new_doc();
    let filled = path(&mut s, "M10.5 10 L60 10 L60 60 L10.5 60 Z", 1.0);
    s.execute("paint.setFill", &json!({"color": "#3366cc"})).unwrap();
    let mesh = s.execute("object.mesh.create", &json!({"ids": [filled], "rows": 2, "cols": 2})).unwrap()["ids"][0].as_u64().unwrap();
    let dir = crate::tests_links::Folder::new("pixelalign-placed");
    let file = dir.file("placed.vectorcraft");
    let mut d = vectorcraft_doc::Document::new(50.0, 50.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.5, 0.5, 40.0, 40.0));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(20, 20, 230));
    let look = vectorcraft_doc::Appearance::basic(paint, vectorcraft_color::Paint::None, 0.0);
    d.insert(Some(layer), 0, vectorcraft_doc::Node::path(id, rect, look)).unwrap();
    crate::tests_links::write(&file, &vectorcraft_format::save_file(&d));
    let placed = s.execute("file.place", &json!({"path": file, "at": [200, 200]})).unwrap()["ids"][0].as_u64().unwrap();
    let guide = path(&mut s, "M0 300.5 L400 300.5", 1.0);
    s.execute("view.guides.make", &json!({})).unwrap();
    let live = s.execute("shape.rectangle", &json!({"x": 100.3, "y": 20.6, "width": 30.4, "height": 9.7})).unwrap()["id"].as_u64().unwrap();
    assert!(matches!(kind(&s, mesh), NodeKind::Mesh(_)));
    assert!(matches!(kind(&s, placed), NodeKind::PlacedDocument(_)));
    assert!(matches!(kind(&s, guide), NodeKind::Path { guide: true, .. }));
    assert!(s.doc().unwrap().doc.node(NodeId(live)).unwrap().live_shape().is_some());
    let all = all_ids(&mut s);
    assert!(all.contains(&mesh) && all.contains(&placed), "{all:?}");
    assert_eq!(not_aligned(&mut s, &[mesh, placed]), vec![live]);
}

/// A compound path goes by its own property, whatever the property of the paths in it (a file can
/// hold paths with the property on inside a compound path): off, it is selected as one object and
/// the paths in it are not; on, it is not selected, though a path in it has the property off.
#[test]
fn not_aligned_to_pixel_grid_takes_a_compound_path_by_its_own_property() {
    let mut s = new_doc();
    let on = path(&mut s, "M10.5 10 L30 10 L30 30 L10.5 30 Z", 1.0);
    let off = path(&mut s, "M50.5 10 L70 10 L70 30 L50.5 30 Z", 1.0);
    s.execute("select.set", &json!({"ids": [on, off]})).unwrap();
    let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(on)).unwrap().extras_mut().pixel_aligned = true;
    assert!(aligned(&s, on) && !aligned(&s, off) && !aligned(&s, compound));
    let other = path(&mut s, "M100 100 L110 100 L110 110 L100 110 Z", 1.0);
    assert_eq!(not_aligned(&mut s, &[other]), sorted(vec![compound, other]));
    s.execute("object.setPixelAligned", &json!({"ids": [compound]})).unwrap();
    assert!(!aligned(&s, off));
    assert_eq!(not_aligned(&mut s, &[compound]), vec![other]);
}

/// The anchors of the paths in the art of symbol instance `inst`, where its transform places them.
fn placed_points(s: &Session, inst: u64) -> Vec<(f64, f64)> {
    let d = &s.doc().unwrap().doc;
    let NodeKind::SymbolInstance { symbol, xf } = &d.node(NodeId(inst)).unwrap().kind else { panic!("{inst} is not a symbol instance") };
    let art = &d.symbols.iter().find(|x| &x.name == symbol).unwrap().art;
    let mut out = vec![];
    art.walk(&mut |n| {
        if let Some(p) = n.path_data() {
            out.extend(p.anchors().map(|(_, _, a)| {
                let q = *xf * a.p;
                (q.x, q.y)
            }));
        }
    });
    out
}

/// The transform of symbol instance `inst`.
fn instance_xf(s: &Session, inst: u64) -> craft_geom::Affine {
    match &s.doc().unwrap().doc.node(NodeId(inst)).unwrap().kind {
        NodeKind::SymbolInstance { xf, .. } => *xf,
        _ => panic!("{inst} is not a symbol instance"),
    }
}

#[test]
fn bounds_warning_follows_a_symbols_resulting_size() {
    use craft_geom::Point;

    let mut s = new_doc();
    path(&mut s, "M10 20 H40 V30 H10 Z", 2.0);
    let inst = s.execute("symbol.new", &json!({"name": "Px", "alignToPixelGrid": true, "registration": 0})).unwrap()["id"].as_u64().unwrap();
    let size = s.transform_box(&[NodeId(inst)]).unwrap().rect.width();
    let natural = instance_xf(&s, inst);
    // A fractional translation at natural size snaps and reports the warning.
    let placed = s.transform_box(&[NodeId(inst)]).unwrap().rect.x0;
    let whole_move = |x| json!({"basis": "page", "x": x, "reference": 0});
    let moved = s.execute("object.setBounds", &whole_move(placed + 1.0)).unwrap();
    assert!(moved.get("warning").is_none(), "{moved}");
    s.execute("edit.undo", &json!({})).unwrap();
    let moved = s.execute("object.setBounds", &json!({"basis": "page", "x": placed + 0.3, "reference": 0})).unwrap();
    assert!(moved["warning"].is_string(), "{moved}");
    assert_eq!(instance_xf(&s, inst), natural);

    let local = Point::new(-vectorcraft_doc::SYMBOL_HALF, -vectorcraft_doc::SYMBOL_HALF);
    let origin = natural * local;
    let resize = json!({"basis": "page", "width": 2.0 * size, "proportional": true, "origin": [origin.x, origin.y]});
    let assert_origin = |xf: craft_geom::Affine| {
        let registration: Point = xf * local;
        assert!(registration.distance(origin) < 1e-9, "{registration:?} != {origin:?}");
    };
    s.begin_interaction("Transform").unwrap();
    let preview = s.preview("object.setBounds", &resize).unwrap();
    assert_origin(instance_xf(&s, inst));
    assert!(preview.get("warning").is_none(), "{preview}");
    s.cancel_interaction().unwrap();

    let resized = s.execute("object.setBounds", &resize).unwrap();
    assert_origin(instance_xf(&s, inst));
    assert!(resized.get("warning").is_none(), "{resized}");
    assert!((s.transform_box(&[NodeId(inst)]).unwrap().rect.width() - 2.0 * size).abs() < 1e-9);

    // Returning a scaled group member to natural size makes it eligible again. The fractional
    // pivot makes that same resize move the instance to the grid.
    s.execute("object.move", &json!({"dx": 0.6, "dy": 0.0})).unwrap();
    let other = path(&mut s, "M20 22 H23 V24 H20 Z", 2.0);
    s.execute("select.set", &json!({"ids": [inst]})).unwrap();
    s.execute("select.anchors", &json!({"id": other, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    let mixed = s.execute("object.setBounds", &json!({"basis": "page", "x": placed + 1.0, "reference": 0})).unwrap();
    assert!(mixed.get("warning").is_none(), "{mixed}");
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("select.set", &json!({"ids": [inst, other]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let restore = json!({"width": size, "proportional": true, "origin": [origin.x, origin.y]});
    let resized = s.execute("object.setBounds", &restore).unwrap();
    assert!(resized["warning"].is_string(), "{resized}");
    let [.., x, y] = instance_xf(&s, inst).as_coeffs();
    assert!(whole(&[(x, y)]), "{x}, {y}");
}

/// Symbol Options › Align to Pixel Grid on a new symbol: the instance that replaces the selection
/// draws its art's edges on whole points, and goes back to them after a move by a fraction of a
/// point; a symbol made without it keeps the art where it was drawn.
#[test]
fn a_pixel_aligned_symbol_keeps_its_instance_on_whole_points() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let r = s.execute("symbol.new", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();
    assert_eq!(r["alignToPixelGrid"], true);
    let inst = r["id"].as_u64().unwrap();
    let pts = placed_points(&s, inst);
    assert_eq!(pts.len(), 4);
    assert!(whole(&pts), "{pts:?}");
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.45})).unwrap();
    let pts = placed_points(&s, inst);
    assert!(whole(&pts), "{pts:?}");
    let list = s.execute("symbol.list", &json!({})).unwrap();
    assert_eq!(list["symbols"][0]["alignToPixelGrid"], true);

    path(&mut s, "M100.3 20.6 L140.7 20.6 L140.7 30.3 L100.3 30.3 Z", 2.0);
    let plain = s.execute("symbol.new", &json!({"name": "Plain"})).unwrap();
    assert_eq!(plain["alignToPixelGrid"], false);
    let pts = placed_points(&s, plain["id"].as_u64().unwrap());
    assert!(!whole(&pts), "{pts:?}");
}

/// A centered stroke of odd weight puts the art's edges on half points, so the stroke's own edges
/// fall on the grid.
#[test]
fn a_pixel_aligned_symbol_with_an_odd_stroke_goes_to_half_points() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 1.0);
    let inst = s.execute("symbol.new", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap();
    let pts = placed_points(&s, inst);
    assert!(halves(&pts), "{pts:?}");
}

/// Turning it on in Symbol Options snaps the instances placed at actual size and leaves a scaled
/// one where it is; instances placed later land on whole points; asking again for the value the
/// symbol has adds no undo step; a duplicate and a rename keep it, a delete clears it, and a value
/// that is not true or false is refused.
#[test]
fn symbol_options_align_to_pixel_grid_snaps_instances_at_actual_size() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let a = s.execute("symbol.new", &json!({"name": "Px"})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("symbol.place", &json!({"name": "Px", "x": 100.3, "y": 200.7})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("object.scale", &json!({"sx": 150, "sy": 150})).unwrap();
    let scaled = instance_xf(&s, b);
    assert!(!whole(&placed_points(&s, a)));

    let r = s.execute("symbol.options", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();
    assert_eq!(r["alignToPixelGrid"], true);
    let pts = placed_points(&s, a);
    assert!(whole(&pts), "{pts:?}");
    assert_eq!(instance_xf(&s, b), scaled);
    let c = s.execute("symbol.place", &json!({"name": "Px", "x": 50.3, "y": 60.6})).unwrap()["id"].as_u64().unwrap();
    let pts = placed_points(&s, c);
    assert!(whole(&pts), "{pts:?}");

    let steps = undo_len(&s);
    s.execute("symbol.options", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();
    assert_eq!(undo_len(&s), steps);

    assert_eq!(s.execute("symbol.duplicate", &json!({"name": "Px"})).unwrap()["name"], "Px copy");
    assert!(s.doc().unwrap().doc.symbol_pixel_aligned("Px copy"));
    s.execute("symbol.options", &json!({"name": "Px", "newName": "Grid"})).unwrap();
    assert!(s.doc().unwrap().doc.symbol_pixel_aligned("Grid"));
    assert!(!s.doc().unwrap().doc.symbol_pixel_aligned("Px"));
    s.execute("symbol.delete", &json!({"names": ["Grid", "Px copy"]})).unwrap();
    assert!(s.doc().unwrap().doc.unknown.get(vectorcraft_doc::SYMBOL_PIXEL_ALIGNED).is_none());

    path(&mut s, "M10 10 L20 10 L20 20 L10 20 Z", 1.0);
    assert!(s.execute("symbol.new", &json!({"alignToPixelGrid": "yes"})).is_err());
    assert!(s.execute("symbol.new", &json!({"alignToPixelGrid": null})).is_err());
    s.execute("symbol.new", &json!({"name": "Q"})).unwrap();
    assert!(s.execute("symbol.options", &json!({"name": "Q", "alignToPixelGrid": 1})).is_err());
    assert!(s.execute("symbol.options", &json!({"name": "Q", "alignToPixelGrid": null})).is_err());
}

/// An instance reflected across one axis goes back to whole points after a move; one turned a half
/// turn counts as rotated and moves by exactly the amount asked.
#[test]
fn a_reflected_instance_snaps_and_a_half_turned_one_does_not() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let inst = s.execute("symbol.new", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap();
    let move_bounds = |s: &mut Session| {
        let b = s.selection_page_bounds().unwrap();
        s.execute("object.setBounds", &json!({"basis": "page", "reference": 0, "x": b.x0 + 0.3, "y": b.y0 + 0.45})).unwrap()
    };
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.45})).unwrap();
    let [.., e, f] = instance_xf(&s, inst).as_coeffs();
    assert!(whole(&[(e, f)]), "{e} {f}");
    let reflected = move_bounds(&mut s);
    assert!(reflected["warning"].is_string(), "{reflected}");
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    s.execute("object.rotate", &json!({"angle": 180})).unwrap();
    let [.., e0, f0] = instance_xf(&s, inst).as_coeffs();
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0.45})).unwrap();
    let [.., e1, f1] = instance_xf(&s, inst).as_coeffs();
    assert!((e1 - e0 - 0.3).abs() < 1e-9 && (f1 - f0 - 0.45).abs() < 1e-9, "{e0} {f0} -> {e1} {f1}");
    let turned = move_bounds(&mut s);
    assert!(turned.get("warning").is_none(), "{turned}");
}

/// An instance of a pixel-aligned symbol attached to a path goes back to whole points each time the
/// path places it.
#[test]
fn an_instance_on_a_path_stays_on_whole_points() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let inst = s.execute("symbol.new", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap();
    let spine = s.execute("path.create", &json!({"d": "M 0.3 100.4 L 300.3 100.4"})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.objectsOnPath.attach", &json!({"path": spine, "ids": [inst]})).unwrap();
    let pts = placed_points(&s, inst);
    assert!(whole(&pts), "attached: {pts:?}");
    let anchors = json!([{"x": 0.6, "y": 120.7}, {"x": 300.6, "y": 120.7}]);
    s.execute("path.setAnchors", &json!({"id": spine, "subpaths": [{"anchors": anchors, "closed": false}]})).unwrap();
    let pts = placed_points(&s, inst);
    assert!(whole(&pts), "path edited: {pts:?}");
}

/// A path in the art of an opacity mask in a pixel-aligned symbol's art snaps with the rest of
/// the art.
#[test]
fn mask_art_in_a_pixel_aligned_symbol_snaps() {
    let mut s = new_doc();
    let r = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let m = path(&mut s, "M12.3 22.6 L30.7 22.6 L30.7 28.3 L12.3 28.3 Z", 2.0);
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let art = d.remove(NodeId(m)).unwrap();
        d.node_mut(NodeId(r)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
    }
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    let inst = s.execute("symbol.new", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap();
    let d = &s.doc().unwrap().doc;
    let xf = instance_xf(&s, inst);
    let art = &d.symbols.iter().find(|x| x.name == "Px").unwrap().art;
    let mut pts = vec![];
    art.walk(&mut |n| {
        if let Some(mask) = n.extras().mask.as_ref() {
            mask.art.walk(&mut |c| {
                if let Some(p) = c.path_data() {
                    pts.extend(p.anchors().map(|(_, _, a)| {
                        let q = xf * a.p;
                        (q.x, q.y)
                    }));
                }
            });
        }
    });
    assert_eq!(pts.len(), 4);
    assert!(whole(&pts), "{pts:?}");
}

/// A linked mask stays shared when pixel alignment snaps both paths the same way.
#[test]
fn symbol_options_keeps_a_shared_linked_mask_when_paths_snap_together() {
    use std::sync::Arc;

    let mut s = new_doc();
    let square = "M10 20 L20.5 20 L20.5 30.5 L10 30.5 Z";
    let a = path(&mut s, square, 2.0);
    let b = path(&mut s, square, 2.0);
    s.execute("symbol.new", &json!({"name": "Px", "ids": [a, b]})).unwrap();
    let m = path(&mut s, "M12 22 L18 22 L18 28 L12 28 Z", 2.0);
    let before = {
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mask = vectorcraft_doc::OpacityMask::new((*d.remove(NodeId(m)).unwrap()).clone(), true);
        let art = Arc::make_mut(&mut d.symbols.iter_mut().find(|sym| sym.name == "Px").unwrap().art);
        let children = art.children_mut().unwrap();
        for child in children.iter_mut() {
            Arc::make_mut(child).extras_mut().mask = Some(Box::new(mask.clone()));
        }
        children[0].geometric_bounds()
    };

    s.execute("symbol.options", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();

    let d = &s.doc().unwrap().doc;
    let children = d.symbols.iter().find(|sym| sym.name == "Px").unwrap().art.children().unwrap();
    assert_ne!(children[0].geometric_bounds(), before);
    let [a, b] = [0, 1].map(|i| &children[i].extras().mask.as_ref().unwrap().art);
    assert!(Arc::ptr_eq(a, b));
}

/// A path in the art of an unlinked opacity mask in a pixel-aligned symbol's art snaps as the mask
/// is drawn at the symbol's natural size.
#[test]
fn unlinked_mask_art_in_a_pixel_aligned_symbol_snaps_at_natural_size() {
    let mut s = new_doc();
    let r = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let m = path(&mut s, "M12.3 22.6 L30.7 22.6 L30.7 28.3 L12.3 28.3 Z", 2.0);
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let art = d.remove(NodeId(m)).unwrap();
        d.node_mut(NodeId(r)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), false)));
    }
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    let inst = s.execute("symbol.new", &json!({"name": "Px"})).unwrap()["id"].as_u64().unwrap();
    assert_ne!(s.doc().unwrap().doc.symbol_natural_xf("Px"), craft_geom::Affine::IDENTITY);
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let sym = d.symbols.iter_mut().find(|x| x.name == "Px").unwrap();
        std::sync::Arc::make_mut(&mut sym.art).extras_mut().mask.as_mut().unwrap().linked = false;
    }
    s.execute("symbol.options", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();
    let d = &s.doc().unwrap().doc;
    let xf = instance_xf(&s, inst);
    let art = &d.symbols.iter().find(|x| x.name == "Px").unwrap().art;
    let mut pts = vec![];
    art.walk(&mut |n| {
        if let Some(mask) = n.extras().mask.as_ref() {
            mask.art.walk(&mut |c| {
                if let Some(p) = c.path_data() {
                    pts.extend(p.anchors().map(|(_, _, a)| {
                        let q = xf * a.p;
                        (q.x, q.y)
                    }));
                }
            });
        }
    });
    assert_eq!(pts.len(), 4);
    assert!(whole(&pts), "{pts:?}");
}

/// A path in the art of an opacity mask on a path of a compound path in a pixel-aligned symbol's
/// art snaps with the rest of the art.
#[test]
fn mask_art_on_a_compound_paths_path_in_a_pixel_aligned_symbol_snaps() {
    let mut s = new_doc();
    let a = path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let b = path(&mut s, "M50.3 20.6 L60.7 20.6 L60.7 30.3 L50.3 30.3 Z", 2.0);
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = path(&mut s, "M12.3 22.6 L30.7 22.6 L30.7 28.3 L12.3 28.3 Z", 2.0);
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let art = d.remove(NodeId(m)).unwrap();
        let first = d.node(NodeId(c)).unwrap().children().unwrap()[0].id;
        d.node_mut(first).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
    }
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    let inst = s.execute("symbol.new", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap();
    let d = &s.doc().unwrap().doc;
    let xf = instance_xf(&s, inst);
    let art = &d.symbols.iter().find(|x| x.name == "Px").unwrap().art;
    let mut pts = vec![];
    art.walk(&mut |n| {
        if let Some(mask) = n.extras().mask.as_ref() {
            mask.art.walk(&mut |c| {
                if let Some(p) = c.path_data() {
                    pts.extend(p.anchors().map(|(_, _, a)| {
                        let q = xf * a.p;
                        (q.x, q.y)
                    }));
                }
            });
        }
    });
    assert_eq!(pts.len(), 4);
    assert!(whole(&pts), "{pts:?}");
}

/// An instance in the art of an object's opacity mask goes to whole points when its symbol is made
/// pixel-aligned.
#[test]
fn an_instance_in_an_opacity_mask_snaps_with_its_symbol() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    s.execute("symbol.new", &json!({"name": "Px"})).unwrap();
    let b = s.execute("symbol.place", &json!({"name": "Px", "x": 100.3, "y": 200.7})).unwrap()["id"].as_u64().unwrap();
    let r = path(&mut s, "M80 180 L160 180 L160 240 L80 240 Z", 1.0);
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let inst = d.remove(NodeId(b)).unwrap();
        d.node_mut(NodeId(r)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*inst).clone(), true)));
    }
    s.execute("symbol.options", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();
    let d = &s.doc().unwrap().doc;
    let mask = d.node(NodeId(r)).unwrap().extras().mask.clone().unwrap();
    let NodeKind::SymbolInstance { xf, .. } = &mask.art.kind else { panic!("the mask art is not the instance") };
    let [.., e, f] = xf.as_coeffs();
    assert!(whole(&[(e, f)]), "{e} {f}");

    let moved = s.execute("object.setBounds", &json!({"basis": "page", "x": 80.3, "reference": 0})).unwrap();
    assert!(moved["warning"].is_string(), "{moved}");
    let resized = s.execute("object.setBounds", &json!({"basis": "page", "width": 160, "proportional": true})).unwrap();
    assert!(resized.get("warning").is_none(), "{resized}");
}

/// Objects that share an opacity mask share it with its instance snapped to whole points.
#[test]
fn objects_go_on_sharing_an_opacity_mask_whose_instance_snaps() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    s.execute("symbol.new", &json!({"name": "Px"})).unwrap();
    let shown = s.execute("symbol.place", &json!({"name": "Px", "x": 100.3, "y": 200.7})).unwrap()["id"].as_u64().unwrap();
    let ids = [80, 90].map(|x| path(&mut s, &format!("M{x} 180 L160 180 L160 240 L{x} 240 Z"), 1.0));
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let art = (*d.remove(NodeId(shown)).unwrap()).clone();
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        for id in ids {
            d.node_mut(NodeId(id)).unwrap().extras_mut().mask = Some(Box::new(mask.clone()));
        }
    }
    s.execute("symbol.options", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();
    let art = |id| s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().mask.clone().unwrap().art;
    let [a, b] = ids.map(art);
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    let NodeKind::SymbolInstance { xf, .. } = &a.kind else { panic!("the mask art is not the instance") };
    let [.., e, f] = xf.as_coeffs();
    assert!(whole(&[(e, f)]), "{e} {f}");
}

/// Paths that share a linked opacity mask go on sharing it when Align to Pixel Grid, or an edit of
/// their strokes after it, snaps them the same way.
#[test]
fn paths_go_on_sharing_an_opacity_mask_that_follows_their_snap() {
    use std::sync::Arc;

    let mask_art = |s: &Session, id: u64| s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().mask.clone().unwrap().art;
    // Each edit gives a 3 point stroke an even weight or removes it, so the edges go from half points to whole ones.
    for (command, params) in [
        ("stroke.set", json!({"weight": 2})),
        ("stroke.weightDown", json!({})),
        ("paint.setStroke", json!({"none": true})),
        ("appearance.clear", json!({})),
        ("appearance.removeItem", json!({"index": 1})),
        ("appearance.setItem", json!({"index": 1, "weight": 2})),
        ("appearance.copyFrom", json!({})),
    ] {
        let mut s = new_doc();
        let source = path(&mut s, "M200 200 L220 200 L220 220 L200 220 Z", 2.0);
        let ids = [0, 1].map(|_| path(&mut s, "M10 20 L20.5 20 L20.5 30.5 L10 30.5 Z", 3.0));
        let art = path(&mut s, "M12 22 L18 22 L18 28 L12 28 Z", 2.0);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mask = vectorcraft_doc::OpacityMask::new((*d.remove(NodeId(art)).unwrap()).clone(), true);
        for id in ids {
            d.node_mut(NodeId(id)).unwrap().extras_mut().mask = Some(Box::new(mask.clone()));
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();

        s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
        let [a, b] = ids.map(|id| mask_art(&s, id));
        assert!(Arc::ptr_eq(&a, &b), "aligned");
        assert_ne!(a.geometric_bounds(), mask.art.geometric_bounds(), "aligned");

        let params = if command == "appearance.copyFrom" { json!({"source": source, "ids": ids}) } else { params };
        s.execute(command, &params).unwrap();
        let [after, other] = ids.map(|id| mask_art(&s, id));
        assert!(Arc::ptr_eq(&after, &other), "{command}");
        assert_ne!(after.geometric_bounds(), a.geometric_bounds(), "{command}");
    }
}

/// An instance snapped to whole points takes the art of its linked opacity mask along by the same
/// amount, as a move does; the art of an unlinked mask stays where it is.
#[test]
fn an_instance_snapped_to_the_grid_moves_its_linked_mask() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    s.execute("symbol.new", &json!({"name": "Px"})).unwrap();
    let place = |s: &mut Session, x: f64, linked: bool| {
        let inst = s.execute("symbol.place", &json!({"name": "Px", "x": x, "y": 200.7})).unwrap()["id"].as_u64().unwrap();
        let m = path(s, "M80.25 180.5 L160.25 180.5 L160.25 240.5 L80.25 240.5 Z", 1.0);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let art = d.remove(NodeId(m)).unwrap();
        let mask = vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new((*art).clone(), true) };
        d.node_mut(NodeId(inst)).unwrap().extras_mut().mask = Some(Box::new(mask));
        inst
    };
    let (linked, unlinked) = (place(&mut s, 100.3, true), place(&mut s, 300.3, false));
    let mask_points = |s: &Session, inst: u64| {
        let d = &s.doc().unwrap().doc;
        let mask = d.node(NodeId(inst)).unwrap().extras().mask.clone().unwrap();
        mask.art.path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect::<Vec<_>>()
    };
    let (xf_before, mask_before, unlinked_before) = (instance_xf(&s, linked), mask_points(&s, linked), mask_points(&s, unlinked));
    s.execute("symbol.options", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();
    let [.., e0, f0] = xf_before.as_coeffs();
    let [.., e, f] = instance_xf(&s, linked).as_coeffs();
    assert!(whole(&[(e, f)]) && (e, f) != (e0, f0), "{e} {f}");
    let moved: Vec<_> = mask_before.iter().map(|(x, y)| (x + e - e0, y + f - f0)).collect();
    let after = mask_points(&s, linked);
    assert!(!moved.is_empty() && after.len() == moved.len(), "{after:?} != {moved:?}");
    assert!(moved.iter().zip(&after).all(|(a, b)| close(*a, *b)), "{after:?} != {moved:?}");
    assert!(whole(&placed_points(&s, unlinked)));
    assert_eq!(mask_points(&s, unlinked), unlinked_before);
}

/// While a pixel-aligned symbol is edited, the art written back from the editing layer is stored
/// on the pixel grid, so its instances stay on it.
#[test]
fn art_edited_in_symbol_editing_mode_stays_on_the_pixel_grid() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let inst = s.execute("symbol.new", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("symbol.edit", &json!({"ids": [inst]})).unwrap();
    let st = s.doc().unwrap();
    let layer = st.doc.symbol_edit.as_ref().unwrap().layer;
    let part = st.doc.node(layer).unwrap().children().unwrap()[0].id.0;
    s.execute("select.set", &json!({"ids": [part]})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    let b = s.selection_page_bounds().unwrap();
    let reply = s.execute("object.setBounds", &json!({"basis": "page", "reference": 0, "x": b.x0 + 0.3, "y": b.y0 + 0.45})).unwrap();
    assert!(reply["warning"].is_string(), "{reply}");
    assert!(s.doc().unwrap().doc.symbol_edit.is_some());
    let pts = placed_points(&s, inst);
    assert!(whole(&pts), "{pts:?}");
    // The editing layer shows the art as it is stored.
    let shown = points(&s, part);
    assert!(whole(&shown), "{shown:?}");
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let pts = placed_points(&s, inst);
    assert!(whole(&pts), "{pts:?}");
}

/// Turning it on while the symbol is open in symbol editing mode shows its art on the pixel grid
/// on the editing layer at once, and its instance stays on it after editing ends.
#[test]
fn turning_it_on_in_symbol_editing_mode_snaps_the_editing_layer() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let inst = s.execute("symbol.new", &json!({"name": "Px"})).unwrap()["id"].as_u64().unwrap();
    s.execute("symbol.edit", &json!({"ids": [inst]})).unwrap();
    let st = s.doc().unwrap();
    let layer = st.doc.symbol_edit.as_ref().unwrap().layer;
    let part = st.doc.node(layer).unwrap().children().unwrap()[0].id.0;
    let before = points(&s, part);
    s.execute("symbol.options", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();
    let d = &s.doc().unwrap().doc;
    let xf = d.symbol_edit.as_ref().unwrap().xf;
    let art = &d.symbols.iter().find(|x| x.name == "Px").unwrap().art;
    let stored: Vec<_> = art.path_data().unwrap().anchors().map(|(_, _, a)| xf * a.p).map(|p| (p.x, p.y)).collect();
    let shown = points(&s, part);
    assert_eq!((shown.len(), stored.len()), (4, 4));
    assert!(shown.iter().zip(&stored).all(|(a, b)| close(*a, *b)) && shown != before, "{shown:?} != {stored:?}");
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    let pts = placed_points(&s, inst);
    assert!(whole(&pts), "{pts:?}");
}

/// Paste puts pixel-aligned art on the pixel grid next to the point it is centered on, in one undo step.
#[test]
fn a_centered_paste_keeps_pixel_aligned_art_on_the_grid_beside_the_point() {
    let mut s = new_doc();
    path(&mut s, "M10 20 L40 20 L40 31 L10 31 Z", 2.0);
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let steps = undo_len(&s);
    let copy = s.execute("edit.paste", &json!({"center": [200.3, 150.2]})).unwrap()["ids"][0].as_u64().unwrap();
    assert!(aligned(&s, copy));
    assert_eq!(points(&s, copy), [(185.0, 145.0), (215.0, 145.0), (215.0, 156.0), (185.0, 156.0)]);
    assert_eq!(undo_len(&s), steps + 1);
}

/// Where pixel-aligned art has no room around the point next to the largest coordinate, Paste puts it on the pixel grid at
/// the nearest place where it fits, though the grid moves its right side to the right there.
#[test]
fn a_centered_paste_past_the_largest_coordinate_keeps_pixel_aligned_art_on_the_grid() {
    let mut s = new_doc();
    path(&mut s, "M10 20 L40 20 L40 31 L10 31 Z", 1.0);
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let (steps, limit) = (undo_len(&s), s.doc().unwrap().doc.coord_limit());
    let reply = s.execute("edit.paste", &json!({"center": [limit - 0.1, 150.2]})).unwrap();
    assert_eq!(reply["warnings"], json!([crate::PASTE_NOT_CENTERED]));
    let copy = reply["ids"][0].as_u64().unwrap();
    assert!(aligned(&s, copy));
    let found = points(&s, copy);
    let (left, right) = (limit - 30.5, limit - 0.5);
    let expected = [(left, 144.5), (right, 144.5), (right, 155.5), (left, 155.5)];
    assert_eq!(found.len(), expected.len());
    for (a, b) in found.iter().zip(expected) {
        assert!((a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6, "{found:?}");
    }
    assert_eq!(undo_len(&s), steps + 1);
}

/// Pixel-aligned art and a guide that are almost as far apart as the canvas is wide fit onto it when they are pasted at a
/// point where the grid moves the art away from the guide: the art goes to the edge again, and the guide next to the other.
#[test]
fn a_centered_paste_fits_pixel_aligned_art_with_a_guide_across_the_canvas() {
    let mut s = new_doc();
    let limit = s.doc().unwrap().doc.coord_limit();
    let (left, right) = (-limit, 20.0 - limit);
    path(&mut s, &format!("M{left} 20 L{right} 20 L{right} 40 L{left} 40 Z"), 2.0);
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": limit - 0.2})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let steps = undo_len(&s);
    let reply = s.execute("edit.paste", &json!({"center": [100.45, 150]})).unwrap();
    assert_eq!((&reply["guides"], &reply["warnings"]), (&json!(1), &json!([crate::PASTE_NOT_CENTERED])));
    let copy = reply["ids"][0].as_u64().unwrap();
    assert!(aligned(&s, copy));
    assert_eq!(points(&s, copy), [(left, 140.0), (right, 140.0), (right, 160.0), (left, 160.0)]);
    let guides: Vec<f64> = s.doc().unwrap().doc.ruler_guides().iter().map(|guide| guide.pos).collect();
    assert!(matches!(guides[..], [at] if at <= limit && at > limit - 0.01), "{guides:?}");
    assert_eq!(undo_len(&s), steps + 1);
}

/// Two pixel-aligned objects on opposite edges of the canvas and a guide beside one of them fit onto it also when the grid
/// takes that object past the limit after the first move that is tried for them.
#[test]
fn a_centered_paste_tries_another_move_where_the_grid_takes_art_past_the_limit() {
    let mut s = new_doc();
    let limit = s.doc().unwrap().doc.coord_limit();
    let square = |left: f64| {
        let right = left + 20.0;
        format!("M{left} 20 L{right} 20 L{right} 40 L{left} 40 Z")
    };
    // The grid puts the sides of the one with the odd stroke between the whole points.
    let (left, right) = (0.5 - limit, limit - 20.0);
    let odd = path(&mut s, &square(left).replace(" 20 ", " 20.5 ").replace(" 40 ", " 40.5 "), 1.0);
    let even = path(&mut s, &square(right), 2.0);
    s.execute("select.set", &json!({"ids": [odd, even]})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 0.65 - limit})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let steps = undo_len(&s);
    // The center of the two is at 0.25, so this puts them 3.3 to the left.
    let reply = s.execute("edit.paste", &json!({"center": [-3.05, 150]})).unwrap();
    assert_eq!((&reply["guides"], &reply["warnings"]), (&json!(1), &json!([crate::PASTE_NOT_CENTERED])));
    let sides: Vec<f64> = reply["ids"].as_array().unwrap().iter().map(|id| points(&s, id.as_u64().unwrap())[0].0).collect();
    assert_eq!(sides, [left, right]);
    let guides: Vec<f64> = s.doc().unwrap().doc.ruler_guides().iter().map(|guide| guide.pos).collect();
    assert!(matches!(guides[..], [at] if (-limit..1.0 - limit).contains(&at)), "{guides:?}");
    assert_eq!(undo_len(&s), steps + 1);
}

/// An instance of a pixel-aligned symbol on the editing layer of another symbol is part of that
/// symbol's art, so turning it on leaves the instance and the other symbol's art where they are.
#[test]
fn an_instance_on_another_symbols_editing_layer_is_left_as_it_is() {
    let mut s = new_doc();
    path(&mut s, "M10.3 20.6 L40.7 20.6 L40.7 30.3 L10.3 30.3 Z", 2.0);
    let a = s.execute("symbol.new", &json!({"name": "Px"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let b = s.execute("symbol.new", &json!({"name": "Outer"})).unwrap()["id"].as_u64().unwrap();
    s.execute("symbol.edit", &json!({"ids": [b]})).unwrap();
    let st = s.doc().unwrap();
    let layer = st.doc.symbol_edit.as_ref().unwrap().layer;
    let inner = st.doc.node(layer).unwrap().children().unwrap()[0].id.0;
    let outer_art = st.doc.symbols.iter().find(|x| x.name == "Outer").unwrap().art.clone();
    let shown = instance_xf(&s, inner);
    assert!(!whole(&placed_points(&s, inner)));
    s.execute("symbol.options", &json!({"name": "Px", "alignToPixelGrid": true})).unwrap();
    assert_eq!(instance_xf(&s, inner), shown);
    let d = &s.doc().unwrap().doc;
    assert!(std::sync::Arc::ptr_eq(&d.symbols.iter().find(|x| x.name == "Outer").unwrap().art, &outer_art));

    s.execute("select.set", &json!({"ids": [inner]})).unwrap();
    let x = s.transform_box(&[NodeId(inner)]).unwrap().rect.x0;
    let moved = s.execute("object.setBounds", &json!({"basis": "page", "x": x + 0.3, "reference": 0})).unwrap();
    assert!(moved.get("warning").is_none(), "{moved}");
    let [.., before, _] = shown.as_coeffs();
    let [.., after, _] = instance_xf(&s, inner).as_coeffs();
    assert!((after - before - 0.3).abs() < 1e-9, "{before} -> {after}");
}
