//! Transform & utility tools driven through `Session::pointer`, and their commands.

use craft_geom::{Point, Rect, Vec2, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Node};
use vectorcraft_tools::distort::perspective::{self as persp, Plane};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::tests_persp_select::{bounds_of, grid, persp_session, plane_pts};
use crate::*;

include!("../../../engine/src/tests/support/xform.rs");

fn hidden_svg_placement() -> serde_json::Value {
    // A compact mark and an editable, hidden drawing aid outside its viewBox.
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="72" viewBox="0 0 48 72">
        <g id="motif">
            <rect width="48" height="72" fill="orange"/>
            <rect x="180" y="200" width="96" height="144" style="display:none"/>
        </g>
        </svg>"#;
    json!({"name": "hidden-guide.svg", "dataBase64": vectorcraft_format::base64_encode(svg)})
}

fn placed_svg_paths(s: &Session, id: NodeId) -> (NodeId, NodeId) {
    let mut paths = Vec::new();
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |node| {
        if matches!(node.kind, NodeKind::Path { .. }) {
            paths.push((node.id, node.visible));
        }
    });
    assert_eq!(paths.len(), 2, "the hidden aid stays editable");
    let mark = paths.iter().find(|(_, visible)| *visible).unwrap().0;
    let aid = paths.iter().find(|(_, visible)| !visible).unwrap().0;
    (mark, aid)
}

#[test]
fn setting_bounds_of_placed_svg_measures_the_visible_mark() {
    let params = hidden_svg_placement();
    for (preview, angle) in [(false, 0), (true, 30)] {
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
        let placed = s.execute("file.place", &params).unwrap();
        let id = NodeId(placed["ids"][0].as_u64().unwrap());
        if angle != 0 {
            s.execute("object.rotate", &json!({"angle": angle})).unwrap();
        }
        let (mark, aid) = placed_svg_paths(&s, id);
        let measure_mark = |s: &Session| s.doc().unwrap().doc.oriented_bounds(&[mark], false).unwrap().rect;
        let before = measure_mark(&s);
        s.execute("object.setBounds", &json!({"width": before.width() * 2.0, "proportional": true})).unwrap();
        let after = measure_mark(&s);
        assert!((after.width() - 2.0 * before.width()).abs() < 1e-6, "{before:?} -> {after:?}");
        assert!((after.height() - 2.0 * before.height()).abs() < 1e-6, "{before:?} -> {after:?}");

        let box_after = s.transform_box(&[id]).unwrap().rect;
        assert!((box_after.width() - after.width()).abs() < 1e-6, "{box_after:?} {after:?}");
        assert!((box_after.height() - after.height()).abs() < 1e-6, "{box_after:?} {after:?}");
        if preview {
            s.execute("object.showAll", &json!({})).unwrap();
            s.execute("effect.apply", &json!({"effect": "distort.roughen", "ids": [aid.0], "item": null})).unwrap();
            s.execute("object.hide", &json!({"ids": [aid.0]})).unwrap();
            let with_hidden_effect = s.transform_box(&[id]).unwrap().rect;
            assert_eq!(with_hidden_effect, box_after, "preview art retains the hidden member's visibility");
        }
        s.execute("object.showAll", &json!({})).unwrap();
        assert!(s.transform_box(&[id]).unwrap().rect.width() > box_after.width(), "the revealed aid widens the box");
    }
}

#[test]
fn placing_an_svg_reports_the_size_without_display_none() {
    let mut s = session();
    let params = hidden_svg_placement();
    let info = s.execute("file.place.info", &params).unwrap();
    let size = [info["width"].as_f64().unwrap(), info["height"].as_f64().unwrap()];
    for factor in [1.0, 2.0] {
        let mut params = params.clone();
        if factor > 1.0 {
            params["rect"] = json!([32.0, 64.0, size[0] * factor, size[1] * factor]);
        }
        let placed = s.execute("file.place", &params).unwrap();
        let id = NodeId(placed["ids"][0].as_u64().unwrap());
        let (mark, _) = placed_svg_paths(&s, id);
        let visible = bounds(&s, mark);
        assert!((visible.width() - size[0] * factor).abs() < 1e-6, "{placed}");
        assert!((visible.height() - size[1] * factor).abs() < 1e-6, "{placed}");
        assert!((placed["width"].as_f64().unwrap() - visible.width()).abs() < 1e-6, "{placed}");
        assert!((placed["height"].as_f64().unwrap() - visible.height()).abs() < 1e-6, "{placed}");
    }
}

#[test]
fn placed_svg_transform_box_leaves_out_a_clip_around_hidden_art() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300" viewBox="0 0 400 300">
        <defs>
            <clipPath id="window"><rect x="225" y="155" width="100" height="80"/></clipPath>
            <clipPath id="inner"><rect x="230" y="160" width="60" height="50"/></clipPath>
        </defs>
        <rect x="10" y="10" width="10" height="20"/>
        <g clip-path="url(#window)">
            <g clip-path="url(#inner)"><rect x="240" y="170" width="30" height="40" style="display:none"/></g>
        </g>
    </svg>"#;
    let params = json!({"name": "empty-clip.svg", "dataBase64": vectorcraft_format::base64_encode(svg)});
    for preview in [false, true] {
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
        let placed = s.execute("file.place", &params).unwrap();
        assert_eq!((placed["width"].as_f64(), placed["height"].as_f64()), (Some(10.0), Some(20.0)), "{placed}");
        let id = NodeId(placed["ids"][0].as_u64().unwrap());
        let (mut mark, mut clip) = (None, None);
        s.doc().unwrap().doc.node(id).unwrap().walk(&mut |node| match node.kind {
            NodeKind::Path { .. } if node.visible && mark.is_none() => mark = Some(node.id),
            NodeKind::Group { clip: true, .. } if clip.is_none() => clip = Some(node.id),
            _ => {}
        });
        let (mark, clip) = (mark.unwrap(), clip.unwrap());
        let placed_box = s.transform_box(&[id]).unwrap().rect;
        assert_eq!((placed_box.width(), placed_box.height()), (10.0, 20.0), "preview {preview}: the Transform box matches the placed size");
        assert_eq!(placed_box, bounds(&s, mark), "preview {preview}");

        s.execute("object.setBounds", &json!({"width": 20.0, "proportional": true})).unwrap();
        let scaled = bounds(&s, mark);
        assert!((scaled.width() - 20.0).abs() < 1e-6 && (scaled.height() - 40.0).abs() < 1e-6, "preview {preview}: {scaled:?}");

        let frame = s.transform_box(&[clip]).unwrap().rect;
        let near_frame = |r: Rect| (r.width() - 200.0).abs() < 1e-6 && (r.height() - 160.0).abs() < 1e-6;
        assert!(near_frame(frame), "preview {preview}: a selected empty clip keeps its frame: {frame:?}");
        let group = NodeId(s.execute("object.group", &json!({"ids": [clip.0]})).unwrap()["id"].as_u64().unwrap());
        let group_box = s.transform_box(&[group]).unwrap().rect;
        assert!(near_frame(group_box), "preview {preview}: a group holding only an empty clip keeps its frame: {group_box:?}");
    }
}

#[test]
fn preview_bounds_include_an_empty_clip_painted_by_its_group() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let mark = rect(&mut s, 10.0, 10.0, 20.0, 30.0);
    let art = rect(&mut s, 210.0, 40.0, 30.0, 30.0);
    let mask = rect(&mut s, 200.0, 30.0, 60.0, 50.0);
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap()["id"].as_u64().unwrap());
    let group = NodeId(s.execute("object.group", &json!({"ids": [mark.0, clip.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("appearance.addStroke", &json!({"ids": [group.0]})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [group.0], "index": 0, "color": "#000000", "weight": 4})).unwrap();
    s.execute("stroke.set", &json!({"ids": [group.0], "join": "round"})).unwrap();
    let shown = s.transform_box(&[group]).unwrap().rect;
    assert!(shown.x1 > bounds(&s, clip).x1, "the group strokes the clipping frame: {shown:?}");

    s.execute("object.hide", &json!({"ids": [art.0]})).unwrap();
    assert_eq!(s.transform_box(&[group]).unwrap().rect, shown);
    let width = shown.width() * 2.0;
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("object.setBounds", &json!({"width": width, "proportional": true, "strokes": false})).unwrap();
    let resized = s.transform_box(&[group]).unwrap().rect;
    assert!((resized.width() - width).abs() < 1e-6, "the resized preview box is {resized:?}");
}

#[test]
fn placing_an_editable_svg_measures_an_empty_clip_painted_by_its_group() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let mark = rect(&mut s, 10.0, 10.0, 20.0, 30.0);
    let art = rect(&mut s, 210.0, 40.0, 30.0, 30.0);
    let mask = rect(&mut s, 200.0, 30.0, 60.0, 50.0);
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap()["id"].as_u64().unwrap());
    let group = NodeId(s.execute("object.group", &json!({"ids": [mark.0, clip.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("appearance.addStroke", &json!({"ids": [group.0]})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [group.0], "index": 0, "color": "#000000", "weight": 4})).unwrap();
    s.execute("stroke.set", &json!({"ids": [group.0], "join": "round"})).unwrap();
    s.execute("object.hide", &json!({"ids": [art.0]})).unwrap();
    let shown = s.transform_box(&[group]).unwrap().rect;
    assert!(shown.x1 > bounds(&s, clip).x1, "the group strokes the clipping frame: {shown:?}");

    let exported = s.execute("document.export", &json!({"format": "svg", "preserveEditing": true})).unwrap();
    let mut placing = session();
    let params = json!({"name": "painted-clip.svg", "dataBase64": exported["dataBase64"]});
    let placed = placing.execute("file.place", &params).unwrap();
    // The group's stroke paints along the clipping frame, so the placed size reaches from the mark
    // at (10, 10) to the frame's far corner at (260, 80).
    let size = (placed["width"].as_f64().unwrap(), placed["height"].as_f64().unwrap());
    assert!(size.0 >= 250.0 - 1e-6 && size.1 >= 70.0 - 1e-6, "placed {size:?}, shown {shown:?}");
    // The natural size that centering and `rect` fitting use measures the same frame.
    let info = placing.execute("file.place.info", &params).unwrap();
    let natural = (info["width"].as_f64().unwrap(), info["height"].as_f64().unwrap());
    assert!(natural.0 >= 250.0 - 1e-6 && natural.1 >= 70.0 - 1e-6, "natural {natural:?}");
}

#[test]
fn a_group_fill_or_stroke_at_zero_opacity_paints_no_empty_clip_frame() {
    // A shown fill or stroke paints the clipping frame, so the box reaches from the mark at
    // (10, 10) to the frame's far corner at (260, 80). At 0% opacity it paints nothing.
    let cases = [("fill", 0, (20.0, 30.0)), ("fill", 50, (250.0, 70.0)), ("stroke", 0, (20.0, 30.0)), ("stroke", 50, (250.0, 70.0))];
    for (paint, opacity, size) in cases {
        let mut s = session();
        let mark = rect(&mut s, 10.0, 10.0, 20.0, 30.0);
        let art = rect(&mut s, 210.0, 40.0, 30.0, 30.0);
        let mask = rect(&mut s, 200.0, 30.0, 60.0, 50.0);
        let clip = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap()["id"].as_u64().unwrap());
        let group = NodeId(s.execute("object.group", &json!({"ids": [mark.0, clip.0]})).unwrap()["id"].as_u64().unwrap());
        let mut item = json!({"ids": [group.0], "index": 0, "color": "#ff0000", "opacity": opacity});
        if paint == "fill" {
            s.execute("appearance.addFill", &json!({"ids": [group.0]})).unwrap();
        } else {
            s.execute("appearance.addStroke", &json!({"ids": [group.0]})).unwrap();
            item["weight"] = json!(4);
        }
        s.execute("appearance.setItem", &item).unwrap();
        s.execute("object.hide", &json!({"ids": [art.0]})).unwrap();
        let shown = s.transform_box(&[group]).unwrap().rect;
        assert_eq!((shown.width(), shown.height()), size, "{paint} at {opacity}%: {shown:?}");

        let exported = s.execute("document.export", &json!({"format": "svg", "preserveEditing": true})).unwrap();
        let placed = session().execute("file.place", &json!({"name": "group-paint.svg", "dataBase64": exported["dataBase64"]})).unwrap();
        assert_eq!((placed["width"].as_f64(), placed["height"].as_f64()), (Some(size.0), Some(size.1)), "{paint} at {opacity}%: {placed}");
    }

    // With Use Preview Bounds, a stroke on an outer group reaches along the members of a nested
    // group, and the empty clip in it only when the stroke draws.
    for (opacity, frame) in [(0, false), (50, true)] {
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        let mark = rect(&mut s, 10.0, 10.0, 20.0, 30.0);
        let art = rect(&mut s, 210.0, 40.0, 30.0, 30.0);
        let mask = rect(&mut s, 200.0, 30.0, 60.0, 50.0);
        let clip = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap()["id"].as_u64().unwrap());
        let inner = NodeId(s.execute("object.group", &json!({"ids": [mark.0, clip.0]})).unwrap()["id"].as_u64().unwrap());
        let outer = NodeId(s.execute("object.group", &json!({"ids": [inner.0]})).unwrap()["id"].as_u64().unwrap());
        s.execute("appearance.addStroke", &json!({"ids": [outer.0]})).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [outer.0], "index": 0, "color": "#ff0000", "weight": 4, "opacity": opacity})).unwrap();
        s.execute("object.hide", &json!({"ids": [art.0]})).unwrap();
        let shown = s.transform_box(&[outer]).unwrap().rect;
        assert_eq!(shown.x1 > 200.0, frame, "stroke at {opacity}%: {shown:?}");
        assert!(shown.x1 > 30.0, "stroke at {opacity}%: the mark stays in the box: {shown:?}");
    }
}

#[test]
fn resizing_by_preview_bounds_leaves_out_an_empty_clip_a_zero_opacity_group_stroke_reaches() {
    // A group with an opacity mask is measured as one part of the fit, with the outer group's
    // stroke measured along its members. At 0% opacity the stroke paints no frame for the clip.
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let mark = rect(&mut s, 10.0, 10.0, 20.0, 30.0);
    let art = rect(&mut s, 210.0, 40.0, 30.0, 30.0);
    let mask = rect(&mut s, 200.0, 30.0, 60.0, 50.0);
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap()["id"].as_u64().unwrap());
    let inner = NodeId(s.execute("object.group", &json!({"ids": [mark.0, clip.0]})).unwrap()["id"].as_u64().unwrap());
    let cover = rect(&mut s, 0.0, 0.0, 300.0, 120.0);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [inner.0, cover.0]})).unwrap();
    let outer = NodeId(s.execute("object.group", &json!({"ids": [inner.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("appearance.addStroke", &json!({"ids": [outer.0]})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [outer.0], "index": 0, "color": "#ff0000", "weight": 4, "opacity": 0})).unwrap();
    s.execute("object.hide", &json!({"ids": [art.0]})).unwrap();
    let shown = s.transform_box(&[outer]).unwrap().rect;
    assert!(shown.x1 < 200.0, "the empty clip stays out of the box: {shown:?}");

    let width = shown.width() * 2.0;
    s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
    s.execute("object.setBounds", &json!({"width": width, "height": shown.height(), "proportional": false})).unwrap();
    let resized = s.transform_box(&[outer]).unwrap().rect;
    assert!((resized.width() - width).abs() < 1e-6, "the resized preview box is {resized:?}, asked for width {width}");

    // A masked group holding only the empty clip is measured by its editing bounds, and so is the
    // stroke along it.
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let art = rect(&mut s, 210.0, 40.0, 30.0, 30.0);
    let mask = rect(&mut s, 200.0, 30.0, 60.0, 50.0);
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap()["id"].as_u64().unwrap());
    let inner = NodeId(s.execute("object.group", &json!({"ids": [clip.0]})).unwrap()["id"].as_u64().unwrap());
    let cover = rect(&mut s, 0.0, 0.0, 300.0, 120.0);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [inner.0, cover.0]})).unwrap();
    let outer = NodeId(s.execute("object.group", &json!({"ids": [inner.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("appearance.addStroke", &json!({"ids": [outer.0]})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [outer.0], "index": 0, "color": "#ff0000", "weight": 4, "opacity": 0})).unwrap();
    s.execute("object.hide", &json!({"ids": [art.0]})).unwrap();
    let shown = s.transform_box(&[outer]).unwrap().rect;
    let width = shown.width() * 2.0;
    s.execute("select.set", &json!({"ids": [outer.0]})).unwrap();
    s.execute("object.setBounds", &json!({"width": width, "height": shown.height(), "proportional": false, "strokes": false})).unwrap();
    let resized = s.transform_box(&[outer]).unwrap().rect;
    assert!((resized.width() - width).abs() < 1e-6, "all hidden: the resized preview box is {resized:?}, asked for width {width} from {shown:?}");
}

#[test]
fn preview_bounds_include_a_clip_with_art_from_a_nested_group_stroke() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let mark = rect(&mut s, 10.0, 10.0, 20.0, 30.0);
    let art = rect(&mut s, 225.0, 55.0, 15.0, 15.0);
    let inner_mask = rect(&mut s, 220.0, 50.0, 30.0, 30.0);
    let inner = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, inner_mask.0]})).unwrap()["id"].as_u64().unwrap());
    let painted = NodeId(s.execute("object.group", &json!({"ids": [inner.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("appearance.addStroke", &json!({"ids": [painted.0]})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [painted.0], "index": 0, "color": "#000000", "weight": 4})).unwrap();
    let outer_mask = rect(&mut s, 200.0, 30.0, 60.0, 70.0);
    let outer = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [painted.0, outer_mask.0]})).unwrap()["id"].as_u64().unwrap());
    let group = NodeId(s.execute("object.group", &json!({"ids": [mark.0, outer.0]})).unwrap()["id"].as_u64().unwrap());
    let expected = s.transform_box(&[group]).unwrap().rect;
    let frame = bounds(&s, outer);
    assert_eq!((expected.x1, expected.y1), (frame.x1, frame.y1), "the outer clip's frame sets the far edges: {expected:?}");

    s.execute("object.hide", &json!({"ids": [art.0]})).unwrap();
    assert_eq!(s.transform_box(&[group]).unwrap().rect, expected);
}

#[test]
fn selecting_a_group_mask_keeps_its_overlap_bounds_after_hiding_its_art() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let a = rect(&mut s, 10.0, 40.0, 50.0, 20.0);
    let b = rect(&mut s, 40.0, 40.0, 50.0, 20.0);
    let mask = NodeId(s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    let clip = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap()["id"].as_u64().unwrap());
    let wrapper = NodeId(s.execute("object.group", &json!({"ids": [clip.0]})).unwrap()["id"].as_u64().unwrap());
    for preview in [false, true] {
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": preview})).unwrap();
        let shown = s.transform_box(&[clip]).unwrap().rect;
        assert!(shown.width() < bounds(&s, mask).width(), "the mask clips to the overlap: {shown:?}");
        assert_eq!(s.transform_box(&[wrapper]).unwrap().rect, shown, "preview {preview}: wrapper with visible art");
        s.execute("object.hide", &json!({"ids": [art.0]})).unwrap();
        assert_eq!(s.transform_box(&[clip]).unwrap().rect, shown, "preview {preview}");
        assert_eq!(s.transform_box(&[wrapper]).unwrap().rect, shown, "preview {preview}: wrapper with hidden art");
        s.execute("object.showAll", &json!({})).unwrap();
    }
}

fn gesture(s: &mut Session, tool: &str, pts: &[(f64, f64)], mods: Mods) -> Vec<UiRequest> {
    let v = ViewInfo::default();
    s.select_tool(tool, v).unwrap();
    let mut out = vec![];
    for (i, (x, y)) in pts.iter().enumerate() {
        let kind = if i == 0 {
            PointerKind::Down
        } else if i == pts.len() - 1 {
            PointerKind::Up
        } else {
            PointerKind::Drag
        };
        out.extend(s.pointer(&PointerEvent::new(kind, *x, *y).with_mods(mods), v).unwrap());
    }
    out
}

fn close(a: Rect, b: Rect) -> bool {
    (a.x0 - b.x0).abs() < 1e-6 && (a.y0 - b.y0).abs() < 1e-6 && (a.x1 - b.x1).abs() < 1e-6 && (a.y1 - b.y1).abs() < 1e-6
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// The positions of the anchors of path `id`.
fn anchor_places(s: &Session, id: NodeId) -> Vec<Point> {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect()
}

/// `object.setBounds` scales a straight line along the side it has, whole or by its two anchors, in either basis. The
/// other side has nothing to scale: a size for it changes nothing and adds no undo step, also when rounding leaves the
/// line a hair off level and the sides are linked.
#[test]
fn set_bounds_scales_a_straight_line_along_the_side_it_has() {
    let near = |got: &[Point], want: &[Point]| got.len() == want.len() && got.iter().zip(want).all(|(a, b)| a.distance(*b) < 1e-9);
    // Exactly straight, and off by what rounding can leave.
    for off in [0.0, 1e-12] {
        for (key, other, ends) in [
            ("width", "height", [Point::new(50.0, 1.0), Point::new(150.0, 1.0 + off)]),
            ("height", "width", [Point::new(1.0, 50.0), Point::new(1.0 + off, 150.0)]),
        ] {
            for (anchors, basis, proportional) in
                [false, true].into_iter().flat_map(|a| ["box", "page"].into_iter().flat_map(move |b| [false, true].map(|l| (a, b, l))))
            {
                let case = format!("{key}, off by {off}, anchors {anchors}, {basis}, linked {proportional}");
                let mut s = session();
                let points = ends.map(|p| json!({"x": p.x, "y": p.y}));
                let id = NodeId(s.execute("path.create", &json!({"anchors": points, "closed": false})).unwrap()["id"].as_u64().unwrap());
                if anchors {
                    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]]})).unwrap();
                }
                let depth = undo_len(&s);
                s.execute("object.setBounds", &json!({other: 40, "basis": basis, "reference": 0, "proportional": proportional})).unwrap();
                assert_eq!(anchor_places(&s, id), ends, "{case}: {other} has nothing to scale");
                assert_eq!(undo_len(&s), depth, "{case}: no undo step");
                s.execute("object.setBounds", &json!({key: 160, "basis": basis, "reference": 0, "proportional": proportional})).unwrap();
                let long = [ends[0], ends[0] + (ends[1] - ends[0]) * 1.6];
                let got = anchor_places(&s, id);
                assert!(near(&got, &long), "{case}: {got:?}");
                assert_eq!(undo_len(&s), depth + 1, "{case}: one undo step");
            }
        }
    }
}

#[test]
fn rotate_tool_drag_rotates_about_center_one_undo() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let n = undo_len(&s);
    gesture(&mut s, "rotate", &[(250.0, 125.0), (200.0, 175.0), (150.0, 225.0), (150.0, 225.0)], Mods::default());
    // 90° about (150,125): 100×50 becomes 50×100.
    assert!(close(bounds(&s, a), Rect::new(125.0, 75.0, 175.0, 175.0)), "{:?}", bounds(&s, a));
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(close(bounds(&s, a), Rect::new(100.0, 100.0, 200.0, 150.0)));
}

#[test]
fn rotate_tool_alt_release_copies() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let alt = Mods { alt: true, ..Default::default() };
    let v = ViewInfo::default();
    s.select_tool("rotate", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 125.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 225.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 225.0).with_mods(alt), v).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
}

/// The angle of `id`'s bounding box, in degrees: 0 for art square to the page.
fn box_angle(s: &Session, id: NodeId) -> f64 {
    s.doc().unwrap().doc.oriented_bounds(&[id], false).expect("oriented bounds").angle
}

/// Turns the selection with the Selection tool from just outside the top-left corner (100, 100) of
/// its box: the press with no modifier, a drag with `drag` held, and the release with `release`.
/// Returns the ids on the bottom layer just before the release.
fn turn_box(s: &mut Session, drag: Mods, release: Mods) -> Vec<NodeId> {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", v).unwrap();
    // 8.49 pt outside the corner, past the handle.
    s.pointer(&PointerEvent::new(PointerKind::Down, 94.0, 94.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 60.0).with_mods(drag), v).unwrap();
    let during = layer_kids(s, 0);
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 60.0).with_mods(release), v).unwrap();
    during
}

/// A turn from the rotate zone just outside a corner of the Selection tool's bounding box, with
/// Alt down at the release, turns a copy about the box's centre and leaves the original where it
/// was, in one undo step: whether Alt went down during the drag (the preview shows the copy) or
/// only once the pointer had stopped. The copy goes above its original, or directly below it in
/// Draw Behind, as an Alt-drag move's copy does. A turn without Alt, and one with Alt let go before
/// the release, turn the object itself, with no copy.
#[test]
fn an_alt_turn_of_the_bounding_box_turns_a_copy() {
    let alt = Mods { alt: true, ..Mods::default() };
    for (alt_during_drag, mode) in [(true, "normal"), (false, "normal"), (true, "behind")] {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
        s.execute("view.drawMode", &json!({"mode": mode})).unwrap();
        let before = bounds(&s, a);
        let n = undo_len(&s);
        let during = turn_box(&mut s, if alt_during_drag { alt } else { Mods::default() }, alt);
        let what = format!("Alt during the drag: {alt_during_drag}, {mode}");
        assert_eq!(during.len(), if alt_during_drag { 2 } else { 1 }, "{what}: the preview copies only with Alt");
        let kids = layer_kids(&s, 0);
        assert_eq!(kids.len(), 2, "{what}: a copy");
        let copy = *kids.iter().find(|id| **id != a).expect("the copy");
        let want = if mode == "behind" { vec![copy, a] } else { vec![a, copy] };
        assert_eq!(kids, want, "{what}: the copy's place in the stack");
        assert!(close(bounds(&s, a), before), "{what}: the original stays: {:?}", bounds(&s, a));
        assert_eq!(box_angle(&s, a), 0.0, "{what}: the original is not turned");
        assert!(box_angle(&s, copy).abs() > 1.0, "{what}: the copy is turned: {}", box_angle(&s, copy));
        let centre = bounds(&s, copy).center();
        assert!((centre - before.center()).hypot() < 1e-6, "{what}: about the box's centre: {centre:?}");
        assert_eq!(undo_len(&s), n + 1, "{what}: one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(layer_kids(&s, 0), vec![a], "{what}: undo removes the copy");
        assert!(close(bounds(&s, a), before), "{what}");
        // The next turn, with no Alt, turns the object itself.
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        turn_box(&mut s, Mods::default(), Mods::default());
        assert_eq!(layer_kids(&s, 0), vec![a], "{what}: no copy without Alt");
        assert!(box_angle(&s, a).abs() > 1.0, "{what}: the object turned: {}", box_angle(&s, a));
    }
    // Alt held during the drag and let go before the release: the object itself turns.
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    assert_eq!(turn_box(&mut s, alt, Mods::default()).len(), 2, "the preview copies while Alt is down");
    assert_eq!(layer_kids(&s, 0), vec![a], "no copy");
    assert!(box_angle(&s, a).abs() > 1.0, "the object turned: {}", box_angle(&s, a));
    // An Alt turn canceled with Escape, then a press and release in the rotate zone with no drag:
    // nothing is copied or turned, and no undo step is added.
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let before = bounds(&s, a);
    let n = undo_len(&s);
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 94.0, 94.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 60.0).with_mods(alt), v).unwrap();
    s.tool_key(ToolKey::Escape, alt, v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 60.0).with_mods(alt), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 94.0, 94.0).with_mods(alt), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 94.0, 94.0).with_mods(alt), v).unwrap();
    assert_eq!(layer_kids(&s, 0), vec![a], "no copy");
    assert!(close(bounds(&s, a), before), "not turned: {:?}", bounds(&s, a));
    assert_eq!(box_angle(&s, a), 0.0);
    assert_eq!(undo_len(&s), n, "no undo step");
}

/// Returns the command and params of the interaction's last preview.
fn previewed(s: &Session) -> (String, Value) {
    s.doc().unwrap().interaction.as_ref().and_then(|it| it.preview.clone()).unwrap()
}

/// Returns the document and the selected objects that `cmd` with `params` gives on a new
/// [`group_and_rect`] session, after `first` when it is given.
fn on_a_new_session(first: Option<(&str, &Value)>, cmd: &str, params: &Value) -> (Document, Vec<NodeId>) {
    let mut t = group_and_rect();
    if let Some((c, p)) = first {
        t.execute(c, p).unwrap();
    }
    t.execute(cmd, params).unwrap();
    let st = t.doc().unwrap();
    (Document::clone(&st.doc), st.selection.objects.clone())
}

/// Returns true when the active document and its selected objects are `want`.
fn shows(s: &Session, want: &(Document, Vec<NodeId>)) -> bool {
    let st = s.doc().unwrap();
    *st.doc == want.0 && st.selection.objects == want.1
}

/// Each move of an Alt-drag with the Selection tool leaves the document and the selected copies
/// that one `object.transform` with `copy` and that move's matrix gives, with the same ids on every
/// move; the release keeps the last move as one undo step named Copy.
#[test]
fn each_move_of_an_alt_drag_gives_what_one_transform_with_copy_gives() {
    let mut s = group_and_rect();
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    s.select_tool("selection", ViewInfo::default()).unwrap();
    drag_at(&mut s, PointerKind::Down, (120.0, 120.0), true);
    let mut copies = None;
    for x in [140.0, 160.0, 125.0, 190.0] {
        drag_at(&mut s, PointerKind::Drag, (x, 120.0), true);
        let (cmd, params) = previewed(&s);
        assert!(params["copy"] == json!(true), "{params}");
        assert!(shows(&s, &on_a_new_session(None, &cmd, &params)), "the move to {x}");
        let ids = s.doc().unwrap().selection.objects.clone();
        let first = copies.get_or_insert_with(|| ids.clone());
        assert_eq!(*first, ids, "the copies keep their ids");
    }
    drag_at(&mut s, PointerKind::Up, (190.0, 120.0), true);
    let (cmd, params) = s.journal.last().cloned().unwrap();
    assert!(shows(&s, &on_a_new_session(None, &cmd, &params)));
    assert_eq!(undo_len(&s), undo + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Copy"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(*s.doc().unwrap().doc == *before, "Undo gives back the document");
}

/// While Alt is released during a drag, the previews move the selected objects themselves; once Alt
/// is pressed again, they copy the objects again, with the ids of the first copies. The release
/// names the undo step for the last move.
#[test]
fn releasing_alt_during_a_drag_moves_the_objects_themselves() {
    let mut s = group_and_rect();
    let originals = s.doc().unwrap().selection.objects.clone();
    s.select_tool("selection", ViewInfo::default()).unwrap();
    drag_at(&mut s, PointerKind::Down, (120.0, 120.0), true);
    drag_at(&mut s, PointerKind::Drag, (140.0, 120.0), true);
    let copies = s.doc().unwrap().selection.objects.clone();
    for (x, alt) in [(160.0, false), (180.0, true), (200.0, false)] {
        drag_at(&mut s, PointerKind::Drag, (x, 120.0), alt);
        let (cmd, params) = previewed(&s);
        assert!(params["copy"] == json!(alt), "{params}");
        assert!(shows(&s, &on_a_new_session(None, &cmd, &params)), "the move to {x}, Alt: {alt}");
        let selected = if alt { &copies } else { &originals };
        assert_eq!(&s.doc().unwrap().selection.objects, selected);
    }
    drag_at(&mut s, PointerKind::Up, (200.0, 120.0), false);
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2, "no copies");
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Move"));
}

/// With `altDragKeepsCopy` on, a drag of whole objects that has shown a copy goes on copying once
/// Alt is let go: the original stays, one copy is added at the end of the drag, and Undo takes it
/// back in one step named Copy. That holds where Alt was down at the press and where it was down
/// only partway through, for each selection tool. With the preference off (the default), Alt at
/// the release decides, and the object itself moves.
#[test]
fn with_the_preference_on_an_alt_drag_stays_a_copy_once_alt_is_released() {
    assert!(!session().prefs.alt_drag_keeps_copy, "off by default");
    for tool in ["selection", "directSelection", "groupSelection"] {
        for (on, press_alt) in [(true, true), (true, false), (false, true)] {
            let what = format!("{tool}, on: {on}, Alt at the press: {press_alt}");
            let (mut s, [a, b, c]) = three_squares();
            keep_copy(&mut s, on);
            let (before, from, undo) = (s.doc().unwrap().doc.clone(), bounds(&s, b), undo_len(&s));
            s.select_tool(tool, ViewInfo::default()).unwrap();
            drag_at(&mut s, PointerKind::Down, (220.0, 120.0), press_alt);
            for (y, alt) in [(140.0, press_alt), (170.0, true), (200.0, false)] {
                drag_at(&mut s, PointerKind::Drag, (220.0, y), alt);
            }
            assert_eq!(previewed(&s).1["copy"], json!(on), "{what}");
            drag_at(&mut s, PointerKind::Up, (220.0, 200.0), false);
            let moved = s.doc().unwrap().selection.objects.clone();
            assert_eq!(moved.len(), 1, "{what}");
            assert!(close(bounds(&s, moved[0]), from + Vec2::new(0.0, 80.0)), "{what}: {:?}", bounds(&s, moved[0]));
            if on {
                assert_ne!(moved[0], b, "{what}: the copy is selected");
                assert_eq!(layer_kids(&s, 0), vec![a, b, moved[0], c], "{what}: one copy");
                assert!(close(bounds(&s, b), from), "{what}: the original stays");
            } else {
                assert_eq!(layer_kids(&s, 0), vec![a, b, c], "{what}: no copy");
            }
            assert_eq!(undo_len(&s), undo + 1, "{what}: one undo step");
            let label = s.doc().unwrap().history.undo.last().map(|e| e.label.clone());
            assert_eq!(label.as_deref(), Some(if on { "Copy" } else { "Move" }), "{what}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(*s.doc().unwrap().doc == *before, "{what}: Undo gives back the document");
        }
    }
}

/// With `altDragKeepsCopy` on, Escape pressed after Alt is let go cancels the copy and leaves
/// nothing behind, and the next drag, without Alt, moves the object itself.
#[test]
fn a_kept_copy_is_canceled_by_escape_and_does_not_reach_the_next_drag() {
    let v = ViewInfo::default();
    for tool in ["selection", "directSelection", "groupSelection"] {
        let (mut s, ids) = three_squares();
        keep_copy(&mut s, true);
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        s.select_tool(tool, v).unwrap();
        drag_at(&mut s, PointerKind::Down, (220.0, 120.0), true);
        drag_at(&mut s, PointerKind::Drag, (220.0, 150.0), true);
        drag_at(&mut s, PointerKind::Drag, (220.0, 180.0), false);
        assert_eq!(layer_kids(&s, 0).len(), 4, "{tool}: the copy shows");
        s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
        drag_at(&mut s, PointerKind::Up, (220.0, 180.0), false);
        assert!(*s.doc().unwrap().doc == *before, "{tool}: Escape leaves nothing");
        assert_eq!(undo_len(&s), undo, "{tool}: no undo step");
        drag_at(&mut s, PointerKind::Down, (220.0, 120.0), false);
        drag_at(&mut s, PointerKind::Drag, (220.0, 200.0), false);
        drag_at(&mut s, PointerKind::Up, (220.0, 200.0), false);
        assert_eq!(layer_kids(&s, 0), ids, "{tool}: a move without Alt copies nothing");
        assert!(close(bounds(&s, ids[1]), Rect::new(200.0, 180.0, 240.0, 220.0)), "{tool}: {:?}", bounds(&s, ids[1]));
    }
}

/// With `altDragKeepsCopy` on, turning the bounding box with the Selection tool keeps its copy
/// whether Alt is let go during the drag or only as the mouse button comes up; the next turn
/// without Alt turns the object itself.
#[test]
fn with_the_preference_on_a_turn_of_the_bounding_box_keeps_its_copy() {
    let alt = Mods { alt: true, ..Mods::default() };
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    for release_during_drag in [false, true] {
        let mut s = session();
        keep_copy(&mut s, true);
        let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
        let before = bounds(&s, a);
        s.select_tool("selection", v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 94.0, 94.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 130.0, 70.0).with_mods(alt), v).unwrap();
        if release_during_drag {
            s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 60.0), v).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 60.0), v).unwrap();
        let what = format!("Alt let go during the drag: {release_during_drag}");
        let copy = s.doc().unwrap().selection.objects[0];
        assert_eq!(layer_kids(&s, 0), vec![a, copy], "{what}");
        assert!(close(bounds(&s, a), before), "{what}: the original stays");
        assert!(box_angle(&s, copy).abs() > 1.0, "{what}: the copy is turned: {}", box_angle(&s, copy));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        turn_box(&mut s, Mods::default(), Mods::default());
        assert_eq!(layer_kids(&s, 0), vec![a], "{what}: no copy without Alt");
    }
}

/// A transform with `copy` of the objects selected when an Alt-drag started, run while the drag is
/// open after its first move, copies the document as that move left it: the move's copies stay,
/// and new copies go directly above the objects.
#[test]
fn a_copy_run_during_an_alt_drag_copies_the_document_as_the_move_left_it() {
    let mut s = group_and_rect();
    let ids: Vec<u64> = s.doc().unwrap().selection.objects.iter().map(|i| i.0).collect();
    s.select_tool("selection", ViewInfo::default()).unwrap();
    drag_at(&mut s, PointerKind::Down, (120.0, 120.0), true);
    drag_at(&mut s, PointerKind::Drag, (140.0, 120.0), true);
    let (cmd, params) = previewed(&s);
    let again = json!({"matrix": [1, 0, 0, 1, 0, 60], "copy": true, "ids": ids});
    s.execute("object.transform", &again).unwrap();
    assert!(shows(&s, &on_a_new_session(Some((&cmd, &params)), "object.transform", &again)));
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 6, "the objects and two copies of each");
}

/// The boxes of the outlines [`Session::overlays`] shows of the art as it was before the drag.
fn original_boxes(s: &mut Session, v: ViewInfo) -> Vec<Rect> {
    let outlines = s.overlays(v).into_iter().filter_map(|o| match o {
        vectorcraft_tools::Overlay::Outlines { paths, .. } => Some(paths.iter().map(craft_geom::Shape::bounding_box).collect::<Vec<_>>()),
        _ => None,
    });
    outlines.flatten().collect()
}

/// With `reflectDragDrawsAxis` on, a Reflect drag outlines each member of a selected group, and the
/// whole path when only some of its anchors are selected. With Real-time Drawing off the art itself
/// stays in place until the release, so no outline of it is added.
#[test]
fn a_one_drag_reflect_axis_outlines_the_art_as_it_was() {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    let drag = |s: &mut Session| {
        s.execute("prefs.set", &json!({"key": "reflectDragDrawsAxis", "value": true})).unwrap();
        s.select_tool("reflect", v).unwrap();
        for (kind, y) in [(PointerKind::Down, 50.0), (PointerKind::Drag, 20.0)] {
            s.pointer(&PointerEvent::new(kind, 400.0, y), v).unwrap();
        }
        original_boxes(s, v)
    };
    let squares = [100.0, 160.0, 220.0].map(|x| Rect::new(x, 100.0, x + 40.0, 140.0));
    let mut s = group_and_rect();
    assert_eq!(drag(&mut s), squares);
    let mut s = group_and_rect();
    s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    assert_eq!(drag(&mut s), vec![]);
    let (mut s, [_, b, _]) = three_squares();
    s.edit("Pick", |_, sel| {
        sel.anchors.insert(b, [(0, 0), (0, 1)].into());
        Ok(())
    })
    .unwrap();
    assert_eq!(drag(&mut s), vec![Rect::new(200.0, 100.0, 240.0, 140.0)]);
}

/// A one-drag Reflect with an object selected in a symbol instance's art moves nothing, so it outlines nothing.
#[test]
fn a_one_drag_reflect_axis_outlines_no_art_it_leaves_in_place() {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    let mut s = session();
    let ids = [100.0, 160.0].map(|x| rect(&mut s, x, 100.0, 40.0, 40.0).0);
    let instance = s.execute("symbol.new", &json!({"name": "Pair", "ids": ids, "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
    s.execute("prefs.set", &json!({"key": "reflectDragDrawsAxis", "value": true})).unwrap();
    s.execute("symbol.instance.selectPart", &json!({"id": instance, "path": [1]})).unwrap();
    s.select_tool("reflect", v).unwrap();
    let before = s.doc().unwrap().doc.clone();
    for (kind, y) in [(PointerKind::Down, 50.0), (PointerKind::Drag, 20.0)] {
        s.pointer(&PointerEvent::new(kind, 400.0, y), v).unwrap();
    }
    assert!(s.doc().unwrap().interaction.is_some(), "the drag is under way");
    assert!(*s.doc().unwrap().doc == *before, "the instance stays where it is");
    assert_eq!(original_boxes(&mut s, v), vec![]);
}

/// The outlines of the art as it was are the same set in every step of a Reflect drag, and a new set
/// once a command run during the drag has moved the art.
#[test]
fn the_outlines_of_a_one_drag_reflect_axis_follow_an_edit_during_the_drag() {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    let (mut s, [_, b, _]) = three_squares();
    s.execute("prefs.set", &json!({"key": "reflectDragDrawsAxis", "value": true})).unwrap();
    s.select_tool("reflect", v).unwrap();
    let step = |s: &mut Session, kind, y| {
        s.pointer(&PointerEvent::new(kind, 270.0, y), v).unwrap();
        s.overlays(v).into_iter().find_map(|o| if let vectorcraft_tools::Overlay::Outlines { revision, .. } = o { Some(revision) } else { None })
    };
    assert_eq!(step(&mut s, PointerKind::Down, 50.0), None, "a press moves nothing");
    let first = step(&mut s, PointerKind::Drag, 30.0);
    assert!(first.is_some());
    assert_eq!(step(&mut s, PointerKind::Drag, 20.0), first);
    s.execute("object.transform", &json!({"ids": [b.0], "matrix": [1, 0, 0, 1, 0, 10]})).unwrap();
    let moved = step(&mut s, PointerKind::Drag, 15.0);
    assert!(moved.is_some() && moved != first, "{moved:?}");
    assert_eq!(original_boxes(&mut s, v), vec![Rect::new(200.0, 110.0, 240.0, 150.0)]);
}

#[test]
fn the_outlines_of_a_one_drag_reflect_axis_follow_real_time_drawing_samples() {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    let (mut s, [_, b, _]) = three_squares();
    s.execute("prefs.set", &json!({"key": "reflectDragDrawsAxis", "value": true})).unwrap();
    s.select_tool("reflect", v).unwrap();
    let at = |s: &mut Session, kind, y| s.pointer(&PointerEvent::new(kind, 270.0, y), v).unwrap();
    let real_time = |s: &mut Session, on| s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": on})).unwrap();
    let from = bounds(&s, b);
    at(&mut s, PointerKind::Down, 50.0);
    at(&mut s, PointerKind::Drag, 30.0);
    let mirrored = bounds(&s, b);
    assert!(!close(mirrored, from));
    assert_eq!(original_boxes(&mut s, v), vec![from]);

    real_time(&mut s, false);
    assert!(close(bounds(&s, b), mirrored));
    assert_eq!(original_boxes(&mut s, v), vec![from]);
    at(&mut s, PointerKind::Drag, 25.0);
    assert!(close(bounds(&s, b), from));
    assert!(original_boxes(&mut s, v).is_empty());

    real_time(&mut s, true);
    assert!(close(bounds(&s, b), from));
    assert!(original_boxes(&mut s, v).is_empty());
    at(&mut s, PointerKind::Drag, 20.0);
    assert!(close(bounds(&s, b), mirrored));
    assert_eq!(original_boxes(&mut s, v), vec![from]);
    at(&mut s, PointerKind::Up, 20.0);
}

#[test]
fn a_refused_reflect_preview_restores_the_art_and_clears_its_original_outline() {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    let mut s = session();
    s.prefs.reflect_drag_draws_axis = true;
    s.prefs.allow_snapping = false;
    let edge = vectorcraft_doc::MAX_COORD;
    let id = rect(&mut s, edge - 100.0, 100.0, 20.0, 20.0);
    let from = bounds(&s, id);
    s.select_tool("reflect", v).unwrap();
    let x = edge - 30.0;
    s.pointer(&PointerEvent::new(PointerKind::Down, x, 150.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, x - 20.0, 150.0), v).unwrap();
    assert!(!close(bounds(&s, id), from));
    assert_eq!(original_boxes(&mut s, v), vec![from]);

    let requests = s.pointer(&PointerEvent::new(PointerKind::Drag, x, 180.0), v).unwrap();
    assert!(
        requests.iter().any(|r| matches!(r, vectorcraft_engine::UiRequest::Status(text) if text.contains("coordinates out of range"))),
        "{requests:?}"
    );
    assert_eq!(bounds(&s, id), from);
    assert!(original_boxes(&mut s, v).is_empty());
}

#[test]
fn a_canceled_reflect_drag_keeps_the_waiting_axis_only_if_the_baseline_stayed_the_same() {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    for deselect in [false, true] {
        let (mut s, [_, id, _]) = three_squares();
        s.prefs.reflect_drag_draws_axis = true;
        s.prefs.allow_snapping = false;
        s.select_tool("reflect", v).unwrap();
        let at = |s: &mut Session, kind, x, y| s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
        let from = bounds(&s, id);
        let undo = undo_len(&s);
        at(&mut s, PointerKind::Down, 270.0, 50.0);
        at(&mut s, PointerKind::Up, 270.0, 50.0);
        assert!(s.tool_ends_on_escape(v));
        at(&mut s, PointerKind::Down, 400.0, 50.0);
        at(&mut s, PointerKind::Drag, 400.0, 20.0);
        if deselect {
            s.execute("select.none", &json!({})).unwrap();
        }
        at(&mut s, PointerKind::Drag, 400.0, 50.0);
        at(&mut s, PointerKind::Up, 400.0, 50.0);
        assert_eq!((bounds(&s, id), undo_len(&s)), (from, undo));
        assert_eq!(s.tool_ends_on_escape(v), !deselect);

        at(&mut s, PointerKind::Down, 270.0, 200.0);
        at(&mut s, PointerKind::Up, 270.0, 200.0);
        if deselect {
            assert_eq!((bounds(&s, id), undo_len(&s)), (from, undo));
        } else {
            assert!(close(bounds(&s, id), Rect::new(300.0, 100.0, 340.0, 140.0)));
            assert_eq!(undo_len(&s), undo + 1);
        }
    }
}

/// With `reflectDragDrawsAxis` on, one drag with the Reflect tool reflects the selection across the
/// vertical line it draws. While the button is down an outline shows where the art was; the
/// release leaves the reflected object alone, or with Alt the original and a copy, in one undo step,
/// and Escape leaves the document as it was.
#[test]
fn one_drag_of_the_reflect_tool_shows_both_sides_until_the_release() {
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    let at = |s: &mut Session, kind, y, alt| {
        s.pointer(&PointerEvent::new(kind, 270.0, y).with_mods(Mods { alt, ..Mods::default() }), v).unwrap();
    };
    let (from, mirrored) = (Rect::new(200.0, 100.0, 240.0, 140.0), Rect::new(300.0, 100.0, 340.0, 140.0));
    for (alt, escape) in [(false, false), (true, false), (false, true)] {
        let what = format!("Alt: {alt}, Escape: {escape}");
        let (mut s, [a, b, c]) = three_squares();
        assert!(!s.prefs.reflect_drag_draws_axis, "off by default");
        s.execute("prefs.set", &json!({"key": "reflectDragDrawsAxis", "value": true})).unwrap();
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        s.select_tool("reflect", v).unwrap();
        at(&mut s, PointerKind::Down, 50.0, false);
        at(&mut s, PointerKind::Drag, 35.0, false);
        at(&mut s, PointerKind::Drag, 20.0, false);
        assert!(close(bounds(&s, b), mirrored), "{what}: {:?}", bounds(&s, b));
        assert_eq!(original_boxes(&mut s, v), vec![from], "{what}: the outline of the square as it was");
        if escape {
            s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
        }
        at(&mut s, PointerKind::Up, 20.0, alt);
        assert_eq!(original_boxes(&mut s, v), vec![], "{what}: no outline after the drag");
        if escape {
            assert!(*s.doc().unwrap().doc == *before, "{what}: Escape leaves nothing");
            assert_eq!(undo_len(&s), undo, "{what}");
            continue;
        }
        let reflected = s.doc().unwrap().selection.objects[0];
        assert!(close(bounds(&s, reflected), mirrored), "{what}: {:?}", bounds(&s, reflected));
        if alt {
            assert_eq!(layer_kids(&s, 0), vec![a, b, reflected, c], "{what}: one copy");
            assert!(close(bounds(&s, b), from), "{what}: the original stays");
        } else {
            assert_eq!(layer_kids(&s, 0), vec![a, b, c], "{what}: no copy");
            assert_eq!(reflected, b, "{what}: the object itself");
        }
        assert_eq!(undo_len(&s), undo + 1, "{what}: one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(*s.doc().unwrap().doc == *before, "{what}: Undo gives back the document");
    }
}

/// A command that changes the drag's snapshot during an Alt-drag (showing the perspective grid)
/// keeps its change in the moves after it, which copy the changed snapshot.
#[test]
fn a_grid_shown_during_an_alt_drag_stays_shown_in_the_moves_after_it() {
    let mut s = group_and_rect();
    s.select_tool("selection", ViewInfo::default()).unwrap();
    drag_at(&mut s, PointerKind::Down, (120.0, 120.0), true);
    drag_at(&mut s, PointerKind::Drag, (140.0, 120.0), true);
    let show = json!({"visible": true});
    s.execute("perspective.grid.show", &show).unwrap();
    drag_at(&mut s, PointerKind::Drag, (160.0, 120.0), true);
    let (cmd, params) = previewed(&s);
    assert!(shows(&s, &on_a_new_session(Some(("perspective.grid.show", &show)), &cmd, &params)));
}

/// Canceling an Alt-drag after a few moves puts back the document and the selection it started
/// from, with no undo step, and it ends the interaction, which held the copies.
#[test]
fn canceling_an_alt_drag_leaves_the_document_as_it_was() {
    let mut s = group_and_rect();
    let (before, selection, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().selection.clone(), undo_len(&s));
    s.select_tool("selection", ViewInfo::default()).unwrap();
    drag_at(&mut s, PointerKind::Down, (120.0, 120.0), true);
    for x in [140.0, 160.0, 180.0] {
        drag_at(&mut s, PointerKind::Drag, (x, 120.0), true);
    }
    s.cancel_interaction().unwrap();
    let st = s.doc().unwrap();
    assert!(Arc::ptr_eq(&st.doc, &before), "the document it started from");
    assert_eq!(st.selection, selection);
    assert_eq!(undo_len(&s), undo);
    assert!(s.doc().unwrap().interaction.is_none());
}

/// Returns the ids of the children of the document's layer `layer` (0 is the bottom one).
fn layer_kids(s: &Session, layer: usize) -> Vec<NodeId> {
    s.doc().unwrap().doc.layers[layer].children().unwrap().iter().map(|n| n.id).collect()
}

/// Alt-drags the selection 80 pt down with `tool`, pressing at `press`.
fn alt_drag(s: &mut Session, tool: &str, press: (f64, f64)) {
    s.select_tool(tool, ViewInfo::default()).unwrap();
    drag_at(s, PointerKind::Down, press, true);
    for dy in [20.0, 50.0, 80.0] {
        drag_at(s, PointerKind::Drag, (press.0, press.1 + dy), true);
    }
    drag_at(s, PointerKind::Up, (press.0, press.1 + 80.0), true);
}

/// In Draw Behind, an Alt-drag with the Selection tool, or with Direct Selection on an object
/// selected whole, puts the copy directly below its original, selected, in one undo step. In Draw
/// Normal and Draw Inside the copy goes directly above it, as before.
#[test]
fn an_alt_drag_in_draw_behind_puts_the_copy_directly_below_its_original() {
    for (tool, press) in [("selection", (220.0, 120.0)), ("directSelection", (200.0, 100.0))] {
        for mode in ["behind", "normal", "inside"] {
            let (mut s, [a, b, c]) = three_squares();
            s.execute("view.drawMode", &json!({"mode": mode})).unwrap();
            let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
            alt_drag(&mut s, tool, press);
            let what = format!("{tool}, {mode}");
            let kids = layer_kids(&s, 0);
            let copy = s.doc().unwrap().selection.objects.clone();
            assert_eq!(copy.len(), 1, "{what}: the copy is selected");
            let want = if mode == "behind" { vec![a, copy[0], b, c] } else { vec![a, b, copy[0], c] };
            assert_eq!(kids, want, "{what}");
            assert!(close(bounds(&s, copy[0]), Rect::new(200.0, 180.0, 240.0, 220.0)), "{what}: {:?}", bounds(&s, copy[0]));
            assert!(close(bounds(&s, b), Rect::new(200.0, 100.0, 240.0, 140.0)), "{what}: the original stays");
            assert_eq!(undo_len(&s), undo + 1, "{what}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(*s.doc().unwrap().doc == *before, "{what}: Undo gives back the document");
        }
    }
}

/// In Draw Behind, an Alt-drag of several objects puts each copy directly below its own original,
/// in the original's group or layer: objects side by side in one layer, a group (copied whole) and
/// an object in another layer.
#[test]
fn an_alt_drag_in_draw_behind_puts_each_copy_below_its_own_original() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 40.0, 40.0);
    let x = rect(&mut s, 200.0, 100.0, 40.0, 40.0);
    let y = rect(&mut s, 260.0, 100.0, 40.0, 40.0);
    s.execute("select.set", &json!({"ids": [x.0, y.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let c = rect(&mut s, 400.0, 100.0, 40.0, 40.0);
    s.execute("layer.new", &json!({})).unwrap();
    let d = rect(&mut s, 500.0, 100.0, 40.0, 40.0);
    assert_eq!(layer_kids(&s, 0), vec![a, g, c]);
    assert_eq!(layer_kids(&s, 1), vec![d]);
    s.execute("select.set", &json!({"ids": [a.0, g.0, c.0, d.0]})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    let undo = undo_len(&s);
    alt_drag(&mut s, "selection", (120.0, 120.0));
    let (bottom, top) = (layer_kids(&s, 0), layer_kids(&s, 1));
    assert_eq!(bottom.len(), 6, "{bottom:?}");
    assert_eq!([bottom[1], bottom[3], bottom[5], top[1]], [a, g, c, d], "the originals keep their order");
    let copies = [bottom[0], bottom[2], bottom[4], top[0]];
    let mut selected = s.doc().unwrap().selection.objects.clone();
    selected.sort_unstable();
    let mut want = copies.to_vec();
    want.sort_unstable();
    assert_eq!(selected, want, "the copies are selected");
    let group_copy = s.doc().unwrap().doc.node(copies[1]).unwrap().children().map(Vec::len);
    assert_eq!(group_copy, Some(2), "the group is copied whole, once");
    assert_eq!(undo_len(&s), undo + 1);
}

/// `drawBehind` puts the copies of an interaction's previews below their originals only in Draw
/// Behind and only with `copy`: a later preview without it does not reuse the copies made below,
/// and a transform with `copy` but without `drawBehind`, `object.move` with `copy`, and Transform
/// Again after an Alt-drag in Draw Behind put their copies above. A `drawBehind` that is not true or
/// false is refused, and the document and its undo history stay as they were.
#[test]
fn only_an_alt_drag_copy_follows_draw_behind() {
    let (mut s, [a, b, c]) = three_squares();
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    s.begin_interaction("Copy").unwrap();
    let below = json!({"matrix": [1, 0, 0, 1, 0, 80], "copy": true, "drawBehind": true});
    s.preview("object.transform", &below).unwrap();
    let first = s.doc().unwrap().selection.objects.clone();
    assert_eq!(layer_kids(&s, 0), vec![a, first[0], b, c]);
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 90], "copy": true})).unwrap();
    let second = s.doc().unwrap().selection.objects.clone();
    assert_eq!(layer_kids(&s, 0), vec![a, b, second[0], c], "a copy without `drawBehind` goes above");
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 90], "copy": false, "drawBehind": true})).unwrap();
    assert_eq!(layer_kids(&s, 0), vec![a, b, c], "without `copy`, nothing is copied");
    s.cancel_interaction().unwrap();

    let (mut s, [a, b, c]) = three_squares();
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    for (cmd, params) in
        [("object.transform", json!({"matrix": [1, 0, 0, 1, 0, 80], "copy": true})), ("object.move", json!({"dx": 0, "dy": 80, "copy": true}))]
    {
        s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
        let copy = ids_of(&s.execute(cmd, &params).unwrap());
        assert_eq!(layer_kids(&s, 0), vec![a, b, copy[0], c], "{cmd}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // An object listed twice is copied twice, each copy directly below it in turn.
    let twice =
        ids_of(&s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 80], "copy": true, "drawBehind": true, "ids": [b.0, b.0]})).unwrap());
    assert_eq!(layer_kids(&s, 0), vec![a, twice[0], twice[1], b, c]);
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    alt_drag(&mut s, "selection", (220.0, 120.0));
    let copy = s.doc().unwrap().selection.objects.clone();
    assert_eq!(layer_kids(&s, 0), vec![a, copy[0], b, c]);
    let Some(LastTransform::Matrix(_, options)) = s.doc().unwrap().last_transform.clone() else { panic!("the drag is kept for Transform Again") };
    assert!(options.get("drawBehind").is_none(), "{options}");
    let again = ids_of(&s.execute("object.transformAgain", &json!({})).unwrap());
    assert_eq!(layer_kids(&s, 0), vec![a, copy[0], again[0], b, c], "Transform Again copies above");

    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let e = s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 0, 80], "copy": true, "drawBehind": "yes"})).unwrap_err();
    assert!(e.to_string().contains("`drawBehind` must be true or false"), "{e}");
    assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before));
    assert_eq!(undo_len(&s), undo);
}

/// In Draw Behind, the copy of a clip group's clipping path goes directly below it as plain art, so
/// the clipping path stays the group's clipping path; the copy of the clipped art goes below that art.
#[test]
fn a_copy_in_draw_behind_keeps_the_clipping_path() {
    let mut s = session();
    let art = rect(&mut s, 100.0, 100.0, 80.0, 80.0);
    rect(&mut s, 110.0, 110.0, 40.0, 40.0);
    s.execute("select.all", &json!({})).unwrap();
    let g = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let kids = |s: &Session| -> Vec<NodeId> { s.doc().unwrap().doc.node(g).unwrap().children().unwrap().iter().map(|n| n.id).collect() };
    let clip_of = |s: &Session| s.doc().unwrap().doc.node(g).unwrap().clipping_path().map(|n| n.id);
    let marked = |s: &Session| s.doc().unwrap().doc.node(g).unwrap().children().unwrap().iter().filter(|n| n.is_clipping_path()).count();
    let [clipped, mask] = kids(&s)[..] else { panic!("{:?}", kids(&s)) };
    assert_eq!(clipped, art);
    assert_eq!(clip_of(&s), Some(mask));
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    let params = |ids: [NodeId; 2]| json!({"matrix": [1, 0, 0, 1, 0, 80], "copy": true, "drawBehind": true, "ids": [ids[0].0, ids[1].0]});
    let copies = ids_of(&s.execute("object.transform", &params([mask, art])).unwrap());
    assert_eq!(kids(&s), vec![copies[1], art, copies[0], mask]);
    assert!(s.doc().unwrap().doc.node(g).unwrap().clips());
    assert_eq!((clip_of(&s), marked(&s)), (Some(mask), 1));
    s.execute("edit.undo", &json!({})).unwrap();
    // An object listed twice is copied one at a time, below the clipping path each time.
    let copies = ids_of(&s.execute("object.transform", &params([mask, mask])).unwrap());
    assert_eq!(kids(&s), vec![art, copies[0], copies[1], mask]);
    assert_eq!((clip_of(&s), marked(&s)), (Some(mask), 1));
}

/// Returns the `ids` of a command's reply.
fn ids_of(r: &Value) -> Vec<NodeId> {
    r["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect()
}

/// Alt pressed or let go partway through a move in perspective or of a ruler guide names the one undo
/// step for what the drag did in the end, with `altDragKeepsCopy` on or off.
#[test]
fn a_move_in_perspective_or_of_a_guide_is_named_for_whether_it_copied() {
    // The preference, Alt at each of the three moves (the last also at the release), and whether the drag copies.
    for (keeps, alts, copied) in [(true, [false, true, false], true), (false, [false, true, true], true), (false, [true, true, false], false)] {
        let what = format!("keeps: {keeps}, Alt: {alts:?}");
        let label = |s: &Session| s.doc().unwrap().history.undo.last().map(|e| e.label.clone());

        let (mut s, square) = square_and_group_in_perspective();
        keep_copy(&mut s, keeps);
        let [press, moves @ ..] = persp_drag(&s, square, false);
        s.select_tool("perspectiveSelection", ViewInfo::default()).unwrap();
        let undo = undo_len(&s);
        drag_at(&mut s, PointerKind::Down, press, false);
        for (at, alt) in moves.into_iter().zip(alts) {
            drag_at(&mut s, PointerKind::Drag, at, alt);
        }
        drag_at(&mut s, PointerKind::Up, moves[2], alts[2]);
        assert_eq!(layer_kids(&s, 0).len(), if copied { 4 } else { 2 }, "{what}: the objects");
        assert_eq!(undo_len(&s), undo + 1, "{what}: one undo step in perspective");
        assert_eq!(label(&s).as_deref(), Some(if copied { "Copy in Perspective" } else { "Move in Perspective" }), "{what}");

        let mut s = session();
        keep_copy(&mut s, keeps);
        s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
        s.select_tool("selection", ViewInfo::default()).unwrap();
        let undo = undo_len(&s);
        drag_at(&mut s, PointerKind::Down, (100.0, 200.0), false);
        for (x, alt) in [120.0, 140.0, 160.0].into_iter().zip(alts) {
            drag_at(&mut s, PointerKind::Drag, (x, 200.0), alt);
        }
        drag_at(&mut s, PointerKind::Up, (160.0, 200.0), alts[2]);
        assert_eq!(s.doc().unwrap().doc.ruler_guides().len(), if copied { 2 } else { 1 }, "{what}: the guides");
        assert_eq!(undo_len(&s), undo + 1, "{what}: one undo step for the guide");
        assert_eq!(label(&s).as_deref(), Some(if copied { "Copy Guide" } else { "Move Guide" }), "{what}");
    }
}

/// With `altDragKeepsCopy` on, a move in perspective whose first previews asked for a copy with the
/// pointer past the plane's horizon, where none can be made, has shown no copy: with Alt let go, it
/// moves the objects themselves. A copy shown later in the drag is kept, also when a preview past the
/// horizon comes after it. The same holds with Real-time Drawing off, whether or not the canvas drew
/// between the moves.
#[test]
fn a_copy_that_could_not_be_shown_is_not_kept_once_alt_is_released() {
    for real_time in [true, false] {
        for shown_later in [false, true] {
            let what = format!("real-time drawing: {real_time}, a copy shown later: {shown_later}");
            let (mut s, square) = square_and_group_in_perspective();
            keep_copy(&mut s, true);
            s.prefs.real_time_drawing = real_time;
            let [press, moves @ ..] = persp_drag(&s, square, false);
            let past = (grid(&s).vp_right + 30.0, press.1);
            s.select_tool("perspectiveSelection", ViewInfo::default()).unwrap();
            let step = |s: &mut Session, at, alt| drag_at(s, PointerKind::Drag, at, alt);
            drag_at(&mut s, PointerKind::Down, press, true);
            step(&mut s, past, true);
            if real_time {
                assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview.is_none(), "{what}: no copy past the horizon");
            }
            step(&mut s, moves[0], false);
            assert_eq!(previewed(&s).1["copy"], json!(false), "{what}: Alt let go before a copy showed");
            if shown_later {
                step(&mut s, moves[1], true);
                step(&mut s, past, false);
                step(&mut s, moves[2], false);
                assert_eq!(previewed(&s).1["copy"], json!(true), "{what}: the copy shown is kept");
            }
            drag_at(&mut s, PointerKind::Up, if shown_later { moves[2] } else { moves[0] }, false);
            assert_eq!(layer_kids(&s, 0).len(), if shown_later { 4 } else { 2 }, "{what}");
            let label = s.doc().unwrap().history.undo.last().map(|e| e.label.clone());
            assert_eq!(label.as_deref(), Some(if shown_later { "Copy in Perspective" } else { "Move in Perspective" }), "{what}");
        }
    }
}

/// With `altDragKeepsCopy` on, an Alt-drag of a plane widget keeps copying the objects on the plane
/// once Alt is let go. A plane with no objects on it has shown no copy, so it goes on moving alone.
#[test]
fn a_plane_with_no_objects_shows_no_copy_to_keep() {
    for (attached, want) in [(true, "copy"), (false, "none")] {
        let (mut s, square) = square_and_group_in_perspective();
        keep_copy(&mut s, true);
        if !attached {
            s.execute("edit.clear", &json!({})).unwrap();
        }
        let [press, moves @ ..] = persp_drag(&s, square, true);
        s.select_tool("perspectiveSelection", ViewInfo::default()).unwrap();
        drag_at(&mut s, PointerKind::Down, press, true);
        drag_at(&mut s, PointerKind::Drag, moves[0], true);
        assert_eq!(previewed(&s).1["objects"], json!("copy"), "objects on the plane: {attached}: Alt asks for copies");
        drag_at(&mut s, PointerKind::Drag, moves[1], false);
        assert_eq!(previewed(&s).1["objects"], json!(want), "objects on the plane: {attached}");
    }
}

/// With `altDragKeepsCopy` on, a copy that Alt asked for and let go of within one batch of samples was
/// never on show, so the drag moves the objects, however many such batches it has. That holds whether the
/// tool's previews in the batch are held (one object selected) or applied one by one (two, except with
/// the Selection tool), and with Real-time Drawing off. A copy on show since an earlier batch is kept.
#[test]
fn a_copy_asked_for_and_let_go_of_in_one_batch_of_samples_is_not_kept() {
    let v = ViewInfo::default();
    let at = |kind, y, alt| PointerEvent::new(kind, 220.0, y).with_mods(Mods { alt, ..Mods::default() });
    for tool in ["selection", "directSelection", "groupSelection"] {
        for (selected, real_time, shown_before) in [(1, true, false), (2, true, false), (1, false, false), (2, true, true), (1, false, true)] {
            let what = format!("{tool}, selected: {selected}, real-time drawing: {real_time}, a copy shown before: {shown_before}");
            let (mut s, [_, b, c]) = three_squares();
            if selected == 2 {
                s.execute("select.set", &json!({"ids": [b.0, c.0]})).unwrap();
            }
            keep_copy(&mut s, true);
            s.prefs.real_time_drawing = real_time;
            s.select_tool(tool, v).unwrap();
            s.pointer(&at(PointerKind::Down, 120.0, false), v).unwrap();
            for batch in [
                vec![at(PointerKind::Drag, 140.0, shown_before)],
                vec![at(PointerKind::Drag, 150.0, true), at(PointerKind::Drag, 160.0, false)],
                vec![at(PointerKind::Drag, 170.0, true), at(PointerKind::Drag, 200.0, false)],
                vec![at(PointerKind::Up, 200.0, false)],
            ] {
                let (fed, r) = s.pointer_samples(&batch, v);
                r.unwrap();
                assert_eq!(fed, batch.len(), "{what}: every sample fed");
            }
            assert_eq!(layer_kids(&s, 0).len(), if shown_before { 3 + selected } else { 3 }, "{what}");
            let label = s.doc().unwrap().history.undo.last().map(|e| e.label.clone());
            assert_eq!(label.as_deref(), Some(if shown_before { "Copy" } else { "Move" }), "{what}");
        }
    }
}

/// Each move of an Alt-drag with the Perspective Selection tool leaves the document and the selected
/// objects that one command with that move's params gives: `perspective.move` for objects and
/// `perspective.plane.move` for a plane widget. A move with Alt released moves the objects (or the
/// plane alone), and the next move with Alt copies them again with the first copies' ids. The
/// release keeps the last move as one undo step, Undo gives back the document, and a drag canceled
/// after its moves leaves the document as it was.
#[test]
fn each_move_of_an_alt_drag_in_perspective_gives_what_one_command_gives() {
    let by_one_command = |cmd: &str, params: &Value| {
        let (mut t, _) = square_and_group_in_perspective();
        t.execute(cmd, params).unwrap();
        let st = t.doc().unwrap();
        (Document::clone(&st.doc), st.selection.objects.clone())
    };
    for (widget, label) in [(false, "Copy in Perspective"), (true, "Move Plane")] {
        let (mut s, square) = square_and_group_in_perspective();
        let (before, originals, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().selection.objects.clone(), undo_len(&s));
        let [press, moves @ ..] = persp_drag(&s, square, widget);
        s.select_tool("perspectiveSelection", ViewInfo::default()).unwrap();
        drag_at(&mut s, PointerKind::Down, press, true);
        let mut copies = None;
        for (at, alt) in moves.into_iter().zip([true, false, true]) {
            drag_at(&mut s, PointerKind::Drag, at, alt);
            let (cmd, params) = previewed(&s);
            assert!(shows(&s, &by_one_command(&cmd, &params)), "{label}: the move to {at:?}, Alt: {alt}");
            let selected = s.doc().unwrap().selection.objects.clone();
            if alt {
                assert_eq!(copies.get_or_insert_with(|| selected.clone()), &selected, "{label}: the copies keep their ids");
            } else {
                assert_eq!(selected, originals, "{label}: the objects themselves");
            }
        }
        drag_at(&mut s, PointerKind::Up, moves[2], true);
        let (cmd, params) = s.journal.last().cloned().unwrap();
        assert!(shows(&s, &by_one_command(&cmd, &params)), "{label}: the release");
        assert_eq!(undo_len(&s), undo + 1);
        assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some(label));
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(*s.doc().unwrap().doc == *before, "{label}: Undo gives back the document");
        let doc = s.doc().unwrap().doc.clone();
        drag_at(&mut s, PointerKind::Down, press, true);
        for at in moves {
            drag_at(&mut s, PointerKind::Drag, at, true);
        }
        s.cancel_interaction().unwrap();
        assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &doc), "{label}: Cancel puts back the document");
        assert_eq!(s.doc().unwrap().selection.objects, originals);
        assert_eq!(undo_len(&s), undo);
    }
}

/// On a grid as files from before attachments were kept on the objects store it (the grid lists the
/// attachments, and the objects have none of their own), each move of an Alt-drag with the
/// Perspective Selection tool, of the objects or of a plane widget, leaves what one command with
/// that move's params gives, with the copies attached to the right plane.
#[test]
fn an_alt_drag_in_perspective_on_a_grid_from_an_older_file_attaches_the_copies() {
    let older = || {
        let (s, square) = square_and_group_in_perspective();
        let ids = s.doc().unwrap().selection.objects.clone();
        let mut d = Document::clone(&s.doc().unwrap().doc);
        let mut attached = serde_json::Map::new();
        for id in &ids {
            persp::release(d.node_mut(*id).unwrap());
            attached.insert(id.0.to_string(), json!("right"));
        }
        d.unknown.get_mut(persp::DOC_KEY).unwrap()["attached"] = Value::Object(attached);
        let mut t = Session::new();
        t.add_document(d, None);
        t.execute("select.set", &json!({"ids": ids})).unwrap();
        (t, square)
    };
    for (what, widget) in [("objects", false), ("plane widget", true)] {
        let (mut s, square) = older();
        let [press, moves @ ..] = persp_drag(&s, square, widget);
        s.select_tool("perspectiveSelection", ViewInfo::default()).unwrap();
        drag_at(&mut s, PointerKind::Down, press, true);
        for at in moves {
            drag_at(&mut s, PointerKind::Drag, at, true);
            let (cmd, params) = previewed(&s);
            let (mut t, _) = older();
            t.execute(&cmd, &params).unwrap();
            let st = t.doc().unwrap();
            assert!(shows(&s, &(Document::clone(&st.doc), st.selection.objects.clone())), "{what}: the move to {at:?}");
            let d = &s.doc().unwrap().doc;
            for copy in &s.doc().unwrap().selection.objects {
                assert_eq!(persp::attachment(d.node(*copy).unwrap()).map(|a| a.0), Some(Plane::Right), "{what}: the copy {copy:?} is attached");
            }
        }
    }
}

#[test]
fn rotate_tool_alt_click_requests_dialog() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    let alt = Mods { alt: true, ..Default::default() };
    let ui = gesture(&mut s, "rotate", &[(10.0, 20.0), (10.0, 20.0)], alt);
    assert_eq!(ui, vec![UiRequest::Dialog("rotate".into(), json!({"angle": 0, "origin": [10.0, 20.0]}))]);
}

#[test]
fn scale_tool_click_origin_then_drag() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    gesture(&mut s, "scale", &[(100.0, 100.0), (100.0, 100.0)], Mods::default());
    gesture(&mut s, "scale", &[(200.0, 200.0), (250.0, 250.0), (300.0, 300.0), (300.0, 300.0)], Mods::default());
    assert!(close(bounds(&s, a), Rect::new(100.0, 100.0, 300.0, 300.0)), "{:?}", bounds(&s, a));
}

#[test]
fn reflect_and_shear_tools() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    // Reflect across a vertical axis through the centre (150,125): bounds unchanged, geometry mirrored.
    gesture(&mut s, "reflect", &[(150.0, 50.0), (150.0, 40.0), (150.0, 20.0), (150.0, 20.0)], Mods::default());
    assert!(close(bounds(&s, a), Rect::new(100.0, 100.0, 200.0, 150.0)));
    // Shear horizontally: top edge shifts right by 25 relative to the centre row.
    gesture(&mut s, "shear", &[(150.0, 100.0), (160.0, 100.0), (175.0, 100.0), (175.0, 100.0)], Mods::default());
    let b = bounds(&s, a);
    assert!((b.width() - 150.0).abs() < 1e-6, "{b:?}");
}

/// Two clicks with the Reflect tool reflect the selection across the line through both points as
/// one undo step; with Alt on the second click, a copy is reflected and Undo removes it.
#[test]
fn two_reflect_clicks_reflect_across_their_line_as_one_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    s.select_tool("reflect", ViewInfo::default()).unwrap();
    let click = |s: &mut Session, x: f64, y: f64, alt: bool| {
        drag_at(s, PointerKind::Down, (x, y), alt);
        drag_at(s, PointerKind::Up, (x, y), alt);
    };
    let n = undo_len(&s);
    click(&mut s, 300.0, 50.0, false);
    assert_eq!(undo_len(&s), n);
    assert!(close(bounds(&s, a), Rect::new(100.0, 100.0, 200.0, 150.0)));
    click(&mut s, 300.0, 250.0, false);
    assert!(close(bounds(&s, a), Rect::new(400.0, 100.0, 500.0, 150.0)), "{:?}", bounds(&s, a));
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(close(bounds(&s, a), Rect::new(100.0, 100.0, 200.0, 150.0)));

    let children = |s: &Session| s.doc().unwrap().doc.layers[0].children().unwrap().len();
    click(&mut s, 50.0, 300.0, false);
    click(&mut s, 350.0, 300.0, true);
    assert_eq!(children(&s), 2);
    assert!(close(bounds(&s, a), Rect::new(100.0, 100.0, 200.0, 150.0)));
    // The copy is selected and reflected across y = 300.
    let copy = s.doc().unwrap().selection.objects.clone();
    assert!(copy.len() == 1 && copy[0] != a, "{copy:?}");
    assert!(close(bounds(&s, copy[0]), Rect::new(100.0, 450.0, 200.0, 500.0)), "{:?}", bounds(&s, copy[0]));
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(children(&s), 1);
}

/// #12853: with Shift held, the line hovered from the first Reflect click steps to the vertical axis
/// near the pointer, and the second click reflects the selection across that line in one undo step.
#[test]
fn a_second_reflect_click_with_shift_reflects_across_the_hovered_line() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    s.select_tool("reflect", ViewInfo::default()).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        drag_at(&mut s, kind, (300.0, 50.0), false);
    }
    let n = undo_len(&s);
    let shift = Mods { shift: true, ..Mods::default() };
    let send = |s: &mut Session, kind: PointerKind| s.pointer(&PointerEvent::new(kind, 315.0, 250.0).with_mods(shift), ViewInfo::default()).unwrap();
    send(&mut s, PointerKind::Move);
    let line = s.overlays(ViewInfo::default()).into_iter().find_map(|o| match o {
        vectorcraft_tools::Overlay::Line { a, b, dashed: true, .. } => Some((a, b)),
        _ => None,
    });
    let (from, to) = line.unwrap();
    assert!((from.x - 300.0).abs() < 1e-9 && (to.x - from.x).abs() < 1e-9 && to.y > from.y, "{from:?} {to:?}");
    send(&mut s, PointerKind::Down);
    send(&mut s, PointerKind::Up);
    assert!(close(bounds(&s, a), Rect::new(400.0, 100.0, 500.0, 150.0)), "{:?}", bounds(&s, a));
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(close(bounds(&s, a), Rect::new(100.0, 100.0, 200.0, 150.0)));
}

/// Reflect and Shear return an error for an `axis` they don't take, naming it (both also take an
/// angle, Shear's from -359° to 359°): nothing moves and no undo step is recorded. A null `axis` counts as not given: Reflect
/// then reflects across the vertical axis and Shear shears along the horizontal one.
#[test]
fn reflect_and_shear_reject_unknown_axes_without_changing_state() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 30.0, 10.0);
    let n = undo_len(&s);
    let reflect = "axis must be \"vertical\", \"horizontal\" or an angle in degrees";
    let shear = "axis must be \"horizontal\", \"vertical\" or an angle in degrees from -359 to 359";
    for (cmd, p, msg) in [
        ("object.reflect", json!({"axis": "diagonal", "origin": [0, 0]}), format!("{reflect}, not `diagonal`")),
        ("object.reflect", json!({"axis": "45", "origin": [0, 0]}), format!("{reflect}, not `45`")),
        ("object.reflect", json!({"axis": true, "origin": [0, 0]}), format!("{reflect}, not `true`")),
        ("object.shear", json!({"angle": 30, "axis": "diagonal"}), format!("{shear}, not `diagonal`")),
        ("object.shear", json!({"angle": 30, "axis": "90"}), format!("{shear}, not `90`")),
        ("object.shear", json!({"angle": 30, "axis": 360}), format!("{shear}, not `360`")),
        ("object.shear", json!({"angle": 30, "axis": -359.5}), format!("{shear}, not `-359.5`")),
        ("object.shear", json!({"angle": 30, "axis": [45]}), format!("{shear}, not `[45]`")),
        ("object.shear", json!({"angle": 30, "axis": false}), format!("{shear}, not `false`")),
    ] {
        let e = s.execute(cmd, &p).expect_err(&format!("{cmd} {p}"));
        assert_eq!(e.to_string(), format!("invalid parameters for `{cmd}`: {msg}"));
    }
    assert!(close(bounds(&s, a), Rect::new(10.0, 20.0, 40.0, 30.0)), "nothing moved: {:?}", bounds(&s, a));
    assert_eq!(undo_len(&s), n, "no undo step");
    s.execute("object.reflect", &json!({"axis": null, "origin": [0, 0]})).unwrap();
    assert!(close(bounds(&s, a), Rect::new(-40.0, 20.0, -10.0, 30.0)), "across the vertical axis: {:?}", bounds(&s, a));
    s.execute("object.reflect", &json!({"axis": 0, "origin": [0, 0]})).unwrap();
    assert!(close(bounds(&s, a), Rect::new(-40.0, -30.0, -10.0, -20.0)), "an angle still reflects: {:?}", bounds(&s, a));
    s.execute("object.shear", &json!({"angle": 45, "axis": null, "origin": [0, 0]})).unwrap();
    let b = bounds(&s, a);
    assert!((b.y0 + 30.0).abs() < 1e-6 && (b.y1 + 20.0).abs() < 1e-6 && b.width() > 30.0, "along the horizontal axis: {b:?}");
}

/// Shear takes an angle from -359 to 359 degrees and shears by its tangent: 60 and -60 slant
/// opposite ways, and 120 and 300 slant as -60 does.
#[test]
fn shear_angles_slant_by_their_tangent() {
    let run = 100.0 * 60f64.to_radians().tan();
    for (angle, want) in [
        (60.0, Rect::new(-run, 0.0, 100.0, 100.0)),
        (-60.0, Rect::new(0.0, 0.0, 100.0 + run, 100.0)),
        (120.0, Rect::new(0.0, 0.0, 100.0 + run, 100.0)),
        (300.0, Rect::new(0.0, 0.0, 100.0 + run, 100.0)),
        (-359.0, Rect::new(-100.0 * 1f64.to_radians().tan(), 0.0, 100.0, 100.0)),
    ] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("object.shear", &json!({"angle": angle, "origin": [0, 0]})).unwrap();
        assert!(close(bounds(&s, a), want), "{angle}: {:?}, want {want:?}", bounds(&s, a));
    }
}

/// Shear returns an error for an angle outside -359 to 359 and for ±90 and ±270, which have no
/// finite shear (within a billionth of a degree too); nothing moves and no undo step is recorded.
#[test]
fn shear_rejects_angles_with_no_shear_or_out_of_range() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 30.0, 10.0);
    let n = undo_len(&s);
    let none = |v: f64| format!("invalid parameters for `object.shear`: `angle` cannot be {v}: ±90 and ±270 degrees have no shear");
    let range = |v: f64| format!("invalid parameters for `object.shear`: `angle` must be from -359 to 359 degrees, not {v}");
    for (angle, msg) in [
        (90.0, none(90.0)),
        (-90.0, none(-90.0)),
        (270.0, none(270.0)),
        (-270.0, none(-270.0)),
        (90.0 + 1e-12, none(90.0 + 1e-12)),
        (360.0, range(360.0)),
        (-359.5, range(-359.5)),
        (1e300, range(1e300)),
    ] {
        let e = s.execute("object.shear", &json!({"angle": angle})).expect_err(&angle.to_string());
        assert_eq!(e.to_string(), msg);
    }
    assert!(s.execute("object.shear", &json!({"angle": "45"})).is_err(), "a string is not an angle");
    assert!(close(bounds(&s, a), Rect::new(10.0, 20.0, 40.0, 30.0)), "nothing moved: {:?}", bounds(&s, a));
    assert_eq!(undo_len(&s), n, "no undo step");
}

/// Shear by 0, 180 or -180 degrees, along either axis or a line at an angle, has no slant: the art keeps
/// its exact coordinates and no undo step is recorded.
#[test]
fn shear_by_0_and_180_changes_nothing() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 20.0, 30.0, 10.0);
    let before = bounds(&s, a);
    let n = undo_len(&s);
    for angle in [180.0, -180.0, 0.0, 180.0 + 1e-12, -180.0 - 1e-12] {
        for axis in [json!("horizontal"), json!("vertical"), json!(4), json!(40)] {
            s.execute("object.shear", &json!({"angle": angle, "axis": axis})).unwrap();
            assert_eq!(bounds(&s, a), before, "{angle} {axis}");
            assert_eq!(undo_len(&s), n, "{angle} {axis}: no undo step");
        }
    }
}

/// The matrix of a shear without a slant is the identity along a line at any angle.
#[test]
fn no_slant_is_the_identity_along_every_line() {
    for axis in -359..=359 {
        let matrix = vectorcraft_engine::cmd::shear_matrix(Some(&json!(axis)), 0.0);
        assert_eq!(matrix, Ok(Affine::IDENTITY), "{axis}°");
    }
}

/// Shear along an axis at an angle, counter-clockwise from horizontal on the page: each point
/// slides along the axis by the tangent of the shear angle times its distance across the axis
/// from the origin. -359° and 359° are taken, the shear is one undo step and Transform Again
/// repeats it; 0° and 90° shear as the named axes do, and a copy leaves the original in place.
#[test]
fn shear_along_an_axis_at_an_angle() {
    let anchors = |s: &Session, id: NodeId| -> Vec<Point> {
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, an)| an.p).collect()
    };
    // The axis's direction and the direction a quarter turn counter-clockwise from it, with y down.
    let sheared = |p: Point, o: Point, axis: f64, angle: f64| {
        let (a, k) = (axis.to_radians(), angle.to_radians().tan());
        let (along, across) = (Vec2::new(a.cos(), -a.sin()), Vec2::new(-a.sin(), -a.cos()));
        p + along * (k * (p - o).dot(across))
    };
    let near = |a: &[Point], b: &[Point]| a.len() == b.len() && a.iter().zip(b).all(|(p, q)| p.distance(*q) < 1e-9);
    let o = Point::new(20.0, 30.0);
    for (axis, angle) in [(45.0, 30.0), (-120.5, 20.0), (359.0, 30.0), (-359.0, -30.0), (30.0, 30.0)] {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 60.0, 20.0);
        let before = anchors(&s, a);
        let n = undo_len(&s);
        s.execute("object.shear", &json!({"angle": angle, "axis": axis, "origin": [o.x, o.y]})).unwrap();
        let want: Vec<Point> = before.iter().map(|p| sheared(*p, o, axis, angle)).collect();
        assert!(near(&anchors(&s, a), &want), "{axis}° {angle}°: {:?}, not {want:?}", anchors(&s, a));
        assert_eq!(undo_len(&s), n + 1, "one undo step");
        s.execute("object.transformAgain", &json!({})).unwrap();
        let again: Vec<Point> = want.iter().map(|p| sheared(*p, o, axis, angle)).collect();
        assert!(near(&anchors(&s, a), &again), "Transform Again at {axis}°: {:?}", anchors(&s, a));
    }
    for (named, axis) in [("horizontal", 0.0), ("vertical", 90.0), ("vertical", -270.0)] {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 60.0, 20.0);
        s.execute("object.shear", &json!({"angle": 30, "axis": named, "origin": [o.x, o.y]})).unwrap();
        let by_name = anchors(&s, a);
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("object.shear", &json!({"angle": 30, "axis": axis, "origin": [o.x, o.y]})).unwrap();
        assert!(near(&anchors(&s, a), &by_name), "{axis}° shears as {named}: {:?}, not {by_name:?}", anchors(&s, a));
    }
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 60.0, 20.0);
    let before = anchors(&s, a);
    s.execute("object.shear", &json!({"angle": 30, "axis": 45, "origin": [o.x, o.y], "copy": true})).unwrap();
    assert!(near(&anchors(&s, a), &before), "the original stays: {:?}", anchors(&s, a));
    let copy = *s.doc().unwrap().selection.objects.first().unwrap();
    assert_ne!(copy, a, "the copy is selected");
    let want: Vec<Point> = before.iter().map(|p| sheared(*p, o, 45.0, 30.0)).collect();
    assert!(near(&anchors(&s, copy), &want), "the copy is sheared: {:?}", anchors(&s, copy));
}

#[test]
fn distort_command_maps_corners() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("object.distort", &json!({"corners": [[10, 0], [90, 0], [100, 100], [0, 100]]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let pts: Vec<Point> = d.node(a).unwrap().path_data().unwrap().anchors().map(|(_, _, an)| an.p).collect();
    for want in [Point::new(10.0, 0.0), Point::new(90.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)] {
        assert!(pts.iter().any(|p| p.distance(want) < 1e-6), "{pts:?} missing {want:?}");
    }
    assert!(s.execute("object.distort", &json!({"corners": [[0, 0]]})).is_err());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(close(bounds(&s, a), Rect::new(0.0, 0.0, 100.0, 100.0)));
}

/// Free Distort warps an object listed twice in `ids` once.
#[test]
fn distort_command_warps_an_object_listed_twice_once() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let corners = json!([[0, 0], [200, 0], [200, 200], [0, 200]]);
    let r = s.execute("object.distort", &json!({"ids": [a.0, a.0], "corners": corners})).unwrap();
    assert_eq!(r["ids"], json!([a.0]));
    assert!(close(bounds(&s, a), Rect::new(0.0, 0.0, 200.0, 200.0)), "{:?}", bounds(&s, a));
}

/// Free Distort warps the art of a linked opacity mask with the object it masks, and one undo puts
/// both back; an unlinked mask stays where it is.
#[test]
fn distort_command_warps_a_linked_opacity_mask_with_its_object() {
    for linked in [true, false] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let b = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        if !linked {
            s.execute("transparency.unlinkOpacityMask", &json!({})).unwrap();
        }
        let mask_path = |s: &Session| s.doc().unwrap().doc.node(a).unwrap().extras().mask.as_ref().unwrap().art.path_data().cloned();
        let path = |s: &Session| s.doc().unwrap().doc.node(a).unwrap().path_data().cloned();
        let before = (path(&s), mask_path(&s));
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.execute("object.distort", &json!({"corners": [[10, 0], [90, 0], [100, 100], [0, 100]]})).unwrap();
        assert!(path(&s) != before.0);
        let want = if linked { path(&s) } else { before.1.clone() };
        assert_eq!(mask_path(&s), want, "linked: {linked}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((path(&s), mask_path(&s)), before);
    }
}

/// Free Distort of a group warps the linked opacity mask of a path inside it with the path.
#[test]
fn distort_command_warps_the_linked_mask_of_a_path_in_a_group() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let c = rect(&mut s, 150.0, 0.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [a.0, c.0]})).unwrap();
    let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let before = s.doc().unwrap().doc.node(a).unwrap().path_data().cloned();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[10, 0], [190, 0], [200, 100], [0, 100]]})).unwrap();
    let a = s.doc().unwrap().doc.node(a).unwrap();
    assert!(a.path_data().cloned() != before, "the path is warped");
    assert_eq!(a.extras().mask.as_ref().unwrap().art.path_data(), a.path_data(), "and so is its mask");
}

/// Corners where the box already stands change nothing: no undo step, the document as it was. A
/// corner moved by a hundredth of a point is a warp.
#[test]
fn unchanged_distort_records_no_history() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[a], false).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let n = undo_len(&s);
    let at = |x1: f64| json!([[b.x0, b.y0], [x1, b.y0], [b.x1, b.y1], [b.x0, b.y1]]);
    assert_eq!(s.execute("object.distort", &json!({"corners": at(b.x1)})).unwrap()["ids"], json!([a.0]));
    assert_eq!(undo_len(&s), n);
    assert!(s.doc().unwrap().doc == doc, "the document is unchanged");
    s.execute("object.distort", &json!({"corners": at(b.x1 + 0.01)})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    assert!(s.doc().unwrap().doc != doc);
}

#[test]
fn distort_perspective_midpoint_is_projective() {
    // Distort a tiny probe at the centre of a 100×100 source box into a trapezoid: with a real
    // perspective warp the centre lands where the quad's diagonals cross (y = 100/6), not at y = 50.
    let mut s = session();
    let probe = rect(&mut s, 49.999, 49.999, 0.002, 0.002);
    s.execute("object.distort", &json!({"corners": [[40, 0], [60, 0], [100, 100], [0, 100]], "from": [0, 0, 100, 100], "ids": [probe.0]})).unwrap();
    let c = bounds(&s, probe).center();
    assert!((c.x - 50.0).abs() < 1e-6);
    assert!((c.y - 100.0 / 6.0).abs() < 1e-3, "{c:?}");
}

fn corners(s: &Session, id: NodeId) -> [Point; 4] {
    s.doc().unwrap().doc.node(id).unwrap().image_corners().unwrap()
}

fn assert_corners(got: [Point; 4], want: [(f64, f64); 4]) {
    for (g, (x, y)) in got.iter().zip(want) {
        assert!(g.distance(Point::new(x, y)) < 1e-9, "{got:?} against {want:?}");
    }
}

/// Perspective Distort and Free Distort put an image's corners exactly on the handles, in one
/// undo step; the image is bounded and clicked by its corners, and a move takes them along.
#[test]
fn distort_puts_an_images_corners_on_the_handles() {
    for want in [[(40.0, 0.0), (60.0, 0.0), (100.0, 100.0), (0.0, 100.0)], [(10.0, 5.0), (90.0, 0.0), (120.0, 110.0), (0.0, 100.0)]] {
        let mut s = session();
        let img = placed_image(&mut s);
        let undo = undo_len(&s);
        let corners_json: Vec<[f64; 2]> = want.iter().map(|(x, y)| [*x, *y]).collect();
        s.execute("object.distort", &json!({ "corners": corners_json })).unwrap();
        assert_eq!(undo_len(&s), undo + 1);
        assert_corners(corners(&s, img), want);
        assert!(s.doc().unwrap().doc.node(img).unwrap().is_distorted_image());
        let b = bounds(&s, img);
        let xs = want.map(|c| c.0);
        let ys = want.map(|c| c.1);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(b.x0, xs.iter().copied().fold(f64::MAX, f64::min)) && near(b.x1, xs.iter().copied().fold(f64::MIN, f64::max)), "{b:?}");
        assert!(near(b.y0, ys.iter().copied().fold(f64::MAX, f64::min)) && near(b.y1, ys.iter().copied().fold(f64::MIN, f64::max)), "{b:?}");
        s.execute("object.move", &json!({"dx": 10, "dy": 20})).unwrap();
        assert_corners(corners(&s, img), want.map(|(x, y)| (x + 10.0, y + 20.0)));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_corners(corners(&s, img), [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        assert!(!s.doc().unwrap().doc.node(img).unwrap().is_distorted_image());
    }
    // Clicks: inside the trapezoid hits the image; inside its old square but outside the
    // trapezoid does not.
    let mut s = session();
    let img = placed_image(&mut s);
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    let doc = &s.doc().unwrap().doc;
    let opt = vectorcraft_doc::hit::HitOptions::default();
    assert_eq!(vectorcraft_doc::hit::hit_test(doc, Point::new(50.0, 50.0), opt).map(|h| h.leaf), Some(img));
    assert_eq!(vectorcraft_doc::hit::hit_test(doc, Point::new(5.0, 10.0), opt).map(|h| h.leaf), None);
}

/// Distorted together with a path, the image's corners and the path's anchors follow one warp.
#[test]
fn distort_moves_an_image_and_a_path_as_one() {
    let mut s = session();
    let img = placed_image(&mut s);
    let path = rect(&mut s, 100.0, 0.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [img.0, path.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[0, 0], [200, 0], [200, 100], [50, 100]]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let anchors: Vec<Point> = d.node(path).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect();
    let q = corners(&s, img);
    // The image's right edge and the path's left edge were one line, and stay one where the warp
    // moves it.
    assert!(q[2].distance(Point::new(100.0, 100.0)) > 1.0, "{q:?}");
    for p in [q[1], q[2]] {
        assert!(anchors.iter().any(|a| a.distance(p) < 1e-9), "{p:?} not in {anchors:?}");
    }
}

/// Corners that would fold an image over are refused: nothing changes and no undo step is kept.
/// A distorted image keeps its distortion where commands that cannot keep it are asked to work.
#[test]
fn distort_refuses_a_folded_image_and_crop_and_trace_refuse_a_distorted_one() {
    let mut s = session();
    let img = placed_image(&mut s);
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let e = s.execute("object.distort", &json!({"corners": [[0, 0], [100, 0], [0, 100], [100, 100]]})).unwrap_err().to_string();
    assert!(e.contains("convex"), "{e}");
    assert_eq!(undo_len(&s), undo);
    assert_eq!(s.doc().unwrap().doc, before);
    // Three corners on one line give no perspective map at all.
    let e = s.execute("object.distort", &json!({"corners": [[0, 0], [200, 0], [100, 50], [0, 100]]})).unwrap_err().to_string();
    assert!(e.contains("convex"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    // A convex shape too small for a perspective map: the corners could not reach the handles.
    let e = s.execute("object.distort", &json!({"corners": [[0, 0], [1e-7, 0], [8e-8, 1e-7], [0, 1e-7]]})).unwrap_err().to_string();
    assert!(e.contains("too close together"), "{e}");
    // The same shape far from the origin: its distance from it does not hide the missed corner.
    let x = 1_000_000.0;
    let e = s.execute("object.distort", &json!({"corners": [[x, 0], [x + 1e-7, 0], [x + 8e-8, 1e-7], [x, 1e-7]]})).unwrap_err().to_string();
    assert!(e.contains("too close together"), "{e}");
    // A long, thin shape with one side all but gone.
    let e = s.execute("object.distort", &json!({"corners": [[0, 0], [1_000_000, 0], [1_000_000, 1e-19], [0, 1]]})).unwrap_err().to_string();
    assert!(e.contains("too close together"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_len(&s), undo);
    // A small shape near the edge of the canvas is still distorted.
    let o = vectorcraft_doc::MAX_COORD - 2.0;
    let far = [[o, o], [o + 1.0, o], [o + 0.2130712, o + 1.0], [o, o + 1.0]];
    s.execute("object.distort", &json!({ "from": [0, 0, 100, 100], "corners": far })).unwrap();
    assert!(s.doc().unwrap().doc.node(img).unwrap().is_distorted_image());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(undo_len(&s), undo);
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    for (cmd, params) in [
        ("object.cropImage", json!({})),
        ("imageTrace.make", json!({})),
        ("object.mesh.create", json!({})),
        // Vector art has no pixels to put between the corners.
        (
            "file.place",
            json!({"replace": true, "name": "b.svg", "dataBase64": vectorcraft_format::base64_encode(b"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect width='9' height='9'/></svg>")}),
        ),
    ] {
        let e = s.execute(cmd, &params).unwrap_err().to_string();
        // Every command gives the one shared refusal, which the complete-message catalogs translate.
        assert!(e.contains("is an image changed by Perspective Distort or Free Distort, which this command does not work on"), "{cmd}: {e}");
    }
    assert!(s.doc().unwrap().doc.node(img).unwrap().is_distorted_image());
    assert_eq!(undo_len(&s), undo + 1);
    // Type replaces a distorted image by its bounds, which the corners give: not refused.
    let text = json!({"replace": true, "name": "note.txt", "dataBase64": vectorcraft_format::base64_encode(b"Hello")});
    let out = s.execute("file.place", &text).unwrap();
    let id = NodeId(out["ids"][0].as_u64().unwrap());
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, vectorcraft_doc::NodeKind::Text(_)));
}

/// Create Gradient Mesh on a path and a distorted image converts the path and names the image it
/// left as it is, with the shared refusal.
#[test]
fn mesh_create_reports_the_distorted_image_it_skips() {
    let mut s = session();
    let img = placed_image(&mut s);
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    let path = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [img.0, path.0]})).unwrap();
    let out = s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    assert_eq!(out["ids"].as_array().map(Vec::len), Some(1), "{out}");
    let skipped = out["skipped"].as_array().expect("the skipped image");
    assert_eq!(skipped.len(), 1, "{out}");
    assert_eq!(skipped[0]["id"], json!(img.0));
    assert!(skipped[0]["reason"].as_str().unwrap().contains("Perspective Distort or Free Distort"), "{out}");
    assert!(s.doc().unwrap().doc.node(img).unwrap().is_distorted_image());
    // Without a distorted image, no `skipped`.
    let other = rect(&mut s, 400.0, 0.0, 100.0, 100.0);
    let out = s.execute("object.mesh.create", &json!({"ids": [other.0], "rows": 1, "cols": 1})).unwrap();
    assert!(out.get("skipped").is_none(), "{out}");
}

/// Create Gradient Mesh gives distorted images one cause in `warning`, and lists in `skipped` an
/// image whose pixels can't be read, a path with no outline and, with `at`, a path outside the
/// point's reach. Existing meshes are ignored. An `at` of `null` is refused and changes nothing.
#[test]
fn mesh_create_reports_every_object_it_leaves() {
    let mut s = session();
    let a = placed_image(&mut s);
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    let b = placed_image(&mut s);
    s.execute("object.distort", &json!({ "corners": [[30, 0], [70, 0], [100, 100], [0, 100]] })).unwrap();
    let unread = placed_image(&mut s);
    let path = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    let no_outline = rect(&mut s, 400.0, 100.0, 10.0, 10.0);
    s.edit("Leave a lone anchor", |d, _| {
        let NodeKind::Path { path, .. } = &mut d.node_mut(no_outline).unwrap().kind else { panic!("expected a path") };
        path.subpaths = vec![craft_geom::SubPath::polyline(&[Point::new(400.0, 100.0)], true)];
        Ok(())
    })
    .unwrap();
    let out = s.execute("object.mesh.create", &json!({"ids": [a.0, b.0, unread.0, path.0, no_outline.0], "rows": 1, "cols": 1})).unwrap();
    assert_eq!(out["ids"], json!([path.0]), "{out}");
    let mut ids: Vec<u64> = out["skipped"].as_array().expect("skipped").iter().filter_map(|k| k["id"].as_u64()).collect();
    ids.sort();
    let mut want = vec![a.0, b.0, unread.0, no_outline.0];
    want.sort();
    assert_eq!(ids, want, "{out}");
    let warning = out["warning"].as_str().unwrap_or_default();
    assert_eq!(warning.matches("Perspective Distort or Free Distort").count(), 1, "{warning}");
    assert!(warning.contains("the image's pixels can't be read"), "{warning}");
    assert!(warning.contains("the path has no outline a gradient mesh can follow"), "{warning}");
    let inside = rect(&mut s, 400.0, 0.0, 100.0, 100.0);
    let outside = rect(&mut s, 400.0, 300.0, 10.0, 10.0);
    let existing_mesh = s.doc().unwrap().doc.node(path).unwrap().clone();
    let out = s.execute("object.mesh.create", &json!({"ids": [inside.0, outside.0, path.0], "at": [450, 50]})).unwrap();
    assert_eq!(out["ids"], json!([inside.0]), "{out}");
    assert_eq!(out["skipped"].as_array().unwrap().len(), 1, "{out}");
    assert_eq!(out["skipped"][0]["id"], json!(outside.0), "{out}");
    assert!(out["warning"].as_str().unwrap_or_default().contains("point is outside the object"), "{out}");
    assert_eq!(s.doc().unwrap().doc.node(path), Some(&existing_mesh));
    // `at` given as null is refused.
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);
    let e = s.execute("object.mesh.create", &json!({"ids": [outside.0], "at": null})).unwrap_err().to_string();
    assert!(e.contains("`at` must be [x, y]"), "{e}");
    assert_eq!(*s.doc().unwrap().doc, *before);
    assert_eq!(undo_len(&s), undo);
}

/// A blend takes the warp's affine approximation whole, so an image inside it does not stop a
/// distort whose corners an image could not follow. The center of the blend is in front of the warp's
/// horizon.
#[test]
fn distort_of_a_blend_holding_an_image_is_not_refused() {
    let mut s = session();
    let img = placed_image(&mut s);
    let r = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    let out = s.execute("object.blend.make", &json!({"ids": [img.0, r.0]})).unwrap();
    let blend = NodeId(out["id"].as_u64().unwrap());
    let undo = undo_len(&s);
    s.execute("object.distort", &json!({"ids": [blend.0], "corners": [[0, 0], [100, 50], [300, 100], [0, 100]]})).unwrap();
    assert_eq!(undo_len(&s), undo + 1);
    assert!(!s.doc().unwrap().doc.node(img).unwrap().is_distorted_image());
}

/// The box [`warp_about_art`] distorts from. The art of the objects it takes is centered in it.
const WARP_FROM: Rect = Rect::new(0.0, 0.0, 200.0, 80.0);

/// Where the center of [`WARP_FROM`] goes in [`warp_about_art`]: the point where the diagonals of the
/// corners cross.
const WARPED_CENTER: Point = Point::new(3160.0 / 31.0, 1580.0 / 31.0);

/// Distorts `id` in perspective from [`WARP_FROM`].
fn warp_about_art(s: &mut Session, id: NodeId) {
    let r = WARP_FROM;
    let p = json!({"ids": [id.0], "from": [r.x0, r.y0, r.x1, r.y1], "corners": [[0, 0], [200, 20], [180, 90], [10, 80]]});
    s.execute("object.distort", &p).unwrap();
}

/// A session with the symbols "Art" (a rectangle at (200, 300)–(300, 340)), "Nested" (an instance of
/// "Art", moved 1000 pt to the right) and "Empty" (a group without objects).
fn symbol_session() -> Session {
    let mut s = session();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let symbols = [
        ("Art", Node::path(d.alloc_id(), shapes::rectangle(Rect::new(200.0, 300.0, 300.0, 340.0)), Appearance::default_art())),
        ("Nested", symbol_instance(d, "Art", Vec2::new(1000.0, 0.0))),
        ("Empty", Node::group(d.alloc_id(), vec![])),
    ];
    for (name, art) in symbols {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: std::sync::Arc::new(art) });
    }
    s
}

fn symbol_instance(d: &mut vectorcraft_doc::Document, symbol: &str, at: Vec2) -> Node {
    let xf = craft_geom::Affine::translate(at);
    Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: symbol.into(), xf })
}

/// Puts the object `make` builds on top of the first layer.
fn add_node(s: &mut Session, make: impl FnOnce(&mut vectorcraft_doc::Document) -> Node) -> NodeId {
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = d.layers[0].id;
    let n = make(d);
    let id = n.id;
    d.insert(Some(layer), usize::MAX, n).unwrap();
    id
}

/// The box of `id` with its symbol instances measured by their symbols' art.
fn art_bounds(s: &Session, id: NodeId) -> Rect {
    let doc = &s.doc().unwrap().doc;
    doc.node(id).unwrap().geometric_bounds_with(&doc.symbol_boxes()).unwrap()
}

fn stored_node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// A live object takes the warp's affine approximation at the center of the art it draws. A repeat
/// or a blend of symbol instances goes where one of plain paths in the same place goes, in one undo
/// step, and an instance of a missing or empty symbol counts as the 20 pt square that stands for it.
#[test]
fn distort_maps_a_repeat_or_blend_of_instances_about_their_symbols_art() {
    let art = Rect::new(50.0, 20.0, 150.0, 60.0);
    let square = Rect::new(90.0, 30.0, 110.0, 50.0);
    let cases = [
        ("Art", Vec2::new(-150.0, -280.0), art),
        ("Nested", Vec2::new(-1150.0, -280.0), art),
        ("Missing", Vec2::new(100.0, 40.0), square),
        ("Empty", Vec2::new(100.0, 40.0), square),
    ];
    for (symbol, at, drawn) in cases {
        for blend in [false, true] {
            let what = format!("{symbol}, blend: {blend}");
            let mut s = symbol_session();
            let live = [true, false].map(|instances| {
                // A blend's two keys lie 30 pt to each side.
                let offsets: &[f64] = if blend { &[-30.0, 30.0] } else { &[0.0] };
                let mut ids = vec![];
                for dx in offsets {
                    let by = Vec2::new(*dx, 0.0);
                    ids.push(add_node(&mut s, |d| match instances {
                        true => symbol_instance(d, symbol, at + by),
                        false => Node::path(d.alloc_id(), shapes::rectangle(drawn + by), Appearance::default_art()),
                    }));
                }
                let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
                let made = if blend {
                    s.execute("object.blend.make", &json!({ "ids": ids }))
                } else {
                    s.execute("object.repeat.grid", &json!({"ids": ids, "rows": 1, "cols": 1, "hSpacing": 10, "vSpacing": 10}))
                };
                NodeId(made.unwrap()["id"].as_u64().unwrap())
            });
            let flat = live.map(|id| stored_node(&s, id));
            let undo = undo_len(&s);
            for id in live {
                assert!(art_bounds(&s, id).center().distance(WARP_FROM.center()) < 1e-6, "{what}");
                warp_about_art(&mut s, id);
            }
            assert_eq!(undo_len(&s), undo + 2, "{what}: one undo step each");
            let [got, plain] = live.map(|id| art_bounds(&s, id));
            assert!(close(got, plain), "{what}: {got:?}, not {plain:?}");
            assert!(got.center().distance(WARPED_CENTER) < 1e-6, "{what}: {got:?}");
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(live.map(|id| stored_node(&s, id)), flat, "{what}: undone");
        }
    }
}

/// An envelope that draws `content` on `surface`.
fn mesh_envelope(d: &mut vectorcraft_doc::Document, content: Node, surface: Rect) -> Node {
    let corners = [(surface.x0, surface.y0), (surface.x1, surface.y0), (surface.x0, surface.y1), (surface.x1, surface.y1)];
    let kind = vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points: corners.map(Point::from).to_vec(), handles: vec![] };
    let kind = vectorcraft_doc::NodeKind::Envelope {
        content: vec![std::sync::Arc::new(content)],
        kind: Box::new(kind),
        fidelity: 50.0,
        editing: false,
        options: vectorcraft_doc::live::EnvelopeOptions::NEW,
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    Node::new(d.alloc_id(), kind)
}

/// An envelope that draws the art of a symbol instance past its own shape takes the warp's affine
/// approximation at the center of that art, alone, in a group and in a repeat: the art goes where a
/// live object of a plain path in the same place goes. A blend of two envelopes goes where a blend of
/// two paths goes.
#[test]
fn distort_maps_an_envelope_about_the_symbol_art_it_draws() {
    let drawn_box = |s: &Session, id: NodeId| {
        let doc = &s.doc().unwrap().doc;
        doc.node(id).unwrap().drawn_geometric_bounds_with(&doc.symbol_boxes()).unwrap()
    };
    let grid = |s: &mut Session, id: NodeId| {
        let made = s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 1, "cols": 1, "hSpacing": 10, "vSpacing": 10}));
        NodeId(made.unwrap()["id"].as_u64().unwrap())
    };
    // Two of what `add` puts 30 pt to each side, in a blend.
    let blend = |s: &mut Session, add: &dyn Fn(&mut Session, Vec2) -> NodeId| {
        let ids = [-30.0, 30.0].map(|dx| add(s, Vec2::new(dx, 0.0)).0);
        NodeId(s.execute("object.blend.make", &json!({ "ids": ids })).unwrap()["id"].as_u64().unwrap())
    };
    let add_path = |s: &mut Session, by: Vec2| {
        add_node(s, |d| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 20.0, 150.0, 60.0) + by), Appearance::default_art()))
    };
    // The envelope's surface is the 20 pt square of the instance, so the art is drawn unchanged.
    let add_envelope = |s: &mut Session, by: Vec2| {
        add_node(s, |d| {
            let at = Vec2::new(-150.0, -280.0) + by;
            let content = symbol_instance(d, "Art", at);
            mesh_envelope(d, content, Rect::new(-10.0, -10.0, 10.0, 10.0) + at)
        })
    };
    for place in ["alone", "in a group", "in a repeat", "in a blend"] {
        let mut s = symbol_session();
        let [plain, enveloped] = if place == "in a blend" {
            [blend(&mut s, &add_path), blend(&mut s, &add_envelope)]
        } else {
            let path = add_path(&mut s, Vec2::ZERO);
            [grid(&mut s, path), add_envelope(&mut s, Vec2::ZERO)]
        };
        let enveloped = match place {
            "in a group" => {
                let made = s.execute("object.group", &json!({ "ids": [enveloped.0] })).unwrap();
                NodeId(made["id"].as_u64().unwrap())
            }
            "in a repeat" => grid(&mut s, enveloped),
            _ => enveloped,
        };
        assert!(close(drawn_box(&s, enveloped), drawn_box(&s, plain)), "{place}: they start in the same place");
        for id in [plain, enveloped] {
            warp_about_art(&mut s, id);
        }
        let [got, want] = [enveloped, plain].map(|id| drawn_box(&s, id));
        assert!(close(got, want), "{place}: {got:?}, not {want:?}");
        assert!(got.center().distance(WARPED_CENTER) < 1e-6, "{place}: {got:?}");
    }
}

/// An envelope that draws symbol art past the warp's horizon, where the warp has no place for it, or
/// less than 1 pt in front of it is mapped by its own shape, as an envelope of a path with that shape is.
#[test]
fn distort_maps_an_envelope_by_its_shape_when_its_art_is_past_the_horizon() {
    let warps = [
        // The art is drawn at (-2900, -3360) to (-1900, -2960).
        ("past", Vec2::new(100.0, 40.0), -10.0, json!([0, 0, 200, 80]), json!([[0, 0], [200, 20], [180, 90], [10, 80]])),
        // The horizon is at y = 200, and the art is drawn at (52, 199.2) to (53, 199.6).
        ("just in front", Vec2::new(50.0, 196.2), 0.01, json!([0, 0, 100, 100]), json!([[0, 0], [100, 0], [200, 100], [0, 100]])),
    ];
    for (place, at, scale, from, corners) in warps {
        let mut s = symbol_session();
        // The envelope has the shape of the square that stands for the instance.
        let half = 10.0 * f64::abs(scale);
        let surface = Rect::new(-half, -half, half, half) + at;
        let [got, plain] = [true, false].map(|instance| {
            let id = add_node(&mut s, |d| {
                let content = if instance {
                    let xf = craft_geom::Affine::translate(at) * craft_geom::Affine::scale(scale);
                    Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Art".into(), xf })
                } else {
                    Node::path(d.alloc_id(), shapes::rectangle(surface), Appearance::default_art())
                };
                mesh_envelope(d, content, surface)
            });
            s.execute("object.distort", &json!({"ids": [id.0], "from": from, "corners": corners})).unwrap();
            stored_node(&s, id).geometric_bounds().unwrap()
        });
        assert!(close(got, plain), "{place}: {got:?}, not {plain:?}");
    }
}

/// The bounding box of a symbol instance, and that of a group that holds one, turns as the warp
/// turns the center of the instance's art: as the box of a path in the same place does.
#[test]
fn distort_turns_the_box_of_an_instance_with_the_warp_at_its_art() {
    for grouped in [false, true] {
        let mut s = symbol_session();
        let [got, plain] = [true, false].map(|instance| {
            let id = add_node(&mut s, |d| {
                let n = match instance {
                    true => symbol_instance(d, "Art", Vec2::new(-150.0, -280.0)),
                    false => Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 20.0, 150.0, 60.0)), Appearance::default_art()),
                };
                if grouped { Node::group(d.alloc_id(), vec![std::sync::Arc::new(n)]) } else { n }
            });
            warp_about_art(&mut s, id);
            id
        });
        assert!(close(art_bounds(&s, got), art_bounds(&s, plain)), "grouped: {grouped}");
        let [got, plain] = [got, plain].map(|id| stored_node(&s, id).bbox_angle);
        assert!((got - plain).abs() < 1e-6, "grouped: {grouped}: {got}, not {plain}");
        assert!(plain.abs() > 1.0, "the warp turns the box: {plain}");
    }
}

/// The Control bar's Mask clips a distorted image to the shape between its corners.
#[test]
fn mask_on_a_distorted_image_follows_its_corners() {
    let mut s = session();
    let img = placed_image(&mut s);
    let want = [(40.0, 0.0), (60.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    let out = s.execute("object.maskImage", &json!({})).unwrap();
    let path = NodeId(out["path"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    let anchors: Vec<Point> = d.node(path).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect();
    assert_eq!(anchors.len(), 4, "{anchors:?}");
    for (x, y) in want {
        assert!(anchors.iter().any(|a| a.distance(Point::new(x, y)) < 1e-9), "{x},{y} not in {anchors:?}");
    }
    assert!(d.node(img).unwrap().is_distorted_image());
}

/// A Transform effect moves a distorted image's corners with it: expanded, the image stands
/// where the effect drew it.
#[test]
fn a_transform_effect_moves_a_distorted_images_corners() {
    let mut s = session();
    let img = placed_image(&mut s);
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    s.execute("effect.apply", &json!({"ids": [img.0], "effect": "distort.transform", "params": {"moveH": 200}})).unwrap();
    s.execute("select.set", &json!({"ids": [img.0]})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let mut found = vec![];
    for layer in &s.doc().unwrap().doc.layers {
        layer.walk(&mut |n| {
            if let Some(q) = n.image_corners() {
                found.push(q);
            }
        });
    }
    let want = [(240.0, 0.0), (260.0, 0.0), (300.0, 100.0), (200.0, 100.0)];
    // test-lint: allow all-unguarded `image_corners` gives a `[Point; 4]`, never empty
    assert!(found.iter().any(|q| q.iter().zip(want).all(|(p, (x, y))| p.distance(Point::new(x, y)) < 1e-6)), "{found:?}");
}

/// A Transform effect after a Warp effect moves a distorted image's warped pixels once: the art
/// stands where the Warp alone draws it, moved by the Transform.
#[test]
fn a_transform_after_a_warp_moves_a_distorted_image_once() {
    let expanded_bounds = |transform: bool| {
        let mut s = session();
        let img = placed_image(&mut s);
        s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
        s.execute("effect.apply", &json!({"ids": [img.0], "effect": "warp.bulge", "params": {"bend": 50}})).unwrap();
        if transform {
            s.execute("effect.apply", &json!({"ids": [img.0], "effect": "distort.transform", "params": {"moveH": 200}})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [img.0]})).unwrap();
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        let mut images = None;
        for layer in &s.doc().unwrap().doc.layers {
            layer.walk(&mut |n| {
                if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
                    let r = im.xf.transform_rect_bbox(craft_geom::Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)));
                    images = Some(images.map_or(r, |b: craft_geom::Rect| b.union(r)));
                }
            });
        }
        images.expect("the warped pieces")
    };
    let (alone, moved) = (expanded_bounds(false), expanded_bounds(true));
    assert!((moved.x0 - alone.x0 - 200.0).abs() < 1e-6 && (moved.x1 - alone.x1 - 200.0).abs() < 1e-6, "{alone:?} {moved:?}");
    assert!((moved.y0 - alone.y0).abs() < 1e-6 && (moved.y1 - alone.y1).abs() < 1e-6, "{alone:?} {moved:?}");
}

/// A distorted image is saved with its corners and reads back the same.
#[test]
fn a_distorted_image_saves_and_reads_back() {
    let mut s = session();
    let img = placed_image(&mut s);
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    let doc = &s.doc().unwrap().doc;
    let bytes = vectorcraft_format::save(doc, false);
    let back = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(back.node(img).unwrap().image_corners(), doc.node(img).unwrap().image_corners());
    assert!(back.node(img).unwrap().is_distorted_image());
    assert!(String::from_utf8_lossy(&bytes).contains("image_quad"));
    // An image without a distortion is saved without the field, and opens as it was.
    let mut plain = session();
    let img = placed_image(&mut plain);
    let doc = &plain.doc().unwrap().doc;
    let bytes = vectorcraft_format::save(doc, false);
    assert!(!String::from_utf8_lossy(&bytes).contains("image_quad"));
    let back = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(back.node(img), doc.node(img));
    // Corners in a file that fold the image over leave it placed by its transform.
    let mut bad = (**doc).clone();
    bad.node_mut(img).unwrap().extras_mut().image_quad =
        Some(Box::new([(0.0, 0.0), (100.0, 0.0), (0.0, 100.0), (100.0, 100.0)].map(|(x, y)| Point::new(x, y))));
    let back = vectorcraft_format::load(&vectorcraft_format::save(&bad, false)).unwrap();
    assert!(!back.node(img).unwrap().is_distorted_image());
    assert_corners(back.node(img).unwrap().image_corners().unwrap(), [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
}

/// A distort whose corners cross the warp's horizon at the image is refused with that reason, and
/// a distort that leaves a distorted image where it is records nothing.
#[test]
fn distort_names_the_horizon_and_an_unchanged_distort_of_a_distorted_image_records_nothing() {
    let mut s = session();
    let img = placed_image(&mut s);
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    // The box (0, 0)-(10, 10) widens toward its bottom so fast that the warp's horizon lies at
    // y = 15, inside the image.
    let e = s.execute("object.distort", &json!({"from": [0, 0, 10, 10], "corners": [[0, 0], [10, 0], [20, 10], [-10, 10]]})).unwrap_err().to_string();
    assert!(e.contains("horizon"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_len(&s), undo);
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let b = bounds(&s, img);
    let at = [[b.x0, b.y0], [b.x1, b.y0], [b.x1, b.y1], [b.x0, b.y1]];
    s.execute("object.distort", &json!({ "from": [b.x0, b.y0, b.x1, b.y1], "corners": at })).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_len(&s), undo);
}

/// A type object or (`symbol`) a symbol instance made of a 100 × 60 rectangle, selected alone.
fn type_or_instance(s: &mut Session, symbol: bool) -> NodeId {
    let r = if symbol {
        rect(s, 20.0, 30.0, 100.0, 60.0);
        s.execute("symbol.new", &json!({"name": "Box"})).unwrap()
    } else {
        s.execute("text.create", &json!({"x": 20, "y": 80, "text": "Distort", "size": 40})).unwrap()
    };
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    id
}

/// Where the corners of `id`'s box are drawn (top left, top right, bottom right, bottom left).
fn drawn_corners(s: &Session, id: NodeId) -> [Point; 4] {
    let doc = &s.doc().unwrap().doc;
    doc.node(id).unwrap().drawn_corners(&doc.symbol_boxes()).unwrap()
}

fn assert_near_corners(got: [Point; 4], want: [Point; 4]) {
    for (g, w) in got.iter().zip(want) {
        assert!(g.distance(w) < 1e-6, "{got:?} against {want:?}");
    }
}

/// Perspective Distort and Free Distort put the corners of a type object's box and of a symbol
/// instance's box exactly on the handles, in one undo step: the object stays type or an instance,
/// drawn through the warp, it is bounded by those corners, a move takes them along, and undo gives
/// back the flat object.
#[test]
fn distort_puts_the_corners_of_type_and_symbol_instances_on_the_handles() {
    // Perspective Distort, then Free Distort, as fractions of the box.
    let quads = [[(0.4, 0.0), (0.6, 0.0), (1.0, 1.0), (0.0, 1.0)], [(0.1, 0.05), (0.9, 0.0), (1.2, 1.1), (0.0, 1.0)]];
    for symbol in [false, true] {
        for quad in quads {
            let mut s = session();
            let id = type_or_instance(&mut s, symbol);
            let b = bounds(&s, id);
            let flat = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(|(x, y)| Point::new(x, y));
            assert_near_corners(drawn_corners(&s, id), flat);
            let want = quad.map(|(u, v)| Point::new(b.x0 + u * b.width(), b.y0 + v * b.height()));
            let undo = undo_len(&s);
            s.execute("object.distort", &json!({ "corners": want.map(|p| [p.x, p.y]) })).unwrap();
            assert_eq!(undo_len(&s), undo + 1);
            assert_near_corners(drawn_corners(&s, id), want);
            let n = s.doc().unwrap().doc.node(id).unwrap().clone();
            assert!(matches!(n.kind, vectorcraft_doc::NodeKind::Text(_) | vectorcraft_doc::NodeKind::SymbolInstance { .. }), "{:?}", n.kind);
            assert!(n.projection().is_some());
            let got = bounds(&s, id);
            let (xs, ys) = (want.map(|p| p.x), want.map(|p| p.y));
            let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
            assert!(
                near(got.x0, xs.iter().copied().fold(f64::MAX, f64::min)) && near(got.x1, xs.iter().copied().fold(f64::MIN, f64::max)),
                "{got:?}"
            );
            assert!(
                near(got.y0, ys.iter().copied().fold(f64::MAX, f64::min)) && near(got.y1, ys.iter().copied().fold(f64::MIN, f64::max)),
                "{got:?}"
            );
            s.execute("object.move", &json!({"dx": 10, "dy": 20})).unwrap();
            assert_near_corners(drawn_corners(&s, id), want.map(|p| p + Vec2::new(10.0, 20.0)));
            // Distorted type opens flat in Edit Text.
            assert_eq!(s.execute("perspective.editText", &json!({"id": id.0})).is_ok(), !symbol);
            if !symbol {
                assert!(s.doc().unwrap().doc.node(id).unwrap().projection().is_none());
                s.execute("object.exitIsolation", &json!({})).unwrap();
                assert_near_corners(drawn_corners(&s, id), want.map(|p| p + Vec2::new(10.0, 20.0)));
            }
            s.execute("edit.undo", &json!({})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            if !symbol {
                s.execute("edit.undo", &json!({})).unwrap();
            }
            assert!(s.doc().unwrap().doc.node(id).unwrap().projection().is_none());
            assert_near_corners(drawn_corners(&s, id), flat);
        }
    }
}

/// Distorted together with paths, the corners of a type object's box and of a symbol instance's
/// box follow the same warp as the anchors of a path drawn on that box.
#[test]
fn distort_moves_type_and_symbol_instances_with_a_path_as_one() {
    for symbol in [false, true] {
        let mut s = session();
        let id = type_or_instance(&mut s, symbol);
        let b = bounds(&s, id);
        // A path on the object's box, and one beside it so that the box is not the selection's.
        let frame = rect(&mut s, b.x0, b.y0, b.width(), b.height());
        let side = rect(&mut s, b.x1 + 50.0, b.y0 - 40.0, 80.0, 80.0);
        s.execute("select.set", &json!({"ids": [id.0, frame.0, side.0]})).unwrap();
        let all = s.doc().unwrap().doc.bounds_of(&[id, frame, side], false).unwrap();
        let corners = [[all.x0 + 30.0, all.y0], [all.x1 - 10.0, all.y0 + 20.0], [all.x1 + 40.0, all.y1], [all.x0, all.y1 - 5.0]];
        s.execute("object.distort", &json!({ "corners": corners })).unwrap();
        let anchors = match &s.doc().unwrap().doc.node(frame).unwrap().kind {
            vectorcraft_doc::NodeKind::Path { path, .. } => path.subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>(),
            k => panic!("not a path: {k:?}"),
        };
        let got = drawn_corners(&s, id);
        // The rectangle's first anchor may be any of its corners: each drawn corner is one of them.
        for c in got {
            assert!(anchors.iter().any(|p| p.distance(c) < 1e-6), "{got:?} against {anchors:?}");
        }
    }
}

/// Turned type distorted together with a path drawn on its own box, turned with it, keeps its corners on
/// the anchors of that path and has the bounds of that path.
#[test]
fn distort_moves_turned_type_with_a_path_on_its_own_box() {
    let mut s = session();
    let id = type_or_instance(&mut s, false);
    let b = bounds(&s, id);
    let frame = rect(&mut s, b.x0, b.y0, b.width(), b.height());
    s.execute("select.set", &json!({"ids": [id.0, frame.0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let b = bounds(&s, id);
    let side = rect(&mut s, b.x1 + 50.0, b.y0 - 40.0, 80.0, 80.0);
    s.execute("select.set", &json!({"ids": [id.0, frame.0, side.0]})).unwrap();
    let all = s.doc().unwrap().doc.bounds_of(&[id, frame, side], false).unwrap();
    let corners = [[all.x0 + 30.0, all.y0], [all.x1 - 10.0, all.y0 + 20.0], [all.x1 + 40.0, all.y1], [all.x0, all.y1 - 5.0]];
    s.execute("object.distort", &json!({ "corners": corners })).unwrap();
    let anchors = match &s.doc().unwrap().doc.node(frame).unwrap().kind {
        vectorcraft_doc::NodeKind::Path { path, .. } => path.subpaths[0].anchors.iter().map(|a| a.p).collect::<Vec<_>>(),
        k => panic!("not a path: {k:?}"),
    };
    let got = drawn_corners(&s, id);
    for c in got {
        assert!(anchors.iter().any(|p| p.distance(c) < 1e-6), "{got:?} against {anchors:?}");
    }
    let (got, want) = (bounds(&s, id), bounds(&s, frame));
    for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
        assert!((a - b).abs() < 1e-6, "{got:?} against {want:?}");
    }
}

/// Corners that would carry a type object's or a symbol instance's box past the warp's horizon,
/// or fold it over, are refused, and nothing changes.
#[test]
fn distort_refuses_corners_type_and_symbol_instances_cannot_follow() {
    for symbol in [false, true] {
        let mut s = session();
        let id = type_or_instance(&mut s, symbol);
        let noun = if symbol { "symbol instance" } else { "type object" };
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        // The box (0, 0)-(10, 10) widens toward its bottom so fast that the warp's horizon lies at
        // y = 15, across the object.
        let e =
            s.execute("object.distort", &json!({"from": [0, 0, 10, 10], "corners": [[0, 0], [10, 0], [20, 10], [-10, 10]]})).unwrap_err().to_string();
        assert!(e.contains(&format!("{noun} {}", id.0)) && e.contains("horizon"), "{e}");
        let b = bounds(&s, id);
        let folded = [[b.x0, b.y0], [b.x1, b.y1], [b.x1, b.y0], [b.x0, b.y1]];
        let e = s.execute("object.distort", &json!({ "corners": folded })).unwrap_err().to_string();
        assert!(e.contains(&format!("{noun} {}", id.0)) && e.contains("convex"), "{e}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_len(&s), undo);
        // Near the edge of the canvas (3.9e6), the corners still reach the handles.
        let far_id = if symbol {
            rect(&mut s, 20.0, 3_900_030.0, 100.0, 60.0);
            NodeId(s.execute("symbol.new", &json!({"name": "FarBox"})).unwrap()["id"].as_u64().unwrap())
        } else {
            NodeId(s.execute("text.create", &json!({"x": 20, "y": 3_900_080, "text": "Distort", "size": 40})).unwrap()["id"].as_u64().unwrap())
        };
        s.execute("select.set", &json!({"ids": [far_id.0]})).unwrap();
        let b = bounds(&s, far_id);
        let want = [(0.4, 0.0), (0.6, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(u, v)| Point::new(b.x0 + u * b.width(), b.y0 + v * b.height()));
        s.execute("object.distort", &json!({ "corners": want.map(|p| [p.x, p.y]) })).unwrap();
        let got = drawn_corners(&s, far_id);
        assert_eq!(got.len(), 4, "{got:?}");
        assert!(got.iter().zip(want).all(|(g, w)| g.distance(w) < 1e-3), "{got:?} against {want:?}");
    }
}

/// A repeat moves as a whole about its center. A distort whose horizon that center is past is refused,
/// and nothing changes. One close in front of the horizon moves by the warp's own slope at its center.
#[test]
fn distort_refuses_a_repeat_whose_center_is_past_the_horizon() {
    let mut s = session();
    // The box (0, 0)-(100, 100) widens toward its bottom, with the warp's horizon at y = 200. The warp
    // takes (50, y) to (50, 100 y / (200 - y)).
    let p = |ids: &[u64]| json!({"ids": ids, "from": [0, 0, 100, 100], "corners": [[0, 0], [100, 0], [150, 100], [-50, 100]]});
    let grid = |s: &mut Session, y: f64| {
        let source = rect(s, 49.9, y - 0.1, 0.2, 0.2);
        let made = s.execute("object.repeat.grid", &json!({"ids": [source.0], "rows": 1, "cols": 1, "hSpacing": 10, "vSpacing": 10}));
        NodeId(made.unwrap()["id"].as_u64().unwrap())
    };
    let past = grid(&mut s, 250.0);
    let near = grid(&mut s, 199.5);
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    // The second list has an object in front of the horizon first, which goes back.
    for ids in [&[past.0][..], &[near.0, past.0]] {
        let e = s.execute("object.distort", &p(ids)).unwrap_err().to_string();
        assert!(e.contains(&format!("object {}", past.0)) && e.contains("horizon"), "{e}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_len(&s), undo);
    }
    s.execute("object.distort", &p(&[near.0])).unwrap();
    // The slope of 100 y / (200 - y) is 20000 / (200 - y)², which is 80000 at y = 199.5.
    let b = stored_node(&s, near).geometric_bounds().unwrap();
    assert!((b.center().y - 39900.0).abs() < 1e-3 && (b.height() - 16000.0).abs() < 1e-3, "{b:?}");
}

/// Projective distort refuses type being edited flat without changing the document or history;
/// the same warp works after Edit Text ends.
#[test]
fn distort_refuses_type_being_edited_flat() {
    let mut s = session();
    let id = type_or_instance(&mut s, false);
    let b = bounds(&s, id);
    let corners = [(0.2, 0.0), (0.8, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(u, v)| [b.x0 + u * b.width(), b.y0 + v * b.height()]);
    let p = json!({"ids": [id.0], "from": [b.x0, b.y0, b.x1, b.y1], "corners": corners});
    s.execute("object.distort", &p).unwrap();
    s.execute("perspective.editText", &json!({"id": id.0})).unwrap();
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let e = s.execute("object.distort", &p).unwrap_err().to_string();
    assert!(e.contains("object.distort") && e.contains(&format!("type object {}", id.0)) && e.contains("being edited flat in Edit Text"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_len(&s), undo);
    s.execute("object.exitIsolation", &json!({})).unwrap();
    let before = drawn_corners(&s, id);
    let undo = undo_len(&s);
    s.execute("object.distort", &p).unwrap();
    assert_ne!(drawn_corners(&s, id), before);
    assert_eq!(undo_len(&s), undo + 1);
}

/// An unplaced gradient in a fill of its own, added to a type object or a symbol instance that a
/// distort already put in perspective, is fixed to the object's flat box by the next distort or
/// turn: its art is drawn flat and then projected, so the gradient is placed where the art is.
#[test]
fn distort_and_turn_pin_the_gradient_of_type_and_symbol_instances_in_perspective_to_their_flat_box() {
    let fill_geom = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        Paint::Gradient(g) => g.geom,
        p => panic!("expected a gradient fill, got {p:?}"),
    };
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    for symbol in [false, true] {
        for turn in [false, true] {
            let mut s = session();
            let id = type_or_instance(&mut s, symbol);
            let b = bounds(&s, id);
            let quad = [(0.1, 0.05), (0.9, 0.0), (1.2, 1.1), (0.0, 1.0)].map(|(u, v)| [b.x0 + u * b.width(), b.y0 + v * b.height()]);
            s.execute("object.distort", &json!({ "corners": quad })).unwrap();
            s.execute("appearance.addFill", &json!({})).unwrap();
            s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
            assert!(fill_geom(&s, id).is_none(), "the new gradient is unplaced");
            let mut flat = s.doc().unwrap().doc.node(id).unwrap().clone();
            flat.extras_mut().perspective = None;
            let flat = flat.geometric_bounds().unwrap();
            assert!((bounds(&s, id).width() - flat.width()).abs() > 1.0, "the drawn box is not the flat one");
            if turn {
                s.execute("object.rotate", &json!({"angle": 90})).unwrap();
                let g = fill_geom(&s, id).expect("placed by the turn");
                assert!((g.length() - flat.width()).abs() < 1e-6, "{g:?} against the flat box {flat:?}");
            } else {
                let b = bounds(&s, id);
                let quad = [(0.0, 0.0), (1.0, 0.1), (0.9, 1.0), (0.1, 0.9)].map(|(u, v)| [b.x0 + u * b.width(), b.y0 + v * b.height()]);
                s.execute("object.distort", &json!({ "corners": quad })).unwrap();
                let g = fill_geom(&s, id).expect("placed by the distort");
                let want = vectorcraft_color::GradientGeom::fit(vectorcraft_color::GradientKind::Linear, flat, 0.0);
                assert!(g.start.distance(want.start) < 1e-6 && g.end.distance(want.end) < 1e-6, "{g:?} against {want:?}");
            }
        }
    }
}

/// Image info gives a distorted image's resolution at its middle, not the resolution it had
/// before the distort.
#[test]
fn image_info_measures_a_distorted_image_at_its_middle() {
    let mut s = session();
    placed_image(&mut s);
    // 2 pixels across 100 pt: 1.44 ppi.
    let ppi = |s: &mut Session| {
        let out = s.execute("image.info", &json!({})).unwrap();
        [out["ppi"][0].as_f64().unwrap(), out["ppi"][1].as_f64().unwrap()]
    };
    assert!((ppi(&mut s)[0] - 1.44).abs() < 1e-9);
    // The top squeezed to half the width: the middle of the pixels spans less than 100 pt across,
    // so the resolution across there is higher.
    s.execute("object.distort", &json!({ "corners": [[25, 0], [75, 0], [100, 100], [0, 100]] })).unwrap();
    let [x, _] = ppi(&mut s);
    assert!(x > 1.44 * 1.1, "{x}");
}

/// Rasterize draws a distorted image's pixels between its corners, and the image it makes is a
/// plain one.
#[test]
fn rasterize_draws_a_distorted_image_between_its_corners() {
    let mut s = session();
    let img = placed_image(&mut s);
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    s.edit("Pixels", |d, _| {
        d.images.insert("pic".into(), vectorcraft_doc::ImageBlob::png(png.into_inner()));
        Ok(())
    })
    .unwrap();
    s.execute("object.distort", &json!({ "corners": [[40, 0], [60, 0], [100, 100], [0, 100]] })).unwrap();
    s.execute("select.set", &json!({ "ids": [img.0] })).unwrap();
    let out = s.execute("object.rasterize", &json!({ "ppi": 72, "background": "transparent", "addAround": 0 })).unwrap();
    let d = &s.doc().unwrap().doc;
    let id = NodeId(out["id"].as_u64().unwrap());
    let n = d.node(id).unwrap();
    assert!(!n.is_distorted_image());
    let vectorcraft_doc::NodeKind::Image(im) = &n.kind else { panic!("an image") };
    // The raster covers the corners' bounds.
    let b = n.geometric_bounds().unwrap();
    assert!([b.x0, b.y0, b.x1 - 100.0, b.y1 - 100.0].iter().all(|v| v.abs() <= 1.0), "{b:?}");
    let px = craft_image_codecs::decode(&d.images[&im.key].bytes).unwrap();
    let (w, h) = px.dimensions();
    let rgba = px.to_rgba8();
    let alpha = |x: f64, y: f64| {
        let p = im.xf.inverse() * Point::new(x, y);
        assert!(p.x >= 0.0 && p.y >= 0.0 && p.x < f64::from(w) && p.y < f64::from(h), "({x}, {y}) is outside the raster: {p:?}");
        let (i, j) = (p.x as u32, p.y as u32);
        rgba[((j * w + i) * 4 + 3) as usize]
    };
    assert_eq!(alpha(50.0, 90.0), 255, "inside the corners");
    assert_eq!(alpha(10.0, 10.0), 0, "inside the old rectangle, outside the corners");
}

/// A Free Transform drag in Free Distort mode on an image puts the dragged corner where the drag
/// ends, in one undo step, also when a position on the way would have folded the image.
#[test]
fn free_transform_distort_drag_on_an_image_is_one_undo_step() {
    let mut s = session();
    let img = placed_image(&mut s);
    let undo = undo_len(&s);
    let v = ViewInfo::default();
    s.select_tool("freeTransform", v).unwrap();
    s.set_tool_option("mode", &json!("distort"));
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    // Past the top left corner: the image would fold over.
    s.pointer(&PointerEvent::new(PointerKind::Drag, -50.0, -50.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 130.0, 120.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 130.0, 120.0), v).unwrap();
    assert_corners(corners(&s, img), [(0.0, 0.0), (100.0, 0.0), (130.0, 120.0), (0.0, 100.0)]);
    assert!(s.doc().unwrap().doc.node(img).unwrap().is_distorted_image());
    assert_eq!(undo_len(&s), undo + 1);
}

#[test]
fn free_transform_distort_mode_via_pointer() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let v = ViewInfo::default();
    s.select_tool("freeTransform", v).unwrap();
    s.set_tool_option("mode", &json!("distort"));
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 260.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 250.0, 260.0), v).unwrap();
    let d = &s.doc().unwrap().doc;
    let pts: Vec<Point> = d.node(a).unwrap().path_data().unwrap().anchors().map(|(_, _, an)| an.p).collect();
    assert!(pts.iter().any(|p| p.distance(Point::new(250.0, 260.0)) < 1e-6), "{pts:?}");
    assert!(pts.iter().any(|p| p.distance(Point::new(100.0, 100.0)) < 1e-6));
    assert_eq!(s.journal.last().map(|j| j.0.as_str()), Some("object.distort"));
}

/// With Constrain on, a Free Distort corner keeps to the diagonal through the opposite corner, in
/// one undo step that undoes and redoes whole.
#[test]
fn free_transform_constrained_distort_keeps_the_corner_on_its_diagonal() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    let v = ViewInfo::default();
    s.select_tool("freeTransform", v).unwrap();
    s.set_tool_option("mode", &json!("distort"));
    s.set_tool_option("constrain", &json!(true));
    let before = undo_len(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 320.0, 230.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 340.0, 260.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 340.0, 260.0), v).unwrap();
    let pts = |s: &Session| -> Vec<Point> { s.doc().unwrap().doc.node(a).unwrap().path_data().unwrap().anchors().map(|(_, _, an)| an.p).collect() };
    let has_all = |pts: &[Point], want: [(f64, f64); 4]| want.iter().all(|&(x, y)| pts.iter().any(|q| q.distance(Point::new(x, y)) < 1e-6));
    // (40, 60) along the diagonal (200, 100) is 0.28 of it, (56, 28).
    let distorted = [(100.0, 100.0), (300.0, 100.0), (356.0, 228.0), (100.0, 200.0)];
    let original = [(100.0, 100.0), (300.0, 100.0), (300.0, 200.0), (100.0, 200.0)];
    assert!(has_all(&pts(&s), distorted), "{:?}", pts(&s));
    assert_eq!(undo_len(&s), before + 1);
    assert_eq!(s.journal.last().map(|j| j.0.as_str()), Some("object.distort"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(has_all(&pts(&s), original), "{:?}", pts(&s));
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(has_all(&pts(&s), distorted), "{:?}", pts(&s));
}

#[test]
fn free_transform_cmd_held_once_a_corner_drag_started_distorts_in_one_step() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let v = ViewInfo::default();
    s.select_tool("freeTransform", v).unwrap();
    let before = undo_len(&s);
    let cmd = Mods { cmd: true, ..Default::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 210.0, 210.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 260.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 250.0, 260.0).with_mods(cmd), v).unwrap();
    let d = &s.doc().unwrap().doc;
    let pts: Vec<Point> = d.node(a).unwrap().path_data().unwrap().anchors().map(|(_, _, an)| an.p).collect();
    for p in [Point::new(250.0, 260.0), Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(100.0, 200.0)] {
        assert!(pts.iter().any(|q| q.distance(p) < 1e-6), "{p:?} not in {pts:?}");
    }
    assert_eq!(undo_len(&s), before + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Distort"));
}

#[test]
fn free_transform_side_handle_scales() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    gesture(&mut s, "freeTransform", &[(200.0, 150.0), (250.0, 150.0), (300.0, 150.0), (300.0, 150.0)], Mods::default());
    assert!(close(bounds(&s, a), Rect::new(100.0, 100.0, 300.0, 200.0)));
}

#[test]
fn eyedropper_copies_appearance_to_selection_and_defaults() {
    let mut s = session();
    let src = rect(&mut s, 300.0, 300.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    s.execute("object.setProps", &json!({"opacity": 50})).unwrap();
    let dst = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.default", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [dst.0]})).unwrap();
    gesture(&mut s, "eyedropper", &[(325.0, 325.0), (325.0, 325.0)], Mods::default());
    let d = &s.doc().unwrap().doc;
    let n = d.node(dst).unwrap();
    assert_eq!(n.appearance.fill_paint(), Paint::solid(Color::from_hex("#ff0000").unwrap()));
    assert_eq!(n.appearance.stroke_width(), 4.0);
    assert!((n.opacity - 0.5).abs() < 1e-6);
    assert_eq!(s.paint.fill, Paint::solid(Color::from_hex("#ff0000").unwrap()));
    assert_eq!(s.paint.stroke_width, 4.0);
    let _ = src;
}

#[test]
fn eyedropper_shift_samples_color_into_active_proxy() {
    let mut s = session();
    rect(&mut s, 300.0, 300.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let dst = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.default", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [dst.0]})).unwrap();
    s.execute("paint.toggleActive", &json!({})).unwrap(); // stroke active
    gesture(&mut s, "eyedropper", &[(325.0, 325.0), (325.0, 325.0)], Mods { shift: true, ..Default::default() });
    let n = s.doc().unwrap().doc.node(dst).unwrap().clone();
    assert_eq!(n.appearance.stroke_paint(), Paint::solid(Color::from_hex("#00ff00").unwrap()));
    assert_eq!(n.appearance.fill_paint(), Paint::solid(Color::WHITE));
}

#[test]
fn gradient_tool_sets_vector_on_solid_fill() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    gesture(&mut s, "gradient", &[(100.0, 150.0), (150.0, 150.0), (200.0, 100.0), (200.0, 100.0)], Mods::default());
    let n = s.doc().unwrap().doc.node(a).unwrap().clone();
    let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("expected gradient") };
    let geom = g.geom.unwrap();
    assert_eq!(geom.start, Point::new(100.0, 150.0));
    assert_eq!(geom.end, Point::new(200.0, 100.0));
    assert_eq!(undo_len(&s), 2);
    // Changing an existing gradient keeps its stops.
    s.execute("paint.setGradientGeom", &json!({"start": [0, 0], "end": [10, 0]})).unwrap();
    let Paint::Gradient(g2) = s.doc().unwrap().doc.node(a).unwrap().appearance.fill_paint() else { panic!() };
    assert_eq!(g2.gradient, g.gradient);
    assert!(s.execute("paint.setGradientGeom", &json!({"start": [0, 0]})).is_err());
}

#[test]
fn artboard_tool_moves_with_art_creates_and_deletes() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let outside = rect(&mut s, 900.0, 100.0, 50.0, 50.0);
    s.execute("select.none", &json!({})).unwrap();
    gesture(&mut s, "artboard", &[(400.0, 300.0), (420.0, 310.0), (450.0, 330.0), (450.0, 330.0)], Mods::default());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.artboards[0].rect, Rect::new(50.0, 30.0, 850.0, 630.0));
    assert!(close(bounds(&s, a), Rect::new(150.0, 130.0, 200.0, 180.0)));
    assert!(close(bounds(&s, outside), Rect::new(900.0, 100.0, 950.0, 150.0)));
    // Draw a new artboard on the pasteboard.
    gesture(&mut s, "artboard", &[(1000.0, 0.0), (1100.0, 50.0), (1200.0, 100.0), (1200.0, 100.0)], Mods::default());
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 2);
    assert_eq!(s.tool_options()["active"], 1);
    assert_eq!(s.doc().unwrap().doc.artboards[1].rect, Rect::new(1000.0, 0.0, 1200.0, 100.0));
    // Delete it: the tool takes the key ahead of the Clear shortcut (the UI only hands Delete to a
    // tool that claims it).
    assert!(s.tool_claims_key(ToolKey::Delete, ViewInfo::default()));
    s.tool_key(ToolKey::Delete, Mods::default(), ViewInfo::default()).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
    // The last artboard can't be deleted, but neither key may fall through to Clear.
    for key in [ToolKey::Delete, ToolKey::Backspace] {
        assert!(s.tool_claims_key(key, ViewInfo::default()));
        s.tool_key(key, Mods::default(), ViewInfo::default()).unwrap();
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
    }
}

#[test]
fn artboard_drag_keeps_a_flush_background_with_roundoff_and_multiple_texts() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let (x, y) = (-35.23064566724116, -107.85371637852609);
    s.execute("artboard.setProps", &json!({"index": 0, "x": x, "y": y})).unwrap();
    // The background's top is 2.84e-14 pt above the artboard's top.
    let background = rect(&mut s, x, -107.85371637852612, 600.0, 400.0);
    let mut ids = vec![background];
    for i in 0..3 {
        let text = s.execute("text.create", &json!({"x": x + 100.0, "y": y + 80.0 + f64::from(i) * 60.0, "text": "Test", "size": 12})).unwrap();
        ids.push(NodeId(text["id"].as_u64().unwrap()));
    }
    s.execute("select.none", &json!({})).unwrap();
    let before: Vec<Rect> = ids.iter().map(|id| bounds(&s, *id)).collect();
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let history = undo_len(&s);
    gesture(&mut s, "artboard", &[(x + 300.0, y + 200.0), (x + 400.0, y + 240.0), (x + 400.0, y + 240.0)], Mods::default());
    let moved_board = s.doc().unwrap().doc.artboards[0].rect;
    let delta = moved_board.origin() - board.origin();
    assert!(delta.hypot() > 1.0, "the artboard actually moved");
    for (id, was) in ids.iter().zip(&before) {
        assert!(close(bounds(&s, *id), *was + delta), "{id:?} must move with the artboard");
    }
    assert_eq!(undo_len(&s), history + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect, board);
    for (id, was) in ids.iter().zip(&before) {
        assert!(close(bounds(&s, *id), *was), "Undo restores {id:?}");
    }
    s.execute("edit.redo", &json!({})).unwrap();
    for (id, was) in ids.iter().zip(&before) {
        assert!(close(bounds(&s, *id), *was + delta), "Redo moves {id:?}");
    }
}

#[test]
fn artboard_resize_via_handle_and_move_command() {
    let mut s = session();
    gesture(&mut s, "artboard", &[(800.0, 300.0), (850.0, 300.0), (900.0, 300.0), (900.0, 300.0)], Mods::default());
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect, Rect::new(0.0, 0.0, 900.0, 600.0));
    s.execute("artboard.move", &json!({"index": 0, "dx": -10, "dy": 5})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect, Rect::new(-10.0, 5.0, 890.0, 605.0));
    assert!(s.execute("artboard.move", &json!({"index": 7, "dx": 1})).is_err());
}

/// Alt-dragging an artboard with the Artboard tool leaves it and its art in place and moves
/// copies of both.
#[test]
fn artboard_alt_drag_duplicates_it_with_its_art() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("select.none", &json!({})).unwrap();
    let alt = Mods { alt: true, ..Mods::default() };
    gesture(&mut s, "artboard", &[(400.0, 300.0), (600.0, 300.0), (1300.0, 300.0), (1300.0, 300.0)], alt);
    let st = s.doc().unwrap();
    let d = &st.doc;
    assert_eq!(d.artboards.len(), 2);
    assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 800.0, 600.0), "the original stays");
    assert_eq!((d.artboards[1].rect, d.artboards[1].name.as_str()), (Rect::new(900.0, 0.0, 1700.0, 600.0), "Artboard 1 copy"));
    assert_ne!(d.artboards[1].id, d.artboards[0].id);
    let kids = d.layers[0].children().unwrap();
    assert_eq!(kids.len(), 2, "the rectangle and its copy");
    assert_eq!(d.node(r).unwrap().geometric_bounds().unwrap().x0, 100.0);
    let copy = kids.iter().find(|n| n.id != r).unwrap();
    assert_eq!(copy.geometric_bounds().unwrap().x0, 1000.0);
    assert_eq!(st.history.undo.last().unwrap().label, "Duplicate Artboard");
    // One undo takes the copies away.
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.artboards.len(), d.layers[0].children().unwrap().len()), (1, 1));
}

/// `artboard.move` with `copy` reports the copies it moved, and copies only the artboard when Move/Copy
/// Artwork with Artboard is off.
#[test]
fn artboard_move_copy_reports_the_copies_and_follows_move_art() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let out = s.execute("artboard.move", &json!({"index": 0, "dx": 900, "dy": 0, "copy": true, "moveArt": true})).unwrap();
    assert_eq!(out["index"], 1);
    let copies: Vec<NodeId> = out["moved"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    assert_eq!(copies.len(), 1);
    assert_ne!(copies[0], r);
    assert_eq!(s.doc().unwrap().doc.node(copies[0]).unwrap().geometric_bounds().unwrap().x0, 1000.0);
    let out = s.execute("artboard.move", &json!({"index": 0, "dx": 0, "dy": 900, "copy": true})).unwrap();
    assert_eq!(out["moved"], json!([]));
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.artboards.len(), d.layers[0].children().unwrap().len()), (3, 2), "an artboard alone");
    assert_eq!(d.artboards[2].name, "Artboard 1 copy 2", "a name of its own");
    let ids: std::collections::HashSet<u32> = d.artboards.iter().map(|a| a.id).collect();
    assert_eq!(ids.len(), 3, "every artboard has an id of its own");
}

/// Move Artwork with Artboard takes the art partly on the artboard, as an Alt-drag copy does
/// (#1295): an overhanging background moves, art the other artboard owns stays, in one undo step.
#[test]
fn artboard_move_takes_art_partly_on_the_artboard() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 900, "y": 0, "width": 200, "height": 200})).unwrap();
    let background = rect(&mut s, -10.0, -10.0, 820.0, 620.0);
    // 20 pt on artboard 1 and 100 pt on artboard 2, its center on neither.
    let span = rect(&mut s, 780.0, 50.0, 220.0, 20.0);
    let before = s.doc().unwrap().doc.clone();
    let out = s.execute("artboard.move", &json!({"index": 0, "dx": 0, "dy": 1000, "moveArt": true})).unwrap();
    assert_eq!(out["moved"], json!([background.0]));
    assert_eq!(bounds(&s, background), Rect::new(-10.0, 990.0, 810.0, 1610.0));
    assert_eq!(bounds(&s, span), Rect::new(780.0, 50.0, 1000.0, 70.0), "artboard 2 owns it");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *before, "one undo step");
    let out = s.execute("artboard.move", &json!({"index": 1, "dx": 0, "dy": 1000, "moveArt": true})).unwrap();
    assert_eq!(out["moved"], json!([span.0]), "the background stays with artboard 1");
}

fn stroke_width(s: &Session, id: NodeId) -> f64 {
    s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().width
}

fn guide_positions(s: &Session) -> Vec<f64> {
    s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.pos).collect()
}

/// Scale Artwork with Artboard (#602): `artboard.setProps {scaleArt}` takes the art on the artboard
/// (partly on it too, as Move Artboard takes it, #1295) and its guides from the old rectangle onto
/// the new one, each side by its own ratio, in one undo step; art off it and canvas guides stay.
#[test]
fn artboard_set_props_scales_the_art_and_guides_with_the_artboard() {
    let mut s = session();
    let inside = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    let partly = rect(&mut s, 700.0, 500.0, 200.0, 200.0);
    let outside = rect(&mut s, 900.0, 100.0, 50.0, 50.0);
    for (vertical, pos, artboard) in [(true, 400.0, Some(0)), (false, 300.0, Some(0)), (true, 400.0, None)] {
        let mut p = json!({"vertical": vertical, "pos": pos});
        if let Some(artboard) = artboard {
            p["artboard"] = json!(artboard);
        }
        s.execute("guide.add", &p).unwrap();
    }
    let before = s.doc().unwrap().doc.clone();
    // Half the size: half the art, half the stroke (Scale Strokes & Effects).
    let out = s.execute("artboard.setProps", &json!({"index": 0, "width": 400, "height": 300, "scaleArt": true, "strokes": true})).unwrap();
    assert_eq!(out["scaled"], json!([inside.0, partly.0]));
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect, Rect::new(0.0, 0.0, 400.0, 300.0));
    assert_eq!(bounds(&s, inside), Rect::new(50.0, 50.0, 150.0, 100.0));
    assert_eq!(stroke_width(&s, inside), 2.0);
    assert_eq!(bounds(&s, partly), Rect::new(350.0, 250.0, 450.0, 350.0), "art partly on it scales too");
    assert_eq!(bounds(&s, outside), Rect::new(900.0, 100.0, 950.0, 150.0), "art off it stays");
    assert_eq!(guide_positions(&s), vec![200.0, 150.0, 400.0], "the artboard's guides scale, the canvas guide stays");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *before, "one undo step");
    // Moved and stretched (left edge to -100, twice as wide), strokes kept: the art follows.
    s.execute("artboard.setProps", &json!({"index": 0, "x": -100, "width": 1600, "scaleArt": true, "strokes": false})).unwrap();
    assert_eq!(bounds(&s, inside), Rect::new(100.0, 100.0, 500.0, 200.0));
    assert_eq!(stroke_width(&s, inside), 4.0);
    assert_eq!(guide_positions(&s), vec![700.0, 300.0, 400.0]);
}

/// Without `scaleArt` a resize leaves the art and guides alone (and returns nothing, as before);
/// with it, a pure move scales nothing (guides move along, as they always have).
#[test]
fn artboard_set_props_scales_art_only_when_asked_and_resized() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 400, "artboard": 0})).unwrap();
    assert_eq!(s.execute("artboard.setProps", &json!({"index": 0, "width": 400})).unwrap(), Value::Null);
    assert_eq!(bounds(&s, r), Rect::new(100.0, 100.0, 300.0, 200.0));
    assert_eq!(guide_positions(&s), vec![400.0]);
    let out = s.execute("artboard.setProps", &json!({"index": 0, "x": 50, "scaleArt": true})).unwrap();
    assert_eq!(out["scaled"], json!([]));
    assert_eq!(bounds(&s, r), Rect::new(100.0, 100.0, 300.0, 200.0));
    assert_eq!(guide_positions(&s), vec![450.0]);
    assert!(s.execute("artboard.setProps", &json!({"index": 9, "width": 10, "scaleArt": true})).is_err());
}

/// #1482: `artboard.setProps {artboards}` resizes several artboards in one undo step, and with
/// `scaleArt` each object scales once, with the artboard it was inside before the change: art that
/// the first artboard's new size moves into the second stays as the first one put it, and art
/// inside two overlapping artboards goes with the first one listed. An empty list, an artboard
/// listed twice, an entry without an index and an index that names no artboard are refused.
#[test]
fn artboard_set_props_resizes_several_artboards_and_scales_each_object_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2, "created": null})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "x": 0, "y": 0})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "x": 120, "y": 0})).unwrap();
    let art = rect(&mut s, 70.0, 10.0, 10.0, 10.0);
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let out = s
        .execute(
            "artboard.setProps",
            &json!({"artboards": [{"index": 0, "width": 200}, {"index": 1, "width": 200, "name": " Back\t"}], "scaleArt": true}),
        )
        .unwrap();
    assert_eq!(out["scaled"], json!([art.0]));
    let boards = &s.doc().unwrap().doc.artboards;
    assert_eq!((boards[0].rect, boards[1].rect), (Rect::new(0.0, 0.0, 200.0, 100.0), Rect::new(120.0, 0.0, 320.0, 100.0)));
    assert_eq!(boards[1].name, "Back");
    assert_eq!(bounds(&s, art), Rect::new(140.0, 10.0, 160.0, 20.0), "scaled once, with Artboard 1");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *before);
    // Artboard 2 over Artboard 1's right half: the art inside both goes with Artboard 2, listed first.
    s.execute("artboard.setProps", &json!({"index": 1, "x": 50})).unwrap();
    s.execute("artboard.setProps", &json!({"artboards": [{"index": 1, "width": 200}, {"index": 0, "width": 200}], "scaleArt": true})).unwrap();
    assert_eq!(bounds(&s, art), Rect::new(90.0, 10.0, 110.0, 20.0));
    let was = s.doc().unwrap().doc.clone();
    for bad in [
        json!({"artboards": []}),
        json!({"artboards": [{"index": 0, "width": 50}, {"index": 0, "height": 50}]}),
        json!({"artboards": [{"index": 0, "width": 50}, {"height": 50}]}),
        json!({"artboards": [{"index": 0, "width": 50}, {"index": 2, "height": 50}]}),
    ] {
        assert!(s.execute("artboard.setProps", &bad).is_err(), "{bad}");
        assert_eq!(*s.doc().unwrap().doc, *was, "{bad}");
    }
}

/// Move Artwork is independent of scaling and takes the art on the artboard (partly on it too,
/// as Move Artboard takes it, #1295) and board guides; art off it stays.
#[test]
fn coordinate_moves_honor_move_art_and_keep_resize_behavior() {
    let mut s = session();
    let inside = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    let partly = rect(&mut s, 700.0, 500.0, 200.0, 200.0);
    let outside = rect(&mut s, 900.0, 100.0, 50.0, 50.0);
    s.execute("guide.add", &json!({"vertical": true, "pos": 400, "artboard": 0})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 400})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    for scale in [false, true] {
        let out = s.execute("artboard.setProps", &json!({"index": 0, "x": 30, "y": -10, "moveArt": true, "scaleArt": scale})).unwrap();
        assert_eq!(bounds(&s, inside), Rect::new(130.0, 90.0, 330.0, 190.0));
        assert_eq!(bounds(&s, partly), Rect::new(730.0, 490.0, 930.0, 690.0));
        assert_eq!(bounds(&s, outside), Rect::new(900.0, 100.0, 950.0, 150.0));
        assert_eq!(stroke_width(&s, inside), 4.0);
        assert_eq!(guide_positions(&s), vec![430.0, 400.0]);
        assert_eq!(out, if scale { json!({"scaled": []}) } else { Value::Null });
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(*s.doc().unwrap().doc, *before);
    }
    for p in [json!({"index": 0, "x": 30, "moveArt": false}), json!({"index": 0, "x": 30, "width": 400, "moveArt": true})] {
        s.execute("artboard.setProps", &p).unwrap();
        assert_eq!(bounds(&s, inside), Rect::new(100.0, 100.0, 300.0, 200.0));
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn coordinate_moves_journal_the_locked_art_preference() {
    let mut s = session();
    let locked = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "x": 30, "moveArt": true})).unwrap();
    assert_eq!(bounds(&s, locked), Rect::new(100.0, 100.0, 300.0, 200.0));
    s.execute("edit.undo", &json!({})).unwrap();
    s.prefs.move_locked_with_artboard = true;
    s.execute("artboard.setProps", &json!({"index": 0, "x": 30, "moveArt": true})).unwrap();
    assert_eq!(bounds(&s, locked), Rect::new(130.0, 100.0, 330.0, 200.0));
    let (id, p) = s.journal.last().unwrap().clone();
    assert_eq!(p["lockedAndHidden"], true);
    s.execute("edit.undo", &json!({})).unwrap();
    s.prefs.move_locked_with_artboard = false;
    s.execute(&id, &p).unwrap();
    assert_eq!(bounds(&s, locked), Rect::new(130.0, 100.0, 330.0, 200.0));
    s.execute("edit.undo", &json!({})).unwrap();
    // A null is refused; the key left out journals the value it resolved to.
    s.prefs.move_locked_with_artboard = true;
    assert!(s.execute("artboard.setProps", &json!({"index": 0, "x": 30, "moveArt": true, "lockedAndHidden": null})).is_err());
    s.execute("artboard.setProps", &json!({"index": 0, "x": 30, "moveArt": true})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["lockedAndHidden"], true);
}

/// A drag with the Artboard tool journals whether locked art went along, so a replay under the
/// other preference moves the same art.
#[test]
fn artboard_tool_drag_journals_the_locked_art_preference() {
    let mut s = session();
    let locked = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.prefs.move_locked_with_artboard = true;
    gesture(&mut s, "artboard", &[(400.0, 300.0), (420.0, 310.0), (450.0, 330.0), (450.0, 330.0)], Mods::default());
    let moved = Rect::new(150.0, 130.0, 200.0, 180.0);
    assert!(close(bounds(&s, locked), moved));
    let (id, p) = s.journal.last().unwrap().clone();
    assert_eq!((id.as_str(), &p["lockedAndHidden"]), ("artboard.move", &json!(true)));
    s.execute("edit.undo", &json!({})).unwrap();
    s.prefs.move_locked_with_artboard = false;
    s.execute(&id, &p).unwrap();
    assert!(close(bounds(&s, locked), moved));
}

/// Locked and hidden art scales only with Move Locked and Hidden Artwork with Artboard, as it
/// moves only with it.
#[test]
fn scale_artwork_with_artboard_leaves_locked_art_unless_the_preference_says() {
    let mut s = session();
    let locked = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("object.lock", &json!({})).unwrap();
    let scaled = |s: &mut Session| {
        let out = s.execute("artboard.setProps", &json!({"index": 0, "width": 400, "height": 300, "scaleArt": true})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        out["scaled"].clone()
    };
    assert_eq!(scaled(&mut s), json!([]));
    s.execute("prefs.set", &json!({"key": "moveLockedWithArtboard", "value": true})).unwrap();
    assert_eq!(scaled(&mut s), json!([locked.0]));
    // The choice is journaled: replayed with the preference off, the same art scales.
    s.execute("artboard.setProps", &json!({"index": 0, "width": 400, "height": 300, "scaleArt": true})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["lockedAndHidden"], true);
    let (id, p) = s.journal.last().unwrap().clone();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("prefs.set", &json!({"key": "moveLockedWithArtboard", "value": false})).unwrap();
    assert_eq!(s.execute(&id, &p).unwrap()["scaled"], json!([locked.0]));
}

/// The Artboard tool with its `scaleArt` option on resizes proportionally and the art scales with
/// the artboard, in one undo step.
#[test]
fn artboard_tool_scales_art_with_the_artboard() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    let before = s.doc().unwrap().doc.clone();
    s.set_tool_options(Some("artboard"), json!({"scaleArt": true}).as_object().unwrap());
    // The right handle 100 pt out: 9/8 as wide, and as tall about the middle of the left side.
    gesture(&mut s, "artboard", &[(800.0, 300.0), (850.0, 300.0), (900.0, 300.0), (900.0, 300.0)], Mods::default());
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect, Rect::new(0.0, -37.5, 900.0, 637.5));
    assert_eq!(bounds(&s, r), Rect::new(112.5, 75.0, 337.5, 187.5));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *before, "one undo step");
    // Off again (the option is remembered like Move Artwork with Artboard): the art stays.
    s.set_tool_options(Some("artboard"), json!({"scaleArt": false}).as_object().unwrap());
    gesture(&mut s, "artboard", &[(800.0, 300.0), (850.0, 300.0), (900.0, 300.0), (900.0, 300.0)], Mods::default());
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect, Rect::new(0.0, 0.0, 900.0, 600.0));
    assert_eq!(bounds(&s, r), Rect::new(100.0, 100.0, 300.0, 200.0));
}

#[test]
fn magic_wand_selects_same_fill() {
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let b = rect(&mut s, 50.0, 10.0, 20.0, 20.0);
    let c = rect(&mut s, 90.0, 10.0, 20.0, 20.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [c.0]})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    gesture(&mut s, "magicWand", &[(20.0, 20.0), (20.0, 20.0)], Mods::default());
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, b]);
    gesture(&mut s, "magicWand", &[(100.0, 20.0), (100.0, 20.0)], Mods { shift: true, ..Default::default() });
    assert_eq!(s.doc().unwrap().selection.len(), 3);
}

#[test]
fn lasso_selects_anchor_subset() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.none", &json!({})).unwrap();
    gesture(&mut s, "lasso", &[(90.0, 90.0), (210.0, 90.0), (210.0, 110.0), (90.0, 110.0), (90.0, 110.0)], Mods::default());
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, vec![a]);
    assert_eq!(st.selection.partial(a).map(|p| p.len()), Some(2));
}

/// #5351: a Lasso loop round a gradient mesh's points keeps the mesh selected and picks the
/// points inside it, so a solid fill colour recolours just those points.
#[test]
fn lasso_picks_gradient_mesh_points() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    // Round the top row of points (100,100), (150,100) and (200,100).
    gesture(&mut s, "lasso", &[(90.0, 90.0), (210.0, 90.0), (210.0, 110.0), (90.0, 110.0), (90.0, 110.0)], Mods::default());
    let st = s.doc().unwrap();
    let Some(NodeKind::Mesh(m)) = st.doc.node(a).map(|n| &n.kind) else { panic!("still a gradient mesh") };
    assert_eq!(m.points.len(), 9);
    assert_eq!(st.selection.objects, vec![a], "the mesh stays selected");
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let Some(NodeKind::Mesh(m)) = s.doc().unwrap().doc.node(a).map(|n| &n.kind) else { panic!("still a gradient mesh") };
    let red: Vec<usize> = (0..m.points.len()).filter(|i| m.points[*i].color.to_hex() == "#ff0000").collect();
    let top: Vec<usize> = (0..3).map(|c| m.idx(0, c)).collect();
    assert_eq!(red, top, "only the points inside the loop are recoloured");
}

/// With gradient mesh points picked, the Fill proxy (and the Color panel that edits it) shows
/// the color a solid fill gives them, not the mesh object's own fill: "?" when the picked
/// points' colors differ, the object's fill again once no point is picked.
#[test]
fn the_fill_proxy_shows_the_picked_mesh_points_color() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff8500"})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    let object_fill = s.proxy_paints().0;
    // Round the top row of points.
    gesture(&mut s, "lasso", &[(90.0, 90.0), (210.0, 90.0), (210.0, 110.0), (90.0, 110.0), (90.0, 110.0)], Mods::default());
    s.execute("paint.setFill", &json!({"color": "#3366ff"})).unwrap();
    let shown = s.execute("paint.proxies", &json!({})).unwrap();
    assert_eq!(s.proxy_paints().0.color().map(|c| c.to_hex()), Some("#3366ff".into()), "the picked points' color: {shown}");
    assert_eq!(shown["fillMixed"], json!(false));
    assert_eq!(shown["fill"], json!(s.proxy_paints().0));
    // One picked point takes another color: the points differ.
    let Some(NodeKind::Mesh(m)) = s.doc().unwrap().doc.node(a).map(|n| &n.kind) else { panic!("still a gradient mesh") };
    let first = m.idx(0, 0);
    s.execute("object.mesh.setPointColor", &json!({"id": a.0, "index": first, "color": "#00ff00"})).unwrap();
    assert!(s.proxy_mixed().0, "the picked points' colors differ");
    // Picking none (the Selection tool) shows the object's fill again.
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(s.proxy_paints().0, object_fill);
    assert!(!s.proxy_mixed().0);
}

/// With the Appearance panel's stroke row active, a solid fill still recolors the picked mesh
/// points, so the Fill proxy shows them; with its fill row active, the fill goes to that row, and
/// the proxy shows the row.
#[test]
fn the_fill_proxy_follows_where_the_fill_goes_with_an_appearance_row_active() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff8500"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    let items = &s.doc().unwrap().doc.node(a).unwrap().appearance.items;
    let fill_row = items.iter().position(|it| it.is_fill()).expect("a fill row");
    let stroke_row = items.iter().position(|it| !it.is_fill()).expect("a stroke row");
    gesture(&mut s, "lasso", &[(90.0, 90.0), (210.0, 90.0), (210.0, 110.0), (90.0, 110.0), (90.0, 110.0)], Mods::default());
    assert_eq!(s.fill_mesh_points().first().map(|(_, v)| v.len()), Some(3), "the top row is picked");
    let point_color = |s: &Session| {
        let Some(NodeKind::Mesh(m)) = s.doc().unwrap().doc.node(a).map(|n| &n.kind) else { panic!("still a gradient mesh") };
        m.points[m.idx(0, 0)].color.to_hex()
    };

    s.execute("appearance.setActiveItem", &json!({"index": stroke_row})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#3366ff"})).unwrap();
    assert_eq!(point_color(&s), "#3366ff", "the stroke row leaves the fill on the picked points");
    assert_eq!(s.proxy_paints().0.color().map(|c| c.to_hex()), Some("#3366ff".into()));
    assert!(!s.proxy_mixed().0);

    s.execute("appearance.setActiveItem", &json!({"index": fill_row})).unwrap();
    assert!(s.fill_mesh_points().is_empty());
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    assert_eq!(point_color(&s), "#3366ff", "the fill row takes the fill");
    assert_eq!(s.proxy_paints().0.color().map(|c| c.to_hex()), Some("#00ff00".into()));
}

/// A gradient mesh with points picked selected with another object: a solid fill recolors the
/// points and fills the other object, and the Fill proxy and its "?" count the points' colors.
#[test]
fn the_fill_proxy_counts_picked_mesh_points_beside_other_objects() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 300.0, 300.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    gesture(&mut s, "lasso", &[(90.0, 90.0), (210.0, 90.0), (210.0, 110.0), (90.0, 110.0), (90.0, 110.0)], Mods::default());
    s.execute("select.add", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, b]);
    assert_eq!(s.fill_mesh_points().first().map(|(id, v)| (*id, v.len())), Some((a, 3)), "the top row is still picked");
    s.execute("paint.setFill", &json!({"color": "#3366ff"})).unwrap();
    let Some(NodeKind::Mesh(m)) = s.doc().unwrap().doc.node(a).map(|n| &n.kind) else { panic!("still a gradient mesh") };
    assert_eq!(m.points[m.idx(0, 0)].color.to_hex(), "#3366ff");
    assert_eq!(s.proxy_paints().0.color().map(|c| c.to_hex()), Some("#3366ff".into()));
    assert!(!s.proxy_mixed().0, "the points and the other object are the same color");
    s.execute("paint.setFill", &json!({"ids": [b.0], "color": "#00ff00"})).unwrap();
    assert!(s.proxy_mixed().0, "the picked points and the other object's fill differ");
}

/// Shift-drag a marquee with the Selection tool (#483): the selected objects it reaches are
/// deselected and the others selected, the rest of the selection staying as it was.
#[test]
fn a_selection_tool_click_gives_new_art_the_objects_fill() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    rect(&mut s, 200.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    gesture(&mut s, "selection", &[(125.0, 125.0), (125.0, 125.0)], Mods::default());
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(s.paint.fill, s.doc().unwrap().doc.node(a).unwrap().appearance.fill_paint());
}

#[test]
fn selection_shift_marquee_toggles_objects() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let b = rect(&mut s, 200.0, 100.0, 50.0, 50.0);
    let c = rect(&mut s, 300.0, 100.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let shift = Mods { shift: true, ..Default::default() };
    gesture(&mut s, "selection", &[(180.0, 80.0), (300.0, 200.0), (380.0, 200.0)], shift);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, c]);
    // Again over all three: a leaves, b joins, c leaves.
    gesture(&mut s, "selection", &[(80.0, 80.0), (300.0, 200.0), (380.0, 200.0)], shift);
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
    // Without Shift the marquee replaces the selection.
    gesture(&mut s, "selection", &[(80.0, 80.0), (300.0, 200.0), (260.0, 200.0)], Mods::default());
    assert_eq!(s.doc().unwrap().selection.objects, vec![a, b]);
}

/// Shift-drag a marquee with Direct Selection (#483): the anchors inside toggle; a path left with
/// none of them leaves the selection, one with all of them is selected whole again.
#[test]
fn direct_selection_shift_marquee_toggles_anchors() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let shift = Mods { shift: true, ..Default::default() };
    // Around a's top edge (two anchors, selected) and b's top-left anchor (not selected).
    let top = [(90.0, 90.0), (310.0, 110.0), (310.0, 110.0)];
    gesture(&mut s, "directSelection", &top, shift);
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, vec![a, b]);
    assert_eq!(st.selection.partial(a).map(|p| p.len()), Some(2), "a's bottom anchors stay");
    assert_eq!(st.selection.partial(b).map(|p| p.len()), Some(1));
    // The same again: a whole once more, b out.
    gesture(&mut s, "directSelection", &top, shift);
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, vec![a]);
    assert_eq!(st.selection.partial(a), None);
    // Group Selection's marquee toggles the paths it touches whole: a leaves, b joins (#8047).
    gesture(&mut s, "groupSelection", &top, shift);
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, vec![b]);
    assert_eq!(st.selection.partial(b), None);
}

/// The Lasso: Shift adds anchors, Alt takes them away, and neither drops the rest of the
/// selection (a path selected whole stays whole when its anchors are added again).
#[test]
fn lasso_shift_adds_and_alt_subtracts() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let t = s.execute("text.create", &json!({"x": 300, "y": 300, "text": "Hi"})).unwrap();
    let t = NodeId(t["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [a.0, t.0]})).unwrap();
    // A loop round a's top-left anchor.
    let corner = [(90.0, 90.0), (110.0, 90.0), (110.0, 110.0), (90.0, 110.0), (90.0, 110.0)];
    gesture(&mut s, "lasso", &corner, Mods { shift: true, ..Default::default() });
    let st = s.doc().unwrap();
    assert_eq!((st.selection.objects.clone(), st.selection.partial(a)), (vec![a, t], None));
    gesture(&mut s, "lasso", &corner, Mods { alt: true, ..Default::default() });
    let st = s.doc().unwrap();
    assert_eq!(st.selection.objects, vec![a, t], "the type stays selected");
    assert_eq!(st.selection.partial(a).map(|p| p.len()), Some(3));
}

#[test]
fn measure_tool_leaves_document_untouched() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let rev = s.doc().unwrap().revision;
    let n = undo_len(&s);
    gesture(&mut s, "measure", &[(0.0, 0.0), (30.0, 40.0), (30.0, 40.0)], Mods::default());
    assert_eq!(s.doc().unwrap().revision, rev);
    assert_eq!(undo_len(&s), n);
    assert!((s.tool_options()["distance"].as_f64().unwrap() - 50.0).abs() < 1e-9);
    assert!(!s.overlays(ViewInfo::default()).is_empty());
}

#[test]
fn copy_from_requires_source() {
    let mut s = session();
    assert!(s.execute("appearance.copyFrom", &json!({})).is_err());
    assert!(s.execute("appearance.copyFrom", &json!({"source": 9999})).is_err());
}

#[test]
fn distort_rejects_malformed_coordinates_and_ids_without_editing_art() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let original = bounds(&s, a);
    let history = undo_len(&s);
    let corners = json!([[10, 0], [90, 0], [100, 100], [0, 100]]);
    for p in [
        json!({"corners": [[10, 0, 50], [90, 0], [100, 100], [0, 100]]}),
        json!({"corners": [[10, 0], [90, 0], ["bad", 100], [0, 100]]}),
        json!({"corners": [[10, 0], [90, 0], [100, 100], [0, 100], ["bad"]]}),
        json!({"corners": corners, "from": [0, 0, 100]}),
        json!({"corners": corners, "from": "not bounds"}),
        json!({"corners": corners, "ids": [a.0, "bad"]}),
        json!({"corners": corners, "ids": [a.0, u64::MAX]}),
    ] {
        assert!(s.execute("object.distort", &p).is_err(), "invalid input: {p}");
        assert!(close(bounds(&s, a), original));
        assert_eq!(undo_len(&s), history);
    }
    s.execute("object.distort", &json!({"corners": corners, "from": [0, 0, 100, 100], "ids": [a.0]})).unwrap();
    assert_eq!(undo_len(&s), history + 1);
}

#[test]
fn transform_review_implicit_distort_replay_measures_oblique_symbol_art() {
    for angle in [0, 15] {
        let mut s = session();
        s.execute("path.create", &json!({"d": "M0 0 L100 0 L0 100 Z"})).unwrap();
        let symbol = s.execute("symbol.new", &json!({"name": "Triangle"})).unwrap();
        let id = NodeId(symbol["id"].as_u64().unwrap());
        s.edit("Turn symbol", |d, _| {
            d.node_mut(id).unwrap().transform(craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_4), false);
            Ok(())
        })
        .unwrap();
        let doc = &s.doc().unwrap().doc;
        let n = doc.node(id).unwrap();
        let frame = vectorcraft_doc::OrientedBox { angle: f64::from(angle), rect: Rect::ZERO }.to_doc().inverse();
        let expected = n.bounds_in(&doc.symbol_boxes(), frame, false).unwrap();
        assert!(expected.height() < n.bounds_in(&doc.symbol_boxes().quick(), frame, false).unwrap().height());
        assert_implicit_distort_box(&mut s, id, angle, expected);
    }
}

#[test]
fn transform_review_implicit_distort_replay_measures_overlap_masks() {
    use std::sync::Arc;
    use vectorcraft_doc::NodeKind;

    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 50.0, 20.0);
    s.edit("Overlap mask", |d, _| {
        let mut path = |x0, x1| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x0, 0.0, x1, 20.0)), Appearance::default_art()));
        let (left, right, content) = (path(0.0, 30.0), path(20.0, 50.0), path(0.0, 50.0));
        let mut mask = Node::group(d.alloc_id(), vec![left, right]);
        mask.extras_mut().clip_intersect = true;
        d.node_mut(id).unwrap().kind = NodeKind::Group { children: vec![Arc::new(mask), content], clip: true };
        Ok(())
    })
    .unwrap();
    let expected = Rect::new(0.0, -30.0, 20.0, -20.0);
    assert_implicit_distort_box(&mut s, id, -90, expected);
}

fn assert_implicit_distort_box(s: &mut Session, id: NodeId, angle: i32, expected: Rect) {
    let corners = [[100, 0], [250, 0], [250, 200], [100, 200]];
    s.execute(
        "object.distort",
        &json!({
            "ids": [id.0], "angle": angle, "corners": corners, "from": [expected.x0, expected.y0, expected.x1, expected.y1]
        }),
    )
    .unwrap();
    let explicit = s.doc().unwrap().doc.node(id).unwrap().clone();
    s.execute("edit.undo", &json!({})).unwrap();
    s.replay("object.distort", &json!({"ids": [id.0], "angle": angle, "corners": corners})).unwrap();
    let actual = s.doc().unwrap().doc.node(id).unwrap();
    let symbols = s.doc().unwrap().doc.symbol_boxes();
    let (actual, expected) = (actual.geometric_bounds_with(&symbols).unwrap(), explicit.geometric_bounds_with(&symbols).unwrap());
    for (a, b) in [actual.x0, actual.y0, actual.x1, actual.y1].into_iter().zip([expected.x0, expected.y0, expected.x1, expected.y1]) {
        assert!((a - b).abs() < 1e-6, "{actual:?} against {expected:?}");
    }
}

#[test]
fn transform_review_distort_actions_infer_from_the_playback_selection() {
    let corners = [[100, 100], [200, 100], [200, 200], [100, 200]];
    for batch in [false, true] {
        for explicit in [false, true] {
            let mut s = session();
            rect(&mut s, 0.0, 0.0, 10.0, 10.0);
            let start = s.journal.len();
            let from = if explicit { json!([0, 0, 10, 10]) } else { json!(null) };
            let params = json!({"corners": corners, "from": from});
            if batch {
                s.execute("command.batch", &json!({"commands": [{"command": "object.distort", "params": params}]})).unwrap();
            } else {
                s.execute("object.distort", &params).unwrap();
            }
            let steps = s.journal_for_action(start);
            let [(command, params)] = steps.as_slice() else { panic!("expected one action step") };
            let target = rect(&mut s, 40.0, 50.0, 20.0, 30.0);
            s.replay(command, params).unwrap();
            let expected = if explicit { Rect::new(500.0, 600.0, 700.0, 900.0) } else { Rect::new(100.0, 100.0, 200.0, 200.0) };
            let actual = bounds(&s, target);
            for (a, b) in [actual.x0, actual.y0, actual.x1, actual.y1].into_iter().zip([expected.x0, expected.y0, expected.x1, expected.y1]) {
                assert!((a - b).abs() < 1e-6, "batch={batch}, explicit={explicit}: {actual:?} against {expected:?}");
            }
        }
    }
}

fn oblique_mirror_for_distort() -> (Session, NodeId) {
    use std::sync::Arc;
    use vectorcraft_doc::{NodeKind, RepeatKind, RepeatSpec};

    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.edit("Mirror triangle", |d, _| {
        let mut triangle = craft_geom::kurbo::BezPath::new();
        triangle.move_to((0.0, 0.0));
        triangle.line_to((100.0, 0.0));
        triangle.line_to((0.0, 100.0));
        triangle.close_path();
        let key = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&triangle), Appearance::default_art());
        d.node_mut(id).unwrap().kind =
            NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Mirror { angle: 22.5, center: Point::ZERO }, source: vec![Arc::new(key)] });
        Ok(())
    })
    .unwrap();
    (s, id)
}

fn mirrored_source_width(s: &Session, id: NodeId) -> f64 {
    let vectorcraft_doc::NodeKind::Repeat(repeat) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected a Mirror Repeat") };
    repeat.repeated()[0].geometric_bounds().unwrap().width()
}

#[test]
fn transform_review_distort_replays_implicit_and_recorded_source_boxes() {
    let corners = [[0, 0], [200, 0], [200, 200], [0, 200]];
    let p = json!({"corners": corners, "from": null});
    let (mut current, id) = oblique_mirror_for_distort();
    current.execute("object.distort", &p).unwrap();
    assert!((mirrored_source_width(&current, id) - 200.0).abs() < 1e-6);
    let recorded = &current.journal.last().unwrap().1;
    assert!(recorded["resolvedFrom"].is_array());
    assert!(recorded["from"].is_null());

    let (mut replay, id) = oblique_mirror_for_distort();
    replay.replay("object.distort", recorded).unwrap();
    assert!((mirrored_source_width(&replay, id) - mirrored_source_width(&current, id)).abs() < 1e-6);

    // Journals from before resolvedFrom could already be recorded using exact frame inference.
    for params in [json!({"corners": corners}), p] {
        let (mut replay, id) = oblique_mirror_for_distort();
        replay.replay("object.distort", &params).unwrap();
        assert!((mirrored_source_width(&replay, id) - mirrored_source_width(&current, id)).abs() < 1e-6);
    }

    let (mut bad, id) = oblique_mirror_for_distort();
    let conflicting = json!({"corners": corners, "from": [0, 0, 0, 0], "resolvedFrom": recorded["resolvedFrom"]});
    assert!(bad.replay("object.distort", &conflicting).is_err());
    assert_eq!(mirrored_source_width(&bad, id), 100.0);
}

#[test]
fn transform_review_distort_action_uses_current_mirror_bounds() {
    let corners = [[0, 0], [200, 0], [200, 200], [0, 200]];
    let params = json!({"corners": corners});
    let (mut direct, id) = oblique_mirror_for_distort();
    direct.execute("object.distort", &params).unwrap();
    let expected = mirrored_source_width(&direct, id);
    for batch in [false, true] {
        let mut author = session();
        rect(&mut author, 0.0, 0.0, 25.0, 25.0);
        let start = author.journal.len();
        if batch {
            author.execute("command.batch", &json!({"commands": [{"command": "object.distort", "params": params}]})).unwrap();
        } else {
            author.execute("object.distort", &params).unwrap();
        }
        let steps = author.journal_for_action(start);
        let [(command, params)] = steps.as_slice() else { panic!("expected one action step") };
        let (mut playback, id) = oblique_mirror_for_distort();
        playback.replay(command, params).unwrap();
        let actual = mirrored_source_width(&playback, id);
        assert!((actual - expected).abs() < 1e-6, "batch={batch}: {actual} against {expected}");
        let recorded = &playback.journal.last().unwrap().1;
        let recorded = if batch { &recorded["commands"][0]["params"] } else { recorded };
        assert_eq!(recorded["resolvedFrom"], direct.journal.last().unwrap().1["resolvedFrom"]);
    }
}

/// `object.distort` with `angle` reads `from` as a box in the frame turned by it, as the Free
/// Transform tool sends a turned bounding box: corners where that box already stands leave the art.
#[test]
fn distort_reads_from_in_a_turned_frame_and_rejects_a_bad_angle() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let original = bounds(&s, a);
    let bx = vectorcraft_doc::OrientedBox { angle: 90.0, rect: Rect::new(-100.0, 0.0, 0.0, 100.0) };
    let corners: Vec<serde_json::Value> = bx.corners().iter().map(|c| json!([c.x, c.y])).collect();
    let history = undo_len(&s);
    for p in [
        json!({"corners": corners, "from": [-100, 0, 0, 100], "angle": "90", "ids": [a.0]}),
        json!({"corners": corners, "from": [-100, 0, 0, 100], "angle": [90], "ids": [a.0]}),
    ] {
        assert!(s.execute("object.distort", &p).is_err(), "invalid input: {p}");
        assert!(close(bounds(&s, a), original));
        assert_eq!(undo_len(&s), history);
    }
    s.execute("object.distort", &json!({"corners": corners, "from": [-100, 0, 0, 100], "angle": 90, "ids": [a.0]})).unwrap();
    assert!(close(bounds(&s, a), original), "{:?}", bounds(&s, a));
    assert_eq!(undo_len(&s), history, "corners where the box stands change nothing");
    // Without `from`, the box is the objects' bounds in the turned frame: the same box here.
    s.execute("object.distort", &json!({"corners": corners, "angle": 90, "ids": [a.0]})).unwrap();
    assert!(close(bounds(&s, a), original), "{:?}", bounds(&s, a));
}

/// `artboard.move` and `artboard.delete` take several artboards at once (#1139): one undo step
/// each, the art on each moving with it, and one artboard always left.
#[test]
fn several_artboards_move_and_delete_together() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 200, "height": 200})).unwrap();
    s.execute("artboard.new", &json!({"x": 1400, "y": 0, "width": 200, "height": 200})).unwrap();
    let r = rect(&mut s, 1050.0, 50.0, 50.0, 50.0);
    let before: Vec<Rect> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let out = s.execute("artboard.move", &json!({"indices": [2, 1], "dx": 10, "dy": 20, "moveArt": true})).unwrap();
    assert_eq!(out["indices"], json!([1, 2]));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.artboards[0].rect, before[0]);
    assert_eq!(
        (d.artboards[1].rect, d.artboards[2].rect),
        (before[1] + craft_geom::Vec2::new(10.0, 20.0), before[2] + craft_geom::Vec2::new(10.0, 20.0))
    );
    assert_eq!(d.node(r).unwrap().geometric_bounds().unwrap().x0, 1060.0, "the art on artboard 2 moved with it");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards[2].rect, before[2], "one undo step");
    for bad in [json!({"indices": [1, 9]}), json!({"indices": []}), json!({"indices": [-1]}), json!({"indices": "1"})] {
        assert!(s.execute("artboard.move", &json!({"indices": bad["indices"], "dx": 1})).is_err(), "{bad}");
    }
    assert!(s.execute("artboard.delete", &json!({"indices": [0, 1, 2]})).is_err(), "one is always left");
    s.execute("artboard.delete", &json!({"indices": [2, 0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.artboards.iter().map(|a| a.rect).collect::<Vec<_>>(), [before[1]]);
}

/// A transformation that moves an on-canvas object completely outside the drawing area is rejected
/// with [`crate::OFF_DRAWING_AREA_ERR`] (#2284).
#[test]
fn transform_rejects_moving_completely_off_drawing_area() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);

    // 1. Moving an object completely past the 16,383 pt drawing area boundary fails:
    let err = s.execute("object.move", &json!({"ids": [r.0], "dx": 20_000, "dy": 0})).unwrap_err().to_string();
    assert_eq!(err, crate::OFF_DRAWING_AREA_ERR);
    assert_eq!(s.doc().unwrap().doc, before, "document untouched");
    assert_eq!(undo_len(&s), undo, "no undo recorded");

    // 2. Scaling that pushes an object completely outside drawing area fails:
    let err_scale =
        s.execute("object.scale", &json!({"ids": [r.0], "sx": 1000.0, "sy": 1000.0, "origin": [-30_000.0, 0.0]})).unwrap_err().to_string();
    assert_eq!(err_scale, crate::OFF_DRAWING_AREA_ERR);

    // 3. Moving an object partially across the drawing area boundary succeeds:
    // Drawing area extends from 400 - 8191.5 = -7791.5 to 400 + 8191.5 = 8591.5.
    // Object is at [100, 150]. Moving dx: 8470 puts it at [8570, 8620], across the edge at 8591.5.
    s.execute("object.move", &json!({"ids": [r.0], "dx": 8470, "dy": 0})).unwrap();
    let (at, da) = (bounds(&s, r), s.doc().unwrap().doc.drawing_area());
    assert_eq!(at.x0, 8570.0);
    assert!(at.x0 < da.x1 && at.x1 > da.x1, "{at:?} crosses the edge of {da:?}");

    // 4. Direct-selected anchors moved completely off drawing area fails:
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 0], [0, 1], [0, 2], [0, 3]]})).unwrap();
    let err_anchors = s.execute("path.moveAnchors", &json!({"dx": 20_000, "dy": 0})).unwrap_err().to_string();
    assert_eq!(err_anchors, crate::OFF_DRAWING_AREA_ERR);

    // 5. Drag interaction committed after preview was rejected returns the drawing area error:
    s.begin_interaction("Move").unwrap();
    let prev_err = s.preview("object.move", &json!({"ids": [r.0], "dx": 20_000, "dy": 0}));
    assert!(prev_err.is_err());
    let commit_err = s.commit_interaction().unwrap_err().to_string();
    assert_eq!(commit_err, crate::OFF_DRAWING_AREA_ERR);

    // 6. Reshaping (bending) a curved segment whose handles move completely off the drawing area fails:
    // Both endpoints are past da.x1 (8591.5) at x=9000, while both handles pull the curve back inside da at x=7000.
    // Nudging the segment by dx=+3000 moves its handles to x=11000 so the whole curve lies at x >= 9000 (off da).
    let curve_id =
        vectorcraft_doc::NodeId(s.execute("path.create", &json!({"d": "M 9000 0 C 7000 0 7000 100 9000 100"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.segments", &json!({"id": curve_id.0, "segments": [[0, 0]], "mode": "set"})).unwrap();
    let before_bend = s.doc().unwrap().doc.clone();
    let err_bend = s.execute("object.nudge", &json!({"dx": 3000.0, "dy": 0.0})).unwrap_err().to_string();
    assert_eq!(err_bend, crate::OFF_DRAWING_AREA_ERR);
    assert_eq!(s.doc().unwrap().doc, before_bend, "rejected bend leaves document unchanged");
}

/// A curve that lies off the drawing area bends wherever it is taken, back onto the area too.
#[test]
fn a_curve_off_the_drawing_area_bends_back_onto_it() {
    let mut s = session();
    let edge = s.doc().unwrap().doc.drawing_area().x1;
    let made = s.execute("path.create", &json!({"d": "M 9000 0 C 9100 0 9100 100 9000 100"})).unwrap();
    let curve = NodeId(made["id"].as_u64().unwrap());
    s.execute("select.segments", &json!({"id": curve.0, "segments": [[0, 0]], "mode": "set"})).unwrap();
    for (by, off_area) in [(50, true), (-3000, false)] {
        s.execute("object.nudge", &json!({"dx": by, "dy": 0})).unwrap();
        assert_eq!(bounds(&s, curve).x0 > edge, off_area, "bent by {by}: {:?}", bounds(&s, curve));
    }
}

/// Moves object `id` right by `by`, which leaves it on the drawing area, and then checks that a move by `past`
/// more is refused and changes nothing.
fn check_edge_of_drawing_area(s: &mut Session, what: &str, id: NodeId, by: f64, past: f64) {
    s.execute("object.move", &json!({"ids": [id.0], "dx": by, "dy": 0})).unwrap_or_else(|e| panic!("{what}: {e}"));
    let on_area = s.doc().unwrap().doc.clone();
    let e = s.execute("object.move", &json!({"ids": [id.0], "dx": past, "dy": 0})).unwrap_err().to_string();
    assert_eq!(e, crate::OFF_DRAWING_AREA_ERR, "{what}");
    assert_eq!(s.doc().unwrap().doc, on_area, "{what}");
}

/// A symbol instance counts at the edge of the drawing area by the art it draws, and not by the square that
/// stands for it, and area type counts by its frame.
#[test]
fn symbol_art_and_type_frames_count_at_the_edge_of_the_drawing_area() {
    let mut s = symbol_session();
    let da = s.doc().unwrap().doc.drawing_area();
    // The art lies 200 to 300 pt to the right of the instance's origin, where the square is.
    let right = add_node(&mut s, |d| symbol_instance(d, "Art", Vec2::new(da.x1 - 250.0, 0.0)));
    check_edge_of_drawing_area(&mut s, "art past the right edge, its square on the area", right, 40.0, 20.0);
    let left = add_node(&mut s, |d| symbol_instance(d, "Art", Vec2::new(da.x0 - 250.0, 0.0)));
    check_edge_of_drawing_area(&mut s, "art across the left edge, its square off the area", left, -40.0, -20.0);

    // The letter stands at the left end of the frame.
    let area = json!({"x": da.x0, "y": 100, "text": "A", "size": 12, "area": {"width": 300, "height": 50}});
    let frame = NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
    check_edge_of_drawing_area(&mut s, "a type frame across the left edge", frame, -290.0, -20.0);
}

/// A pixel-aligned path counts at the edge of the drawing area where the pixel grid puts it. This area ends at
/// 8592, where a path that touches it is still on it.
#[test]
fn a_pixel_aligned_path_counts_at_the_edge_of_the_drawing_area_once_it_is_snapped() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 801, "height": 600})).unwrap();
    assert_eq!(s.doc().unwrap().doc.drawing_area().x1, 8592.0);
    let path = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let past = json!({"ids": [path.0], "dx": 8492.3, "dy": 0});
    assert_eq!(s.execute("object.move", &past).unwrap_err().to_string(), crate::OFF_DRAWING_AREA_ERR, "without the pixel grid");
    s.execute("object.setPixelAligned", &json!({"ids": [path.0], "on": true})).unwrap();
    check_edge_of_drawing_area(&mut s, "a pixel-aligned path", path, 8492.3, 0.6);
    assert_eq!(bounds(&s, path).x0, 8592.0);
}

/// `object.transformEach`, `addon.arrange.offset` and `addon.cutting.nest` reject moving on-canvas
/// objects completely outside the drawing area without modifying the document.
#[test]
fn transform_each_and_addons_reject_moving_off_drawing_area() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);
    let err = s.execute("object.transformEach", &json!({"moveH": 30_000.0})).unwrap_err().to_string();
    assert_eq!(err, crate::OFF_DRAWING_AREA_ERR);
    // A move past the limit of `moveH` with an on/off param of another type names that param.
    for key in ["reflectX", "random", "objects"] {
        let err = s.execute("object.transformEach", &json!({"moveH": 1e12, key: "yes"})).unwrap_err().to_string();
        assert!(err.contains(&format!("`{key}` must be true or false")), "{err}");
    }
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_len(&s), undo);

    // Arrange Offset: a gap that pushes the second object off the drawing area fails.
    let r2 = rect(&mut s, 200.0, 100.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [r.0, r2.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let err_offset = s.execute("addon.arrange.offset", &json!({"direction": "row", "gap": 9000.0})).unwrap_err().to_string();
    assert_eq!(err_offset, crate::OFF_DRAWING_AREA_ERR);
    assert_eq!(s.doc().unwrap().doc, before);

    // Nest Shapes: placing onto an artboard far off the drawing area rejects moving on-area objects off-area.
    s.execute("artboard.new", &json!({"x": 30_000.0, "y": 0.0, "width": 500.0, "height": 500.0})).unwrap();
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let err_nest = s.execute("addon.cutting.nest", &json!({"artboard": 1})).unwrap_err().to_string();
    assert_eq!(err_nest, crate::OFF_DRAWING_AREA_ERR);
    assert_eq!(s.doc().unwrap().doc, before);
}

/// `artboard.move`, `artboard.align` and `artboard.duplicate` refuse moving an on-canvas artboard
/// outside the drawing area, while an artboard already outside the area can still be moved.
#[test]
fn artboard_commands_guard_inside_to_outside_and_allow_moving_off_area() {
    let mut s = session();
    let before = s.doc().unwrap().doc.clone();

    // 1. `artboard.move` refuses moving an on-canvas artboard outside the drawing area:
    let err_move = s.execute("artboard.move", &json!({"index": 0, "dx": 20_000.0, "dy": 0.0})).unwrap_err().to_string();
    assert!(err_move.contains(crate::ARTBOARD_OFF_DRAWING_AREA_ERR), "{err_move}");
    assert_eq!(s.doc().unwrap().doc, before);

    // 2. `artboard.duplicate` refuses copying an on-canvas artboard outside the drawing area:
    let da = s.doc().unwrap().doc.drawing_area();
    s.execute("artboard.setProps", &json!({"index": 0, "x": da.x1 - 500.0, "y": 0.0, "width": 500.0, "height": 500.0})).unwrap();
    let before_dup = s.doc().unwrap().doc.clone();
    let err_dup = s.execute("artboard.duplicate", &json!({"index": 0, "side": "right"})).unwrap_err().to_string();
    assert!(err_dup.contains(crate::ARTBOARD_OFF_DRAWING_AREA_ERR), "{err_dup}");
    assert_eq!(s.doc().unwrap().doc, before_dup);

    // 3. `artboard.align` refuses aligning an on-canvas artboard to an off-area artboard:
    s.execute("artboard.new", &json!({"x": 30_000.0, "y": 0.0, "width": 500.0, "height": 500.0})).unwrap();
    let before_align = s.doc().unwrap().doc.clone();
    let err_align = s.execute("artboard.align", &json!({"index": 0, "horizontal": "left", "to": "artboard", "artboard": 1})).unwrap_err().to_string();
    assert!(err_align.contains(crate::ARTBOARD_OFF_DRAWING_AREA_ERR), "{err_align}");
    assert_eq!(s.doc().unwrap().doc, before_align);

    // 4. An artboard that already starts outside the drawing area is NOT stuck: it can be moved.
    s.execute("artboard.move", &json!({"index": 1, "dx": -1000.0, "dy": 0.0})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards[1].rect.x0, 29_000.0);
}

/// `artboard.setProps`, `artboard.fitToArt` and `artboard.fitToSelection` refuse to move an artboard off the
/// drawing area and leave the document as it was. An artboard outside it already moves freely, a new width alone
/// is no move, and an artboard wider than the drawing area gets the larger area of a Large Canvas.
#[test]
fn artboard_edits_and_fits_refuse_to_move_an_artboard_off_the_drawing_area() {
    let mut s = session();
    let da = s.doc().unwrap().doc.drawing_area();
    let refused = |s: &mut Session, cmd: &str, p: serde_json::Value| {
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(s));
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains(crate::ARTBOARD_OFF_DRAWING_AREA_ERR), "{cmd} {p}: {e}");
        assert_eq!(s.doc().unwrap().doc, before, "{cmd} {p}");
        assert_eq!(undo_len(s), undo, "{cmd} {p}");
    };
    refused(&mut s, "artboard.setProps", json!({"index": 0, "x": da.x1 - 100.0}));
    refused(&mut s, "artboard.setProps", json!({"index": 0, "y": -30_000, "width": 200}));

    // Art across the right edge, partly on the artboard, which fits it only by reaching past the edge.
    s.execute("artboard.setProps", &json!({"index": 0, "x": da.x1 - 400.0, "y": 0, "width": 300, "height": 300})).unwrap();
    let art = rect(&mut s, da.x1 - 200.0, 50.0, 400.0, 50.0);
    s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
    refused(&mut s, "artboard.fitToArt", json!({"index": 0}));
    refused(&mut s, "artboard.fitToSelection", json!({"index": 0}));

    s.execute("artboard.new", &json!({"x": 30_000, "y": 0, "width": 500, "height": 500})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "x": 40_000})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "width": 1000})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "x": -10_000, "width": 20_000})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.is_large_canvas());
    assert_eq!(doc.artboards.iter().map(|a| (a.rect.x0, a.rect.width())).collect::<Vec<_>>(), [(-10_000.0, 20_000.0), (40_000.0, 500.0)]);

    let mut batch = session();
    batch.execute("artboard.new", &json!({"x": da.x1 - 400.0, "y": 0, "width": 300, "height": 300})).unwrap();
    rect(&mut batch, 50.0, 50.0, 100.0, 100.0);
    rect(&mut batch, da.x1 - 200.0, 50.0, 400.0, 50.0);
    refused(&mut batch, "artboard.fitToArt", json!({"indices": [0, 1]}));
    let first = batch.doc().unwrap().doc.artboards[0].rect;
    batch.execute("artboard.fitToArt", &json!({"index": 0})).unwrap();
    assert_ne!(batch.doc().unwrap().doc.artboards[0].rect, first);
}

/// Several artboards copied together: when the copy of one of them would leave the drawing area, none
/// is copied and no undo step is recorded. A copy that stays on it goes through.
#[test]
fn artboards_copied_together_all_stay_on_the_drawing_area_or_none_is_copied() {
    let mut s = session();
    let da = s.doc().unwrap().doc.drawing_area();
    s.execute("artboard.new", &json!({"x": da.x1 - 600.0, "y": 0, "width": 500, "height": 500})).unwrap();
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let copy = |dx: f64| json!({"indices": [0, 1], "dx": dx, "dy": 0, "copy": true});
    let e = s.execute("artboard.move", &copy(200.0)).unwrap_err().to_string();
    assert!(e.contains(crate::ARTBOARD_OFF_DRAWING_AREA_ERR), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_len(&s), undo);
    s.execute("artboard.move", &copy(50.0)).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 4);
    assert_eq!(undo_len(&s), undo + 1);
}

/// `file.new` with 20 artboards of 612 × 792 centers the drawing area on the union of all 20
/// artboards so none of them fall outside the 16,383 pt drawing area.
#[test]
fn new_document_with_twenty_artboards_centers_drawing_area() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 612, "height": 792, "artboards": 20})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.artboards.len(), 20);
    assert_eq!(doc.canvas_center, Some(doc.artboards_center()));
    for (i, a) in doc.artboards.iter().enumerate() {
        assert!(doc.artboard_fits_drawing_area(a.rect), "artboard {i} {:?} must fit inside drawing area {:?}", a.rect, doc.drawing_area());
    }
}

/// An infinite canvas ignores the 16,383 pt drawing area bounds when moving art.
#[test]
fn infinite_canvas_allows_moving_art_past_drawing_area() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600, "canvas": "infinite"})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 100.0, "y": 100.0, "width": 50.0, "height": 50.0})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.move", &json!({"dx": 25_000.0, "dy": 0.0})).unwrap();
    let b = s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
    assert!((b.x0 - 25_100.0).abs() < 1e-6, "art moved past 16,383 pt on infinite canvas: {b:?}");
}

/// `object.align` rejects moving an on-area object completely outside the drawing area.
#[test]
fn align_rejects_moving_off_drawing_area() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.execute("artboard.new", &json!({"x": 20_000.0, "y": 0.0, "width": 500.0, "height": 500.0})).unwrap();
    let on_area = s.execute("shape.rectangle", &json!({"x": 100.0, "y": 100.0, "width": 50.0, "height": 50.0})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [on_area]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("object.align", &json!({"horizontal": "left", "to": "artboard", "artboard": 1})).unwrap_err().to_string();
    assert!(err.contains(crate::OFF_DRAWING_AREA_ERR), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// `artboard.rearrange` rejects pushing an on-area artboard completely outside the drawing area.
#[test]
fn rearrange_artboards_rejects_moving_off_drawing_area() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400, "artboards": 2})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("artboard.rearrange", &json!({"layout": "row", "spacing": 20_000.0, "moveArtwork": false})).unwrap_err().to_string();
    assert!(err.contains(crate::ARTBOARD_OFF_DRAWING_AREA_ERR), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// `object.stepAndRepeat` rejects copies that land completely outside the drawing area.
#[test]
fn step_and_repeat_rejects_placing_off_drawing_area() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 100.0, "y": 100.0, "width": 50.0, "height": 50.0})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let err = s.execute("object.stepAndRepeat", &json!({"rows": 1, "columns": 2, "gapX": 20_000.0})).unwrap_err().to_string();
    assert!(err.contains(crate::OFF_DRAWING_AREA_ERR), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);

    // A sheet outside the drawing area with room for one cell: the original does not move there.
    let sheet = json!({"x": 30_000, "y": 0, "width": 50, "height": 50});
    let err = s.execute("object.stepAndRepeat", &json!({"fill": true, "sheet": sheet})).unwrap_err().to_string();
    assert!(err.contains(crate::OFF_DRAWING_AREA_ERR), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Script `view.zoom` accepts values below 3.13% on a Large Canvas standard document.
#[test]
fn script_view_set_zoom_uses_large_canvas_range() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 20_000, "height": 1000})).unwrap();
    assert!(s.doc().unwrap().doc.is_large_canvas());
    let uid = s.doc().unwrap().uid;
    s.window_views = vec![(
        (uid, 1),
        crate::WindowView {
            center: craft_geom::Point::new(10_000.0, 500.0),
            zoom: 1.0,
            zoom_baseline: 1.0,
            rotation: 0.0,
            size: [800.0, 600.0],
            screen_mode: 0,
            canvas: vectorcraft_doc::CanvasKind::Standard,
        },
    )];
    let run = s
        .execute(
            "script.run",
            &json!({"source": "app.activeDocument.views[0].zoom = 0.01; vc.log(app.activeDocument.views[0].zoom);", "name": "t.js"}),
        )
        .unwrap();
    let got = run["log"][0].as_f64().unwrap_or(0.0);
    assert!((got - 0.01).abs() < 1e-6, "got {run:?}");
}

/// Importing a multi-page PDF centers the drawing area on the union of all imported artboards.
#[test]
fn multipage_pdf_import_recenters_drawing_area() {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 612, "height": 792, "artboards": 16})).unwrap();
    let pdf_bytes = vectorcraft_engine::cmd::fileio::encode(&src.doc().unwrap().doc, "pdf", &json!({})).unwrap();
    let imported = vectorcraft_pdf::import_with_report(&pdf_bytes, &vectorcraft_pdf::ImportOptions::default()).unwrap();
    let doc = imported.document;
    assert_eq!(doc.artboards.len(), 16);
    assert_eq!(doc.canvas_center, Some(doc.artboards_center()));
    for (i, a) in doc.artboards.iter().enumerate() {
        assert!(doc.artboard_fits_drawing_area(a.rect), "imported page {i} {:?} must fit inside {:?}", a.rect, doc.drawing_area());
    }
}

/// Converting an infinite canvas with far-apart artboards back to standard recenters the drawing area.
#[test]
fn infinite_to_standard_canvas_recenters_drawing_area() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600, "canvas": "infinite"})).unwrap();
    s.execute("artboard.new", &json!({"x": 30_000.0, "y": 0.0, "width": 800.0, "height": 600.0})).unwrap();
    s.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.is_large_canvas());
    assert_eq!(doc.canvas_center, Some(doc.artboards_center()));
    for (i, a) in doc.artboards.iter().enumerate() {
        assert!(doc.artboard_fits_drawing_area(a.rect), "artboard {i} {:?} must fit inside {:?}", a.rect, doc.drawing_area());
    }
}

/// `edit.undo` after a refused drag preview cancels the rejected interaction and undoes the earlier step.
#[test]
fn undo_succeeds_after_refused_drag_preview() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 100.0, "y": 100.0, "width": 50.0, "height": 50.0})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.execute("object.move", &json!({"dx": 20.0, "dy": 0.0})).unwrap();
    s.begin_interaction("Move").unwrap();
    assert!(s.preview("object.move", &json!({"dx": 25_000.0, "dy": 0.0})).is_err());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

/// A transform that gives one anchor of a path no finite place is refused, also for a path inside a group.
#[test]
fn a_transform_that_loses_an_anchor_is_refused() {
    for grouped in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let line = s.execute("path.create", &json!({"d": "M0 0L100 100"})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        if grouped {
            s.execute("object.group", &json!({})).unwrap();
        }
        let before = s.doc().unwrap().doc.clone();
        let refused = s.execute("object.transform", &json!({"matrix": [1e308, 1e308, -1e308, -1e308, 0, 0]}));
        assert!(refused.is_err(), "grouped {grouped}: {refused:?}");
        assert_eq!(s.doc().unwrap().doc, before, "grouped {grouped}");
    }
}

/// `path.setAnchors` with the geometry a live shape or a plain path has already records no undo step and
/// changes nothing.
#[test]
fn setting_the_anchors_a_path_has_records_no_undo_step() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 50, "height": 40})).unwrap()["id"].clone();
    let square = [[10, 20], [60, 20], [60, 60], [10, 60]].map(|[x, y]| json!({"x": x, "y": y}));
    let own = json!({"id": id, "subpaths": [{"anchors": square, "closed": true}]});
    let mut moved = own.clone();
    moved["subpaths"][0]["anchors"][0]["x"] = json!(5);
    let state = |s: &Session| (s.doc().unwrap().history.undo.len(), s.doc().unwrap().doc.clone());
    let live = state(&s);
    s.execute("path.setAnchors", &own).unwrap();
    assert_eq!(state(&s), live, "the live rectangle");
    s.execute("path.setAnchors", &moved).unwrap();
    let plain = state(&s);
    assert_eq!(plain.0, live.0 + 1);
    s.execute("path.setAnchors", &moved).unwrap();
    assert_eq!(state(&s), plain, "the plain path");
    // Selected anchors the path does not have leave the selection all the same, and the path with the last one.
    for (anchors, objects, left) in [(json!([[0, 1], [0, 99]]), 1, vec![(0, 1)]), (json!([[0, 99]]), 0, vec![])] {
        s.execute("select.anchors", &json!({"id": id, "anchors": anchors})).unwrap();
        s.execute("path.setAnchors", &moved).unwrap();
        let sel = &s.doc().unwrap().selection;
        assert_eq!((sel.objects.len(), sel.anchors.values().flatten().copied().collect::<Vec<_>>()), (objects, left), "{anchors}");
        assert_eq!(state(&s), plain, "{anchors}");
    }
}
