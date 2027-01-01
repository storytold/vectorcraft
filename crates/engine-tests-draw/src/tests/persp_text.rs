//! Type and symbols in perspective (projected, still type and symbol instances, Edit Text),
//! attachment bookkeeping (copy, paste, duplicate, Selection-tool moves, release) and drawing in
//! perspective (flare, spiral, polar grid, click-to-size dialogs).

use craft_geom::{Homography, Point, Rect, Shape};
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_tools::Mods;
use vectorcraft_tools::distort::perspective::{self as persp, Plane};

use crate::tests_persp_select::{attached, drag, grid, group_with_solid, images_and_paths, offset_group, persp_session, undo_len};
use crate::*;

/// Point type "HELLO" (48 pt) at (430, 400), attached to the right plane.
fn persp_text(s: &mut Session) -> NodeId {
    let r = s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    id
}

fn node(s: &Session, id: NodeId) -> vectorcraft_doc::Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// The art the renderer and exporters draw for `id` (its outlines, projected).
fn drawn_bounds(s: &Session, id: NodeId) -> Rect {
    let n = node(s, id);
    vectorcraft_render::effects::reshape(None, &n, None).unwrap().geometric_bounds().unwrap()
}

#[test]
fn type_in_perspective_is_projected_and_stays_type() {
    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::Text(_)), "still type");
    assert_eq!(attached(&s, id), Some((Plane::Right, 0.0)));
    let h = n.projection().expect("drawn through a projection");
    // Really foreshortened: the right plane recedes to the right, so the letters' far end is
    // shorter than their near end.
    let out = vectorcraft_render::effects::reshape(None, &n, None).unwrap();
    let mut pts = vec![];
    out.walk(&mut |c| {
        if let Some(p) = c.path_data() {
            pts.extend(p.anchors().map(|(_, _, a)| a.p));
        }
    });
    let b = drawn_bounds(&s, id);
    let near: Vec<&Point> = pts.iter().filter(|p| p.x < b.x0 + 0.2 * b.width()).collect();
    let far: Vec<&Point> = pts.iter().filter(|p| p.x > b.x1 - 0.2 * b.width()).collect();
    let span = |v: &[&Point]| v.iter().map(|p| p.y).fold(f64::MIN, f64::max) - v.iter().map(|p| p.y).fold(f64::MAX, f64::min);
    assert!(span(&far) < span(&near) * 0.97, "far {} near {}", span(&far), span(&near));
    // Bounds, hit testing and the selection box follow the drawn type.
    let gb = n.geometric_bounds().unwrap();
    assert!((gb.x0 - b.x0).abs() < 12.0 && (gb.x1 - b.x1).abs() < 12.0, "{gb:?} {b:?}");
    let hit = vectorcraft_doc::hit::hit_test(&s.doc().unwrap().doc, b.center(), Default::default()).unwrap();
    assert_eq!(hit.leaf, id);
    let _ = h;
}

/// A Type click and drag use the caret and range shown on the perspective plane.
#[test]
fn the_type_tool_places_the_caret_and_selects_in_projected_point_type() {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    s.execute("perspective.transform", &json!({"ids": [id.0], "matrix": [1, 0, 0, 1, 520, 0]})).unwrap();
    // The grid uses highlight quads for its own controls.
    s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    let projected = node(&s, id);
    let NodeKind::Text(t) = &projected.kind else { panic!("type") };
    let h = projected.projection().unwrap();
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let page = |p| h.apply(t.xf * p).unwrap();
    let caret = |byte| {
        let (a, b) = vectorcraft_text::caret_position(&layout, byte);
        (page(a), page(b))
    };
    let at = |byte| {
        let (a, b) = caret(byte);
        Point::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5)
    };
    let start = at(0);
    assert!(start.x > t.bounds().unwrap().x1, "the projected start is beyond the end of the flat label");

    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, start.x, start.y), v).unwrap();
    }
    assert_eq!(s.tool_options()["editing"], id.0);
    assert_eq!(s.tool_options()["caret"], 0, "the projected start places the caret before the first character");
    let (a, b) = caret(0);
    let (ime_a, ime_b) = s.tool_ime_caret(v).unwrap();
    assert!(ime_a.distance(a) < 1e-6 && ime_b.distance(b) < 1e-6, "the system text editor follows the projected caret");
    assert!(
        s.overlays(v).iter().any(|mark| matches!(mark, Overlay::TextCaret { a: p, b: q, .. } if p.distance(a) < 1e-6 && q.distance(b) < 1e-6)),
        "the caret is drawn where the projected text is edited"
    );

    for (kind, p) in [(PointerKind::Down, at(1)), (PointerKind::Drag, at(3)), (PointerKind::Up, at(3))] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
    }
    let options = s.tool_options();
    assert_eq!((options["start"].as_u64(), options["end"].as_u64()), (Some(1), Some(3)));
    let expected = vectorcraft_text::selection_quads(&layout, 1, 3);
    let shown: Vec<_> = s
        .overlays(v)
        .into_iter()
        .filter_map(|mark| match mark {
            Overlay::TextSelection { quad } => Some(quad),
            _ => None,
        })
        .collect();
    assert!(!expected.is_empty());
    assert_eq!(shown, expected.iter().map(|quad| quad.map(page)).collect::<Vec<_>>());
    s.tool_typed_text("X", v).unwrap();
    let after = node(&s, id);
    let NodeKind::Text(t) = &after.kind else { panic!("type") };
    assert_eq!(t.plain_text(), "HXLO");
    assert!(after.projection().is_some());
}

fn editing_projected_point_type() -> (Session, NodeId, Homography, ViewInfo) {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    let projected = node(&s, id);
    let NodeKind::Text(t) = &projected.kind else { panic!("type") };
    let h = projected.projection().unwrap();
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let (a, b) = vectorcraft_text::caret_position(&layout, 0);
    let p = h.apply(t.xf * a.midpoint(b)).unwrap();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
    }
    (s, id, h, v)
}

#[test]
fn projected_point_type_draws_the_marked_text_and_active_clause_on_the_plane() {
    use vectorcraft_tools::Overlay;

    let (mut s, id, h, v) = editing_projected_point_type();
    s.tool_preedit("AB", Some(1..2), v).unwrap();
    let preview = node(&s, id);
    let NodeKind::Text(t) = &preview.kind else { panic!("type") };
    assert_eq!(t.plain_text(), "ABHELLO");
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let page = |p| h.apply(t.xf * p).unwrap();
    let (a, b) = vectorcraft_text::caret_position(&layout, 1);
    assert_eq!(s.tool_ime_caret(v), Some((page(a), page(b))));
    let marks = s.overlays(v);
    let underline_width = |start| {
        let quads = vectorcraft_text::selection_quads(&layout, start, 2);
        let [q] = quads.as_slice() else { panic!("one underline for this range") };
        let expected = craft_geom::Line::new(page(q[3]), page(q[2])).to_path(0.1);
        marks
            .iter()
            .find_map(|mark| match mark {
                Overlay::Path { path, width, .. } if *path == expected => Some(*width),
                _ => None,
            })
            .expect("underline follows the projected text range")
    };
    assert!(underline_width(1) > underline_width(0), "the active clause has a thicker underline");
}

#[test]
fn projected_point_type_places_a_collapsed_ime_caret_inside_marked_text() {
    use vectorcraft_tools::Overlay;

    let (mut s, id, h, v) = editing_projected_point_type();
    s.tool_preedit("AB", Some(1..1), v).unwrap();
    let preview = node(&s, id);
    let NodeKind::Text(t) = &preview.kind else { panic!("type") };
    assert_eq!(t.plain_text(), "ABHELLO");
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let caret = |byte| {
        let (a, b) = vectorcraft_text::caret_position(&layout, byte);
        (h.apply(t.xf * a).unwrap(), h.apply(t.xf * b).unwrap())
    };
    let (a, b) = caret(1);
    assert_ne!((a, b), caret(2), "the interior caret is distinct from the end of the marked text");
    assert_eq!(s.tool_ime_caret(v), Some((a, b)));
    assert!(s.overlays(v).iter().any(|mark| matches!(mark, Overlay::TextCaret { a: p, b: q, .. } if *p == a && *q == b)));
}

#[test]
fn projected_point_type_skips_a_direction_tick_without_its_caret() {
    use vectorcraft_tools::Overlay;

    let (mut s, _) = persp_session();
    let text = "abc שלום";
    let at = text.find('ש').unwrap();
    let id = s.execute("text.create", &json!({"x": 430, "y": 400, "text": text, "size": 48})).unwrap()["id"].as_u64().unwrap();
    s.execute("perspective.attach", &json!({"ids": [id], "plane": "right"})).unwrap();
    s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id, "anchor": at, "caret": at}));
    let marks = |s: &mut Session| s.overlays(v).into_iter().filter(|mark| matches!(mark, Overlay::TextCaret { .. })).count();
    assert_eq!(marks(&mut s), 3, "both caret strokes and the direction tick are visible");

    let text = node(&s, NodeId(id));
    let NodeKind::Text(t) = &text.kind else { panic!("type") };
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let (top, bottom) = vectorcraft_text::caret_position(&layout, at);
    let horizon = Homography([[40.0, 0.0, 0.0], [0.0, 40.0, 0.0], [0.0, -1.0, (t.xf * bottom).y]]);
    assert!(horizon.apply(t.xf * top).is_some() && horizon.apply(t.xf * bottom).is_none());
    let doc = &mut s.doc_mut().unwrap().doc;
    let mut extras = std::sync::Arc::make_mut(doc).node_mut(NodeId(id)).unwrap().extras_mut();
    extras.perspective.as_deref_mut().unwrap().projection = Some(horizon.to_array());
    drop(extras);
    assert!(s.tool_ime_caret(v).is_none());
    assert_eq!(marks(&mut s), 0, "the tick does not appear by itself");
}

#[test]
fn projected_point_type_skips_a_drag_and_caret_at_the_projection_horizons() {
    use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    // This projection has its inverse horizon at canvas x = 2048.
    let h = Homography([[1.0, 0.0, 512.0], [0.0, 1.0, 0.0], [1.0 / 2048.0, 0.0, 1.0]]);
    let set_projection = |s: &mut Session, h: Homography| {
        let doc = &mut s.doc_mut().unwrap().doc;
        let mut extras = std::sync::Arc::make_mut(doc).node_mut(id).unwrap().extras_mut();
        extras.perspective.as_deref_mut().unwrap().projection = Some(h.to_array());
    };
    set_projection(&mut s, h);
    let projected = node(&s, id);
    let NodeKind::Text(t) = &projected.kind else { panic!("type") };
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let (a, b) = vectorcraft_text::caret_position(&layout, 0);
    let p = h.apply(t.xf * a.midpoint(b)).unwrap();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, p.x, p.y), v).unwrap();
    assert_eq!(s.tool_options()["editing"], id.0);
    assert_eq!(s.tool_options()["caret"], 0);
    let horizon = Point::new(2048.0, p.y);
    assert!(h.inverse().unwrap().apply(horizon).is_none());
    s.pointer(&PointerEvent::new(PointerKind::Drag, horizon.x, horizon.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, horizon.x, horizon.y), v).unwrap();
    assert_eq!(s.tool_options()["caret"], 0, "an unmappable drag leaves the caret at its last valid position");

    let end = t.plain_text().len();
    let (a, _) = vectorcraft_text::caret_position(&layout, end);
    let x = (t.xf * a).x;
    let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, -x]]);
    assert!(h.apply(t.xf * a).is_none());
    set_projection(&mut s, h);
    s.set_tool_option("select", &json!({"start": end, "end": end}));
    assert!(s.tool_ime_caret(v).is_none(), "there is no finite caret for the system text editor");
    assert!(!s.overlays(v).iter().any(|mark| matches!(mark, Overlay::TextCaret { .. })));
    s.set_tool_option("select", &json!({"start": 0, "end": end}));
    assert!(!s.overlays(v).iter().any(|mark| matches!(mark, Overlay::TextSelection { .. })));
    s.tool_preedit("AB", Some(0..2), v).unwrap();
    assert!(s.tool_composing());
    let preview = node(&s, id);
    let NodeKind::Text(t) = &preview.kind else { panic!("type") };
    assert_eq!(t.plain_text(), "AB");
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let quads = vectorcraft_text::selection_quads(&layout, 0, 2);
    let [q] = quads.as_slice() else { panic!("one underline for the marked text") };
    let (left, right) = (t.xf * q[3], t.xf * q[2]);
    for (on_horizon, finite, slope) in [(left, right, 1.0), (right, left, -1.0)] {
        let h = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [slope, 0.0, -slope * on_horizon.x]]);
        assert!(h.apply(on_horizon).is_none() && h.apply(finite).is_some(), "exactly one underline endpoint is on the horizon");
        set_projection(&mut s, h);
        assert!(!s.overlays(v).iter().any(|mark| matches!(mark, Overlay::Path { color: [0, 0, 0], .. })));
    }
}

#[test]
fn type_in_perspective_exports_projected_outlines() {
    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    let b = drawn_bounds(&s, id);
    let doc = s.doc().unwrap().doc.clone();
    let svg = vectorcraft_svg::export(&doc, &Default::default());
    assert!(!svg.contains("HELLO"), "no flat text in the SVG");
    let pdf = vectorcraft_render::effects::bake_document(&doc).unwrap();
    let baked = pdf.node(id).unwrap();
    assert!(!matches!(baked.kind, NodeKind::Text(_)));
    let bb = baked.geometric_bounds().unwrap();
    assert!((bb.x0 - b.x0).abs() < 1e-6 && (bb.y1 - b.y1).abs() < 1e-6, "{bb:?} {b:?}");
}

#[test]
fn type_in_perspective_in_a_group_with_a_geometry_effect_exports_projected() {
    let (mut s, rect) = persp_session();
    let id = persp_text(&mut s);
    let b = drawn_bounds(&s, id);
    s.execute("select.set", &json!({"ids": [rect.0, id.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    // Offset Path 0 on the group leaves every path as it is.
    s.execute("effect.apply", &json!({"effect": "path.offsetPath", "params": {"offset": 0}})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let baked = vectorcraft_render::effects::bake_document(&doc).unwrap();
    let bb = baked.node(id).unwrap().geometric_bounds().unwrap();
    assert!((bb.x0 - b.x0).abs() < 1e-6 && (bb.y1 - b.y1).abs() < 1e-6, "{bb:?} {b:?}");
}

/// Convert All Text to Outlines outlines type on a perspective plane as it is drawn there, not flat.
#[test]
fn flattening_type_in_perspective_to_outlines_keeps_it_on_its_plane() {
    let (mut s, rect) = persp_session();
    s.execute("edit.clear", &json!({"ids": [rect.0]})).unwrap();
    let id = persp_text(&mut s);
    let baked = vectorcraft_render::effects::bake_document(&s.doc().unwrap().doc).unwrap();
    let drawn = baked.node(id).unwrap().geometric_bounds().unwrap();
    let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0], "textToOutlines": true})).unwrap();
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1, "{r}");
    let out = node(&s, NodeId(ids[0].as_u64().unwrap()));
    let mut text = false;
    out.walk(&mut |c| text |= matches!(c.kind, NodeKind::Text(_)));
    assert!(!text, "outlined");
    let got = out.geometric_bounds().unwrap();
    let near =
        (got.x0 - drawn.x0).abs() < 1e-6 && (got.y0 - drawn.y0).abs() < 1e-6 && (got.x1 - drawn.x1).abs() < 1e-6 && (got.y1 - drawn.y1).abs() < 1e-6;
    assert!(near, "{got:?} drawn {drawn:?}");
}

/// Type on a perspective plane that clips keeps clipping by the region the canvas clips by once its
/// outlines replace it; in a group that clips, too, where the art is opaque and stays objects.
#[test]
fn flattening_clipping_type_in_perspective_keeps_the_region_it_clips_to() {
    use vectorcraft_render::effects::clip_outline;

    for (nested, opacity) in [(false, 100), (true, 100), (false, 50)] {
        let (mut s, rect) = persp_session();
        s.execute("edit.clear", &json!({"ids": [rect.0]})).unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 400, "y": 250, "width": 300, "height": 250})).unwrap()["id"].as_u64().unwrap();
        let mut clip = persp_text(&mut s).0;
        if nested {
            s.execute("select.set", &json!({"ids": [clip]})).unwrap();
            clip = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        }
        let mask = s.execute("object.clippingMask.make", &json!({"ids": [art, clip]})).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.set", &json!({"ids": [art], "opacity": opacity})).unwrap();
        let want = clip_outline(&node(&s, NodeId(clip))).unwrap().0.bounding_box();
        let r = s.execute("object.flattenTransparency", &json!({"ids": [mask], "textToOutlines": true})).unwrap();
        let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
        out.walk(&mut |c| assert!(!matches!(c.kind, NodeKind::Text(_)), "outlined"));
        // Opaque art keeps its clip group; transparent art becomes the regions inside the clip.
        let got = if opacity == 100 { clip_outline(&out).unwrap().0.bounding_box() } else { out.geometric_bounds().unwrap() };
        let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(off.iter().all(|d| d.abs() < 0.01), "nested {nested}, opacity {opacity}: {got:?}, clipped to {want:?}");
    }
}

/// The anchors of the paths under `n`, in paint order.
fn path_points(n: &vectorcraft_doc::Node) -> Vec<Point> {
    let mut pts = vec![];
    n.walk(&mut |c| {
        if let NodeKind::Path { path, .. } = &c.kind {
            pts.extend(path.anchors().map(|(_, _, a)| a.p));
        }
    });
    pts
}

/// The art the canvas draws for `id`, then `command` on it alone: the anchors of both are at the
/// same places. Returns the group of outlines.
fn outlined_as_drawn(s: &mut Session, id: NodeId, command: &str) -> vectorcraft_doc::Node {
    let doc = s.doc().unwrap().doc.clone();
    let drawn = path_points(&vectorcraft_render::effects::reshape(Some(&doc), &node(s, id), None).unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute(command, &json!({})).unwrap();
    let selected = s.doc().unwrap().selection.objects.clone();
    assert_eq!(selected.len(), 1, "{command}");
    let out = node(s, selected[0]);
    out.walk(&mut |c| assert!(!matches!(c.kind, NodeKind::Text(_)), "{command}: outlined"));
    let got = path_points(&out);
    assert_eq!(got.len(), drawn.len(), "{command}");
    assert!(got.iter().zip(&drawn).all(|(a, b)| a.distance(*b) < 1e-6), "{command}: the outlines are where the type was drawn");
    out
}

/// Create Outlines and Expand put the outlines where the type is drawn, a path for each glyph, on
/// the plane the type was attached to, in one undo step.
#[test]
fn outlining_type_in_perspective_keeps_it_on_its_plane() {
    for command in ["type.createOutlines", "object.expand"] {
        let (mut s, _) = persp_session();
        let id = persp_text(&mut s);
        let before = node(&s, id);
        let undo = undo_len(&s);
        let out = outlined_as_drawn(&mut s, id, command);
        assert_eq!(out.children().unwrap().len(), "HELLO".len(), "{command}: a path for each glyph");
        assert_eq!(attached(&s, out.id), Some((Plane::Right, 0.0)), "{command}");
        assert_eq!(undo_len(&s), undo + 1, "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, id), before, "{command}");
    }
}

/// Type on a plane that is hidden or locked in a selected group stays so as outlines on the plane.
#[test]
fn outlining_grouped_type_in_perspective_keeps_it_hidden_or_locked() {
    for (visible, locked) in [(false, false), (true, true)] {
        let (mut s, rect) = persp_session();
        let id = persp_text(&mut s);
        s.execute("select.set", &json!({"ids": [rect.0, id.0]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        (n.visible, n.locked) = (visible, locked);
        assert!(n.projection().is_some(), "drawn on the plane");
        let r = s.execute("type.createOutlines", &json!({})).unwrap();
        let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
        assert_eq!((out.visible, out.locked), (visible, locked));
        assert_eq!(attached(&s, out.id), Some((Plane::Right, 0.0)));
    }
}

/// Type released from the grid is still drawn in perspective: its outlines are too, on no plane.
#[test]
fn outlining_type_released_from_the_grid_keeps_its_look() {
    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    s.execute("perspective.release", &json!({"ids": [id.0]})).unwrap();
    let out = outlined_as_drawn(&mut s, id, "type.createOutlines");
    assert!(out.extras().perspective.is_none());
}

/// Geometry effects of type in perspective reshape the flat type before the projection: the outlines
/// have them applied, and the group keeps the raster effects. Roughen draws each glyph by its place
/// in the run's path.
#[test]
fn outlining_type_in_perspective_applies_its_geometry_effects_before_the_projection() {
    for (effect, params) in [("warp.arc", json!({"bend": 60})), ("distort.roughen", json!({"size": 5}))] {
        let (mut s, _) = persp_session();
        let id = persp_text(&mut s);
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": effect, "params": params})).unwrap();
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": {}})).unwrap();
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.zigZag", "params": {}})).unwrap();
        s.execute("effect.setParams", &json!({"ids": [id.0], "index": 2, "params": {}, "visible": false})).unwrap();
        let out = outlined_as_drawn(&mut s, id, "type.createOutlines");
        let effects: Vec<_> = out.appearance.effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(effects, ["stylize.dropShadow"], "{effect} is applied, the hidden effect dropped, the shadow stays live");
    }
}

/// Both commands refuse incomplete geometry baking and keep the editable type and its history.
#[test]
fn outlining_type_in_perspective_refuses_geometry_over_budget() {
    for command in ["type.createOutlines", "object.expand"] {
        let (mut s, _) = persp_session();
        let id = persp_text(&mut s);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        // Each effect can request 1000 copies. Scaling the second set exhausts the line budget
        // well before building the million copies that the two effects request together.
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let n = doc.node_mut(id).unwrap();
        for params in [json!({"copies": 1000, "moveH": 1}), json!({"copies": 1000, "scaleH": 10000, "scaleV": 10000})] {
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        }
        let before = (node(&s, id), undo_len(&s));
        let error = s.execute(command, &json!({})).unwrap_err();
        assert!(
            matches!(error, EngineError::Other(message) if message.starts_with("Create Outlines: Perspective geometry effects")),
            "{command} must refuse incomplete geometry"
        );
        assert_eq!((node(&s, id), undo_len(&s)), before, "{command}: the document and history are unchanged");
    }
}

/// Run outlines are prepared before the perspective effect can reshape them.
#[test]
fn outlining_perspective_text_refuses_an_incomplete_character_stroke() {
    use vectorcraft_color::{Color, Paint};

    for command in ["type.createOutlines", "object.expand"] {
        let (mut s, _) = persp_session();
        let id = persp_text(&mut s);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let n = doc.node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.xf *= craft_geom::Affine::scale_non_uniform(1.1, 0.9);
        // Stack identical glyphs so the inside-alignment Boolean hits the overlap budget.
        // Even if the stroke body cleans successfully, clipping it uses the original contours.
        let run = &mut t.runs[0];
        run.text = "H".into();
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let advance = layout.glyphs[0].advance;
        let run = &mut t.runs[0];
        run.style.tracking = -1000.0 * advance / run.style.size;
        run.text = "H".repeat(4096);
        run.style.stroke = Paint::solid(Color::BLACK);
        run.style.stroke_width = 2.0;
        run.style.stroke_align = vectorcraft_doc::StrokeAlign::Inside;
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "warp.arc".into(), params: json!({"bend": 20}), visible: true });
        let before = (node(&s, id), undo_len(&s));
        use vectorcraft_render::effects;
        assert!(effects::try_live_outlines(|| effects::outline_text(&before.0)).is_err(), "fixture must exceed the stroke cleanup budget");

        let error = s.execute(command, &json!({})).unwrap_err();
        assert!(
            matches!(error, EngineError::Other(message) if message.starts_with("Create Outlines: Perspective geometry effects")),
            "{command} must refuse incomplete projected strokes"
        );
        assert_eq!((node(&s, id), undo_len(&s)), before, "{command}: the document and history are unchanged");
    }
}

/// A 3D effect is drawn from flat outlines, which type in perspective keeps with the live effect.
#[test]
fn outlining_type_in_perspective_keeps_its_flat_3d_profile() {
    for (effect, params) in [("threeD.extrude", json!({"depth": 20.0})), ("threeD.revolve", json!({}))] {
        let (mut s, _) = persp_session();
        let id = persp_text(&mut s);
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": effect, "params": params})).unwrap();
        let span = |n: &vectorcraft_doc::Node| path_points(n).into_iter().map(|p| Rect::from_points(p, p)).reduce(|a, b| a.union(b)).unwrap();
        let flat = span(&vectorcraft_render::effects::outline_text(&node(&s, id)).unwrap());
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let r = s.execute("type.createOutlines", &json!({})).unwrap();
        let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
        let got = span(&out);
        let off = [got.x0 - flat.x0, got.y0 - flat.y0, got.x1 - flat.x1, got.y1 - flat.y1];
        assert!(off.iter().all(|d| d.abs() < 1e-6), "{effect}: {got:?}, flat {flat:?}");
        let effects: Vec<_> = out.appearance.effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(effects, [effect]);
    }
}

/// A glyph drawn as a bitmap becomes an image whose pixels the document holds, under a key of its
/// own when other pixels have that key.
#[test]
fn outlining_warped_bitmap_glyphs_in_perspective_keeps_their_pixels() {
    let _fonts = crate::adding_fonts();
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_LARGE, COLOUR_PPEM, colour_bitmap_family, colour_bitmap_font, solid_png};
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
    let (mut s, _) = persp_session();
    let glyph = vectorcraft_doc::ImageBlob::png(solid_png(COLOUR_PPEM.into(), COLOUR_LARGE));
    let taken = glyph.content_key();
    let other = vectorcraft_doc::ImageBlob::png(solid_png(4, [0, 255, 0, 255]));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.insert(taken.clone(), other.clone());
    let r = s
        .execute("text.create", &json!({"x": 430, "y": 400, "text": format!("{COLOUR_CHAR}F"), "size": 32, "font": colour_bitmap_family(false)}))
        .unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("perspective.attach", &json!({"ids": [id], "plane": "right"})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id], "effect": "warp.arc", "params": {"bend": 60}})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let mut images = 0;
    d.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            images += 1;
            assert!(im.pixels.is_none(), "the document holds the pixels");
            assert_ne!(im.key, taken);
            assert_eq!(d.images[&im.key].bytes, glyph.bytes);
        }
    });
    assert!(images > 0, "the outlined bitmap glyph");
    assert_eq!(d.images[&taken].bytes, other.bytes);
}

/// The effect of an own fill of type in perspective keeps its place: a random Transform with its
/// options moves the fill as the canvas draws it, and Offset Path stays live on the projected path.
#[test]
fn outlining_type_in_perspective_keeps_the_effects_of_its_own_fills_as_drawn() {
    let transform = json!({"moveH": 40, "random": true, "patterns": true});
    for (effect, params, live) in [("distort.transform", transform, false), ("path.offsetPath", json!({"offset": 3}), true)] {
        let (mut s, _) = persp_session();
        let id = persp_text(&mut s);
        s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
        let item = node(&s, id).appearance.items.len() - 1;
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": effect, "params": params, "item": item})).unwrap();
        assert!(vectorcraft_render::effects::has_geometry(node(&s, id).appearance.items[item].effects()), "the fill has {effect}");
        let out = outlined_as_drawn(&mut s, id, "type.createOutlines");
        let mut stays = false;
        out.walk(&mut |c| stays |= c.appearance.items.iter().any(|i| vectorcraft_render::effects::has_geometry(i.effects())));
        assert_eq!(stays, live, "{effect}");
    }
}

/// A random Transform that only moves the fill of type in perspective moves it by the type's id,
/// with its flag stored as a boolean or as a number.
#[test]
fn outlining_type_in_perspective_keeps_where_a_random_transform_moved_its_fill() {
    use vectorcraft_render::effects::preview::bounds_of;

    for random in [json!(true), json!(1)] {
        let (mut s, _) = persp_session();
        let id = persp_text(&mut s);
        s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let params = json!({"moveH": 400, "moveV": 400, "random": random});
        let fill = doc.node_mut(id).unwrap().appearance.items.last_mut().unwrap();
        fill.effects_mut().push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let drawn = bounds_of(&s.doc().unwrap().doc, &[id], true).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let r = s.execute("type.createOutlines", &json!({})).unwrap();
        let out = NodeId(r["ids"][0].as_u64().unwrap());
        let got = bounds_of(&s.doc().unwrap().doc, &[out], true).unwrap();
        let off = (got.origin() - drawn.origin()).hypot() + (got.size() - drawn.size()).to_vec2().hypot();
        assert!(off < 0.01, "random {random}: {got:?}, drawn {drawn:?}");
    }
}

/// An inline graphic in type in perspective becomes an instance of its symbol drawn on the plane.
#[test]
fn outlining_type_in_perspective_puts_its_inline_graphics_on_the_plane() {
    let span = |n: &vectorcraft_doc::Node| path_points(n).into_iter().map(|p| Rect::from_points(p, p)).reduce(|a, b| a.union(b)).unwrap();
    // Where the instances are on the plane, without and with a Transform effect that moves, copies
    // or turns the type (the canvas turns it about the center of its letters).
    let cases = [None, Some(json!({"moveH": 10})), Some(json!({"moveH": 10, "copies": 1})), Some(json!({"rotate": 30}))];
    let placed = cases.map(|params| {
        let (mut s, rect) = persp_session();
        s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
        let id = persp_text(&mut s);
        s.execute("text.insertInline", &json!({"id": id.0, "at": 0, "symbol": "Box"})).unwrap();
        if let Some(params) = &params {
            s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": params})).unwrap();
        }
        let center = vectorcraft_render::effects::outline_text(&node(&s, id)).unwrap().geometric_bounds().unwrap().center();
        let h = node(&s, id).projection().unwrap();
        let letters = span(&vectorcraft_render::effects::reshape(None, &node(&s, id), None).unwrap());
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let r = s.execute("type.createOutlines", &json!({})).unwrap();
        let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
        let got = span(&out);
        let off = (got.origin() - letters.origin()).hypot() + (got.size() - letters.size()).to_vec2().hypot();
        assert!(off < 0.01, "{params:?}: {got:?}, drawn {letters:?}");
        let mut instances = vec![];
        out.walk(&mut |c| {
            if let NodeKind::SymbolInstance { xf, .. } = &c.kind {
                assert_eq!(c.projection(), Some(h), "{params:?}: drawn on the plane");
                instances.push(xf.translation());
            }
        });
        (instances, center)
    });
    let [(still, _), (moved, _), (copied, _), (turned, center)] = &placed;
    assert_eq!([still.len(), moved.len(), copied.len(), turned.len()], [1, 1, 2, 1]);
    for (at, want) in [(moved[0], 10.0), (copied[0], 10.0), (copied[1], 0.0)] {
        let by = at - still[0];
        assert!((by - craft_geom::Vec2::new(want, 0.0)).hypot() < 1e-6, "the instances move with the type: {placed:?}");
    }
    let turn = craft_geom::Affine::rotate_about(-30f64.to_radians(), *center);
    assert!(turned[0].to_point().distance(turn * still[0].to_point()) < 1e-6, "the instance turns with the letters");
}

/// Create Outlines of type in perspective keeps the shadow that each copy of its Transform effect
/// carries on that copy, with the copy of the type's inline graphic an instance on the plane.
#[test]
fn outlining_type_in_perspective_keeps_the_shadow_of_each_copy() {
    let (mut s, rect) = persp_session();
    s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
    let id = persp_text(&mut s);
    s.execute("text.insertInline", &json!({"id": id.0, "at": 2, "symbol": "Box"})).unwrap();
    let shadow = json!({"x": 10, "y": 0, "blur": 4});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": shadow})).unwrap();
    let copies = json!({"scaleH": 200, "scaleV": 200, "moveV": 80, "copies": 1});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": copies})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    assert!(out.appearance.effects.is_empty(), "no effect is left around both: {:?}", out.appearance.effects);
    let (mut offsets, mut instances) = (vec![], 0);
    out.walk(&mut |c| {
        offsets.extend(c.appearance.effects.iter().filter(|e| e.id == "stylize.dropShadow").map(|e| e.params["x"].as_f64().unwrap()));
        instances += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. }) && c.projection().is_some());
    });
    assert_eq!(offsets.len(), 2, "{offsets:?}");
    assert!((offsets[0] - 20.0).abs() < 1e-9 && (offsets[1] - 10.0).abs() < 1e-9, "the copy's, then the type's: {offsets:?}");
    assert_eq!(instances, 2, "the graphic and its copy are on the plane");
}

/// Letters beside an inline graphic, in one run or two, are copied and roughened as the canvas draws
/// them, and each copy has the graphic, roughened with them.
#[test]
fn outlining_type_in_perspective_roughens_copied_letters_with_inline_graphics_as_drawn() {
    for at in [0, 2] {
        let (mut s, rect) = persp_session();
        s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
        let id = persp_text(&mut s);
        s.execute("text.insertInline", &json!({"id": id.0, "at": at, "symbol": "Box"})).unwrap();
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": {"moveH": 10, "copies": 1}})).unwrap();
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.roughen", "params": {"size": 5}})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let drawn = vectorcraft_render::effects::reshape(Some(&doc), &node(&s, id), None).unwrap();
        assert_eq!(split_inlines(&drawn).1.len(), 2, "the canvas draws both copies of the graphic at {at}");
        let out = outlined_as_drawn(&mut s, id, "type.createOutlines");
        let mut instances = 0;
        out.walk(&mut |c| instances += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
        assert_eq!(instances, 0, "the graphics are roughened paths at {at}");
    }
}

/// Create Outlines and Expand bend the inline graphic of warped type in perspective with its
/// letters, as the canvas draws it, and leave no mark of inline art on the objects they make. A
/// hidden Warp leaves the graphic a symbol instance on the plane.
#[test]
fn outlining_warped_type_in_perspective_bends_its_inline_graphic() {
    for command in ["type.createOutlines", "object.expand"] {
        let (mut s, rect) = persp_session();
        s.execute("paint.setStroke", &json!({"ids": [rect.0], "none": true})).unwrap();
        s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
        let id = persp_text(&mut s);
        s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Box", "shift": 80})).unwrap();
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "warp.arc", "params": {"bend": 60}})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let drawn = vectorcraft_render::effects::reshape(Some(&doc), &node(&s, id), None).unwrap();
        let (_, graphics) = split_inlines(&drawn);
        let [graphic] = graphics.as_slice() else { panic!("{command}: the canvas draws one graphic: {graphics:?}") };
        let bent = path_points(graphic);
        assert!(!bent.is_empty(), "{command}: the graphic has paths");
        let out = outlined_as_drawn(&mut s, id, command);
        let got = path_points(&out);
        for p in &bent {
            assert!(got.iter().any(|q| q.distance(*p) < 1e-6), "{command}: {p:?} of the bent graphic in the outlines");
        }
        let mut symbol_ids = std::collections::HashSet::new();
        s.doc().unwrap().doc.symbols.iter().for_each(|sym| sym.art.walk(&mut |c| _ = symbol_ids.insert(c.id)));
        out.walk(&mut |c| {
            assert!(!matches!(c.kind, NodeKind::SymbolInstance { .. }), "{command}: no instance of the graphic");
            assert!(!c.extras().inline_art, "{command}: no mark of inline art");
            assert!(!symbol_ids.contains(&c.id), "{command}: {:?} has an id of the symbol's art", c.id);
        });
    }
    let (mut s, rect) = persp_session();
    s.execute("paint.setStroke", &json!({"ids": [rect.0], "none": true})).unwrap();
    s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
    let id = persp_text(&mut s);
    s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Box", "shift": 80})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "warp.arc", "params": {"bend": 60}})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(id).unwrap().appearance.effects.iter_mut().for_each(|e| e.visible = false);
    let h = node(&s, id).projection().unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    let mut instances = 0;
    out.walk(&mut |c| {
        if matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Box") {
            assert_eq!(c.projection(), Some(h), "the instance is drawn on the plane");
            instances += 1;
        }
    });
    assert_eq!(instances, 1, "a hidden Warp keeps the instance");
}

/// The stroke of a group around warped type in perspective goes around the letters and not around the
/// paths that the inline graphic becomes, so Create Outlines and Expand make paths of it first.
#[test]
fn outlining_warped_type_in_perspective_keeps_the_look_of_a_painted_group() {
    use vectorcraft_color::{Color, Paint};

    let picture = |s: &Session| {
        let region = Rect::new(0.0, 0.0, 800.0, 600.0);
        vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, true).pixels
    };
    for (command, params) in [("type.createOutlines", json!({})), ("object.expand", json!({"fill": false, "stroke": false}))] {
        let (mut s, id) = type_with_graphic(&[("Box", &red_square)]);
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "warp.arc", "params": {"bend": 60}})).unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let (parent, at, _) = d.position(id).unwrap();
        let text = d.remove(id).unwrap();
        let mut group = vectorcraft_doc::Node::group(d.alloc_id(), vec![text]);
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        group.appearance = vectorcraft_doc::Appearance::basic(Paint::None, blue, 3.0).into();
        let group_id = group.id;
        d.insert(parent, at, group).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let before = picture(&s);

        s.execute(command, &params).unwrap();

        let group = node(&s, group_id);
        group.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Text(_)), "{command}: the type is outlined"));
        assert!(group.appearance.items.is_empty(), "{command}: the group's stroke is a path");
        let after = picture(&s);
        let changed = before.as_chunks::<4>().0.iter().zip(after.as_chunks::<4>().0);
        let changed = changed.filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 64)).count();
        assert!(changed < 100, "{command}: {changed} pixels changed");
    }
}

/// Create Outlines and Expand of warped type in perspective give an inline graphic's member in
/// Rendered mode as the image the canvas draws, beside the letters' paths, in one undo step. The
/// document holds the pixels, saved and opened again too. Without Rendered mode, and where Offset
/// Path on the type's group or layer or in the graphic reshapes paths only, it gives its shaded faces.
/// The Offset Path of a layer with a fill of its own does not reach the member's 3D art, and neither does
/// that of a group on such a layer with a geometry effect. The type's own reaches the letters only.
#[test]
fn outlining_type_in_perspective_keeps_the_image_of_a_rendered_member() {
    use vectorcraft_doc::Effect;

    let offset = || Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true };
    for command in ["type.createOutlines", "object.expand"] {
        for (what, rendered, on_type, image) in [
            ("rendered", true, "warp.arc", true),
            ("shaded", false, "warp.arc", false),
            ("rendered in an offset group", true, "warp.arc", false),
            ("rendered on an offset layer", true, "warp.arc", false),
            ("rendered on an offset layer with a fill", true, "warp.arc", true),
            ("rendered on a layer with a fill, the type in an offset group", true, "warp.arc", false),
            ("rendered on a moved layer with a fill, the type in an offset group", true, "warp.arc", true),
            ("rendered in offset type", true, "path.offsetPath", true),
        ] {
            let art = |d: &mut vectorcraft_doc::Document| {
                let solid = group_with_solid(d, rendered);
                if what == "rendered in an offset group" { offset_group(d, solid) } else { solid }
            };
            let (mut s, id) = type_with_graphic(&[("Solid", &art)]);
            s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
            let params = if on_type == "warp.arc" { json!({"bend": 60}) } else { json!({"offset": 2}) };
            s.execute("effect.apply", &json!({"ids": [id.0], "effect": on_type, "params": params})).unwrap();
            if what.contains(" layer") {
                let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let (parent, at, _) = d.position(id).unwrap();
                if what.ends_with("the type in an offset group") {
                    let text = d.remove(id).unwrap();
                    let group = offset_group(d, std::sync::Arc::unwrap_or_clone(text));
                    d.insert(parent, at, group).unwrap();
                }
                let layer = d.node_mut(parent.unwrap()).unwrap();
                if what.contains("with a fill") {
                    let blue = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.2, 0.4, 0.6));
                    layer.appearance = vectorcraft_doc::Appearance::basic(blue, vectorcraft_color::Paint::None, 0.0).into();
                }
                if what.contains("offset layer") {
                    layer.appearance.effects.push(offset());
                } else if what.contains("moved layer") {
                    layer.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
                }
            }
            let doc = s.doc().unwrap().doc.clone();
            let on_canvas = || vectorcraft_render::effects::reshape(Some(&doc), doc.node(id).unwrap(), None).unwrap();
            let drawn = if image { vectorcraft_render::effects::drawing_three_d_members(false, on_canvas) } else { on_canvas() };
            assert_eq!(images_and_paths(&drawn).0 > 0, image, "{command}, {what}: as drawn");
            let steps = undo_len(&s);
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();

            s.execute(command, &json!({})).unwrap_or_else(|e| panic!("{command}, {what}: {e}"));

            assert_eq!(undo_len(&s), steps + 1, "{command}, {what}: one undo step");
            let out = node(&s, s.doc().unwrap().selection.objects[0]);
            let (made, want) = (images_and_paths(&out), images_and_paths(&drawn));
            assert_eq!(made.0, want.0, "{command}, {what}: the images the canvas draws");
            if command == "type.createOutlines" {
                assert_eq!(made.1, want.1, "{what}: the paths the canvas draws, the letters among them");
            }
            let saved = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
            for d in [&*s.doc().unwrap().doc, &saved] {
                d.node(out.id).unwrap().walk(&mut |c| {
                    if let NodeKind::Image(im) = &c.kind {
                        assert!(im.pixels.is_none() && !d.images[&im.key].bytes.is_empty(), "{command}, {what}: the document holds the pixels");
                    }
                });
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(matches!(node(&s, id).kind, NodeKind::Text(_)), "{command}, {what}: undone");
        }
    }
}

/// Renumbering a warped inline graphic keeps the random Transform of its unlinked mask in place. A
/// mask whose group has the random Transform, which cannot be baked, or whose random Transform makes
/// fewer copies than it asks for leaves the type editable.
#[test]
fn outlining_warped_type_in_perspective_keeps_the_inline_masks_random_transform() {
    let moves = json!({"moveH": 30, "moveV": 40, "random": true});
    // The copies grow until one would reach past the effect's limit, which stops them early.
    let grows = json!({"scaleH": 10_000, "scaleV": 10_000, "copies": 1000, "random": true});
    for command in ["type.createOutlines", "object.expand"] {
        check_inline_masks_random_transform(false, &moves, true, command);
        check_inline_masks_random_transform(true, &moves, false, command);
        check_inline_masks_random_transform(false, &grows, false, command);
    }
}

/// [`outlining_warped_type_in_perspective_keeps_the_inline_masks_random_transform`] with the
/// random Transform `params` on a square or on a group that holds it, for `command`, which
/// `outlines` the type or refuses.
fn check_inline_masks_random_transform(grouped: bool, params: &serde_json::Value, outlines: bool, command: &str) {
    use vectorcraft_doc::{Effect, OpacityMask};
    use vectorcraft_render::effects;

    let (mut s, id) = type_with_graphic(&[("Box", &|d: &mut vectorcraft_doc::Document| {
        let mut art = red_square(d);
        let square = red_square(d);
        let mut mask_art = if grouped { vectorcraft_doc::Node::group(d.alloc_id(), vec![std::sync::Arc::new(square)]) } else { square };
        mask_art.appearance.effects.push(Effect { id: "distort.transform".into(), params: params.clone(), visible: true });
        let mut mask = OpacityMask::new(mask_art, true);
        mask.linked = false;
        art.extras_mut().mask = Some(Box::new(mask));
        art
    })]);
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "warp.arc", "params": {"bend": 60}})).unwrap();
    let mask_art = |art: &vectorcraft_doc::Node| {
        let mut mask = None;
        art.walk(&mut |c| {
            if let Some(m) = &c.extras().mask {
                assert!(!m.linked);
                assert!(mask.replace(m.art.clone()).is_none(), "one mask");
            }
        });
        mask.expect("the inline graphic has a mask")
    };
    if !outlines {
        let undo = undo_len(&s);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let err = s.execute(command, &json!({})).unwrap_err();
        assert!(err.to_string().contains("could not be applied in full"), "{command}: {err}");
        assert!(matches!(node(&s, id).kind, NodeKind::Text(_)), "{command}: the type stays type");
        assert_eq!(undo_len(&s), undo, "{command}: no undo step");
        return;
    }
    let doc = s.doc().unwrap().doc.clone();
    let drawn = effects::reshape(Some(&doc), &node(&s, id), None).unwrap();
    let before = mask_art(&drawn);
    let want = path_points(&effects::try_bake_appearance(Some(&doc), &before).unwrap().expect("the mask effect is live"));
    assert!(!want.is_empty());

    let out = outlined_as_drawn(&mut s, id, command);
    let after = mask_art(&out);
    assert_ne!(after.id, before.id, "the mask art gets a new id");
    assert!(!effects::has_geometry(&after.appearance.effects), "the random effect is baked");
    let got = path_points(&after);
    assert_eq!(got.len(), want.len());
    assert!(got.iter().zip(&want).all(|(a, b)| a.distance(*b) < 1e-6), "the mask keeps the geometry drawn with its original id");
}

/// Warped type in perspective that clips, alone or in a group, clips by its glyphs alone once it is
/// outlined. When its characters paint, their art holds the inline graphic bent as the canvas draws
/// it, and no symbol instance.
#[test]
fn outlining_warped_clipping_type_in_perspective_clips_without_its_inline_graphic() {
    use vectorcraft_render::effects::clip_outline;

    for (nested, painted) in [(false, false), (true, false), (false, true)] {
        let case = format!("nested {nested}, painted {painted}");
        let (mut s, rect) = persp_session();
        s.execute("paint.setStroke", &json!({"ids": [rect.0], "none": true})).unwrap();
        s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 400, "y": 250, "width": 300, "height": 250})).unwrap()["id"].as_u64().unwrap();
        let id = persp_text(&mut s);
        s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Box", "shift": 80})).unwrap();
        let clip = if nested {
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap()
        } else {
            id.0
        };
        let mask = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art, clip]})).unwrap()["id"].as_u64().unwrap());
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "warp.arc", "params": {"bend": 60}})).unwrap();
        assert!(vectorcraft_render::effects::has_geometry(&node(&s, id).appearance.effects), "{case}: the Warp is visible");
        let mut bent = vec![];
        if painted {
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("{case}: type") };
            for r in &mut t.runs {
                r.style.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
            }
            let fill = node(&s, id).clip_paint().fill.unwrap();
            let doc = s.doc().unwrap().doc.clone();
            let (_, graphics) = split_inlines(&vectorcraft_render::effects::reshape(Some(&doc), &fill, None).unwrap());
            assert_eq!(graphics.len(), 1, "{case}: the canvas draws one graphic");
            bent = path_points(&graphics[0]);
            assert!(!bent.is_empty(), "{case}: the graphic has paths");
        }
        let want = clip_outline(&node(&s, NodeId(clip))).unwrap().0.bounding_box();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("type.createOutlines", &json!({})).unwrap();
        let out = node(&s, mask);
        out.walk(&mut |c| {
            assert!(!matches!(c.kind, NodeKind::Text(_)), "{case}: outlined");
            assert!(!matches!(c.kind, NodeKind::SymbolInstance { .. }), "{case}: no instance of the graphic");
        });
        let got = clip_outline(out.clipping_path().unwrap()).unwrap().0.bounding_box();
        let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(off.iter().all(|d| d.abs() < 0.01), "{case}: {got:?}, clipped to {want:?}");
        let drawn = path_points(&out);
        for p in &bent {
            assert!(drawn.iter().any(|q| q.distance(*p) < 1e-6), "{case}: {p:?} of the bent graphic in the painted art");
        }
    }
}

/// Create Outlines of warped type in perspective whose inline graphic holds more objects than the
/// limit on inline art leaves the type editable, as for any reshaping it cannot do in full.
#[test]
fn outlining_warped_type_in_perspective_past_the_inline_art_limit_keeps_the_type() {
    let (mut s, id) = type_with_graphic(&[("Many", &|d: &mut vectorcraft_doc::Document| {
        let n = vectorcraft_render::effects::SYMBOL_ART_MAX_NODES as usize + 1;
        let squares = (0..n).map(|_| std::sync::Arc::new(red_square(d))).collect();
        vectorcraft_doc::Node::group(d.alloc_id(), squares)
    })]);
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "warp.arc", "params": {"bend": 60}})).unwrap();
    let undo = undo_len(&s);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let err = s.execute("type.createOutlines", &json!({})).unwrap_err();
    assert!(err.to_string().contains("could not be applied in full"), "{err}");
    assert!(matches!(node(&s, id).kind, NodeKind::Text(_)), "the type stays type");
    assert_eq!(undo_len(&s), undo, "no undo step");
}

/// Type in perspective that holds only an inline graphic turns it with its Transform effect.
#[test]
fn outlining_type_of_one_inline_graphic_in_perspective_turns_it() {
    let (mut s, rect) = persp_session();
    s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
    let id = persp_text(&mut s);
    s.execute("text.insertInline", &json!({"id": id.0, "at": 0, "symbol": "Box"})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("type") };
    t.runs.retain(|r| r.inline.is_some());
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": {"rotate": 90}})).unwrap();
    let h = node(&s, id).projection().unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    let [instance] = out.children().unwrap().as_slice() else { panic!("one graphic: {out:?}") };
    let NodeKind::SymbolInstance { xf, .. } = &instance.kind else { panic!("an instance: {:?}", instance.kind) };
    assert_eq!(instance.projection(), Some(h));
    let [a, b, ..] = xf.as_coeffs();
    assert!(a.abs() < 1e-9 && b < 0.0, "turned a quarter: {xf:?}");
}

/// Type in perspective that holds only an inline graphic keeps the shadow of each copy of its
/// Transform effect.
#[test]
fn outlining_type_of_one_inline_graphic_in_perspective_keeps_the_shadow_of_each_copy() {
    let (mut s, rect) = persp_session();
    s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
    let id = persp_text(&mut s);
    s.execute("text.insertInline", &json!({"id": id.0, "at": 0, "symbol": "Box"})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("type") };
    t.runs.retain(|r| r.inline.is_some());
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": {"x": 10, "y": 0, "blur": 4}})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": {"moveV": 80, "copies": 1}})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    let (mut shadows, mut instances) = (0, 0);
    out.walk(&mut |c| {
        shadows += c.appearance.effects.iter().filter(|e| e.id == "stylize.dropShadow").count();
        instances += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. }));
    });
    assert_eq!((instances, shadows), (2, 2), "each graphic has its shadow");
}

/// The gradients of warped letters are placed by the letters alone, not by an inline graphic too.
#[test]
fn outlining_warped_type_in_perspective_keeps_gradients_with_inline_graphics() {
    use vectorcraft_color::{Gradient, GradientPaint, Paint};

    let (mut s, rect) = persp_session();
    s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
    let id = persp_text(&mut s);
    // The raised graphic stays outside the warped letters.
    s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Box", "shift": 80})).unwrap();
    let mut gradient = GradientPaint::new(Gradient::default());
    gradient.angle = 45.0;
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("type") };
    for run in t.runs.iter_mut().filter(|r| r.inline.is_none()) {
        run.style.fill = Paint::Gradient(Box::new(gradient.clone()));
    }
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "warp.arc", "params": {"bend": 60}})).unwrap();
    let placements = |art: &vectorcraft_doc::Node| {
        let mut gradients = vec![];
        art.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                && let Paint::Gradient(g) = n.appearance.fill_paint()
            {
                gradients.push(g.geom.expect("placed gradient"));
            }
        });
        gradients
    };
    let doc = s.doc().unwrap().doc.clone();
    let drawn = placements(&vectorcraft_render::effects::reshape(Some(&doc), &node(&s, id), None).unwrap());
    assert_eq!(drawn.len(), 2);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    assert_eq!(placements(&out), drawn);
}

/// The type's own stroke, above its characters, stays above its inline graphics.
#[test]
fn outlining_type_in_perspective_keeps_inline_graphics_below_own_stroke() {
    let (mut s, rect) = persp_session();
    s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Box"})).unwrap();
    let id = persp_text(&mut s);
    s.execute("text.insertInline", &json!({"id": id.0, "at": 0, "symbol": "Box"})).unwrap();
    s.execute("appearance.addStroke", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id.0], "item": 0, "color": "#ff0000"})).unwrap();
    assert!(matches!(node(&s, id).appearance.split_contents().1, [vectorcraft_doc::AppearanceItem::Stroke(_)]));
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let out = node(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    let (last, before) = out.children().unwrap().split_last().unwrap();
    assert!(last.appearance.stroke().is_some(), "the stroke is on top: {:?}", last.kind);
    assert!(before.iter().any(|c| matches!(c.kind, NodeKind::SymbolInstance { .. })));
}

/// `n` without the art of its inline graphics, and that art.
fn split_inlines(n: &vectorcraft_doc::Node) -> (vectorcraft_doc::Node, Vec<vectorcraft_doc::Node>) {
    fn take(n: &mut vectorcraft_doc::Node, out: &mut Vec<vectorcraft_doc::Node>) {
        let Some(children) = n.children_mut() else { return };
        children.retain(|c| {
            if c.extras().inline_art {
                out.push((**c).clone());
            }
            !c.extras().inline_art
        });
        for c in children.iter_mut().filter(|c| c.children().is_some()) {
            take(std::sync::Arc::make_mut(c), out);
        }
    }
    let (mut letters, mut graphics) = (n.clone(), vec![]);
    take(&mut letters, &mut graphics);
    (letters, graphics)
}

/// A red square, 60 × 60 pt, its top left corner at the origin.
fn red_square(d: &mut vectorcraft_doc::Document) -> vectorcraft_doc::Node {
    use vectorcraft_color::{Color, Paint};
    let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), red)
}

/// Makes the art of a symbol in a document.
type MakeArt<'a> = dyn Fn(&mut vectorcraft_doc::Document) -> vectorcraft_doc::Node + 'a;

/// A session whose symbols are `symbols`, each a name and its art, and point type "HELLO" (48 pt)
/// at (430, 400) with an inline graphic of the last one, raised by 80 pt, after its first letter.
fn type_with_graphic(symbols: &[(&str, &MakeArt<'_>)]) -> (Session, NodeId) {
    let mut s = persp_session().0;
    s.execute("edit.clear", &json!({})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for (name, art) in symbols {
        let art = std::sync::Arc::new(art(d));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: (*name).into(), art });
    }
    let r = s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let symbol = symbols.last().unwrap().0;
    s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": symbol, "shift": 80})).unwrap();
    (s, id)
}

/// The corners of the graphic in type `id` as flat type shows it.
fn flat_corners(s: &Session, id: NodeId) -> Vec<Point> {
    let doc = &s.doc().unwrap().doc;
    let (symbols, bounds) = (doc.symbol_boxes().quick(), doc.inline_bounds());
    let mut corners = vec![];
    let place = |art: &vectorcraft_doc::Node, placement: vectorcraft_doc::InlinePlacement| {
        corners.extend(path_points(art).into_iter().map(|p| placement.xf * p));
        Ok::<_, ()>(None)
    };
    vectorcraft_render::effects::outline_text_with_inlines(&symbols, &bounds, doc.node(id).unwrap(), &Default::default(), |_| Ok(()), place).unwrap();
    assert_eq!(corners.len(), 4);
    corners
}

/// Type in perspective, with geometry effects, or both draws the art of its inline graphic reshaped
/// with its letters, which stay where they are drawn without it. Exports and Expand Appearance show
/// the same art.
#[test]
fn reshaped_type_shows_its_inline_graphics() {
    let turn = ("distort.transform", json!({"rotate": 30}));
    let copies = ("distort.transform", json!({"moveH": 10, "copies": 1}));
    let warp = ("warp.arc", json!({"bend": 60}));
    let blur = ("blur.gaussian", json!({"radius": 1}));
    let cases = [
        (true, vec![], 1),
        (true, vec![turn.clone()], 1),
        (true, vec![warp.clone()], 1),
        (false, vec![turn.clone()], 1),
        (false, vec![warp.clone()], 1),
        (false, vec![copies.clone(), warp.clone()], 2),
        // Transform copies a picture of the type made by an effect before it.
        (false, vec![blur.clone(), copies, warp.clone()], 2),
    ];
    for (on_plane, effects, count) in cases {
        let (mut s, id) = type_with_graphic(&[("Box", &red_square)]);
        let flat = flat_corners(&s, id);
        let center = vectorcraft_render::effects::outline_text(&node(&s, id)).unwrap().geometric_bounds().unwrap().center();
        if on_plane {
            s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
        }
        for (effect, params) in &effects {
            s.execute("effect.apply", &json!({"ids": [id.0], "effect": effect, "params": params})).unwrap();
        }
        let what = format!("on a plane {on_plane}, {effects:?}");
        let doc = s.doc().unwrap().doc.clone();
        let n = node(&s, id);
        let drawn = vectorcraft_render::effects::reshape(Some(&doc), &n, None).unwrap();
        let (letters, graphics) = split_inlines(&drawn);
        let alone = vectorcraft_render::effects::reshape(None, &n, None).unwrap();
        // A projection splits curves by the size of all the art, so only the boxes are compared.
        let (got, want) = (letters.geometric_bounds().unwrap(), alone.geometric_bounds().unwrap());
        let off = (got.origin() - want.origin()).hypot() + (got.size() - want.size()).to_vec2().hypot();
        assert!(off < 0.01, "the letters stay: {got:?}, alone {want:?}: {what}");
        if !on_plane {
            assert_eq!(path_points(&letters), path_points(&alone), "{what}");
        }
        let alone = path_points(&alone);
        assert_eq!(graphics.len(), count, "{what}");
        let shown = path_points(&graphics[0]);
        let warped = effects.iter().any(|e| e.0 == warp.0);
        let turned =
            if effects.contains(&turn) { craft_geom::Affine::rotate_about(-30f64.to_radians(), center) } else { craft_geom::Affine::IDENTITY };
        let h = n.projection();
        // The corners of the graphic turned and on the plane, without the Warp.
        let unwarped: Vec<Point> = flat.iter().map(|p| turned * *p).map(|p| h.as_ref().map_or(p, |h| h.apply(p).unwrap())).collect();
        if warped {
            // Compared off the plane, where the projection does not shrink how far the Warp bends.
            let off_plane = |p: Point| h.as_ref().map_or(p, |h| h.inverse().unwrap().apply(p).unwrap());
            let flat_turned: Vec<Point> = flat.iter().map(|p| turned * *p).collect();
            let flat_shown: Vec<Point> = shown.iter().map(|q| off_plane(*q)).collect();
            let bent = flat_turned.iter().any(|p| flat_shown.iter().all(|q| q.distance(*p) > 1.0));
            assert!(bent, "bent away from {flat_turned:?}: {flat_shown:?}: {what}");
        } else {
            for p in &unwarped {
                assert!(shown.iter().any(|q| q.distance(*p) < 1e-6), "{p:?} in {shown:?}: {what}");
            }
        }
        if effects.iter().all(|e| e.0 != blur.0) {
            let baked = vectorcraft_render::effects::bake_document(&doc).unwrap();
            assert_eq!(path_points(baked.node(id).unwrap()), path_points(&drawn), "{what}");
            assert!(vectorcraft_svg::export(&doc, &Default::default()).to_lowercase().contains("#ff0000"), "{what}");
            // The canvas paints the middle of the graphic red.
            let at = graphics[0].geometric_bounds().unwrap().center();
            let img = vectorcraft_render::Renderer::new().render_region(&doc, Rect::from_center_size(at, (4.0, 4.0)), 2.0, true);
            let p = img.pixel(img.width / 2, img.height / 2);
            assert!(p[0] > 200 && p[1] < 60 && p[2] < 60, "{p:?}: {what}");
        }
        // Perspective alone is not an effect to expand.
        if !effects.is_empty() {
            let expanded = vectorcraft_render::effects::expand_outlined(Some(&doc), &n, None).unwrap();
            assert!(split_inlines(&expanded).1.is_empty(), "the objects it makes have no mark of inline graphics: {what}");
            assert!(path_points(&expanded).len() > alone.len(), "{what}");
        }
    }
}

/// Type that holds only an inline graphic turns it about the graphic's own center.
#[test]
fn reshaped_type_without_letters_takes_the_box_of_its_inline_graphic() {
    let (mut s, id) = type_with_graphic(&[("Box", &red_square)]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("type") };
    t.runs.retain(|r| r.inline.is_some());
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": {"rotate": 180}})).unwrap();
    let flat = flat_corners(&s, id);
    let doc = s.doc().unwrap().doc.clone();
    let drawn = path_points(&vectorcraft_render::effects::reshape(Some(&doc), &node(&s, id), None).unwrap());
    assert_eq!(drawn.len(), 4);
    for p in &flat {
        assert!(drawn.iter().any(|q| q.distance(*p) < 1e-6), "{p:?} in {drawn:?}");
    }
}

/// The art of a reshaped inline graphic is plain art: the instances, the type with its own inline
/// graphics and the effects in it are drawn, whatever the visibility of the symbol's art. Symbols
/// that are missing, show themselves or nest too deep draw what the canvas draws of them. Expand
/// Appearance refuses when the depth limit leaves a graphic out.
#[test]
fn reshaped_inline_graphics_hold_nested_art() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    use vectorcraft_doc::{Document, Node};
    let showing = |d: &mut Document, symbol: &str| {
        let mut t = TextObject::point(Point::ORIGIN, "I", CharStyle { size: 40.0, ..Default::default() });
        t.runs.push(TextRun::inline(InlineArt::new(symbol), CharStyle { size: 40.0, ..Default::default() }));
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    };
    let red_fill = red_square(&mut Document::new(1.0, 1.0)).appearance.fill_paint();
    // Count the inline graphics and red squares the type draws, and check if it can expand.
    let shown = |symbols: &[(&str, &MakeArt<'_>)]| {
        let (mut s, id) = type_with_graphic(symbols);
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "warp.arc", "params": {"bend": 30}})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let n = node(&s, id);
        let drawn = vectorcraft_render::effects::reshape(Some(&doc), &n, None).unwrap();
        let (mut graphics, mut red) = (0, 0);
        drawn.walk(&mut |c| {
            graphics += u32::from(c.extras().inline_art);
            assert!(!matches!(c.kind, NodeKind::Text(_)), "type is outlined");
            if c.appearance.fill_paint() == red_fill {
                red += if let NodeKind::Compound { children, .. } = &c.kind { children.len() } else { 1 };
            }
        });
        let expands = vectorcraft_render::effects::expand_outlined(Some(&doc), &n, None).is_some();
        (graphics, red, expands)
    };
    let holder = |d: &mut Document| {
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Box".into(), xf: craft_geom::Affine::IDENTITY });
        let params = json!({"copies": 2, "moveH": 70});
        instance.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let members = vec![std::sync::Arc::new(instance), std::sync::Arc::new(showing(d, "Box"))];
        let mut g = Node::group(d.alloc_id(), members);
        g.visible = false;
        g
    };
    let (graphics, red, _) = shown(&[("Box", &red_square), ("Holder", &holder)]);
    assert_eq!(graphics, 2, "the holder and the box in its type");
    assert_eq!(red, 4, "three copies of the instance and the box in its type");
    // A missing symbol and a symbol that shows itself leave their slots empty.
    assert_eq!(shown(&[("Missing", &|d| showing(d, "No such symbol"))]).0, 1);
    assert_eq!(shown(&[("Loop", &|d| showing(d, "Loop"))]).0, 0);
    // Inline graphics draw MAX_INLINE_DEPTH deep.
    let depth = vectorcraft_doc::MAX_INLINE_DEPTH;
    let names: Vec<String> = (0..depth + 2).map(|i| format!("S{i}")).collect();
    let arts: Vec<Box<MakeArt<'_>>> = (0..names.len())
        .map(|i| -> Box<MakeArt<'_>> {
            let below = i.checked_sub(1).map(|b| names[b].clone());
            Box::new(move |d| match &below {
                Some(b) => showing(d, b),
                None => red_square(d),
            })
        })
        .collect();
    for (symbols, reached) in [(depth as usize, true), (depth as usize + 1, false)] {
        let chain: Vec<(&str, &MakeArt<'_>)> = names.iter().map(String::as_str).zip(arts.iter().map(|a| &**a)).take(symbols).collect();
        let (graphics, red, expands) = shown(&chain);
        assert_eq!((graphics, red), (depth, usize::from(reached)), "{symbols} symbols");
        assert_eq!(expands, reached, "Expand Appearance with {symbols} symbols");
    }
}

/// An envelope in an inline symbol bends the inline artwork of the type inside it.
#[test]
fn reshaped_inline_graphics_keep_inline_art_inside_envelopes() {
    use std::sync::Arc;
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    use vectorcraft_doc::{Document, EnvelopeKind, Node, NodeKind};

    let red = red_square(&mut Document::new(1.0, 1.0)).appearance.fill_paint();
    let drawn_square = |bend| {
        let envelope = |d: &mut Document| {
            let style = CharStyle { size: 40.0, ..Default::default() };
            let mut t = TextObject::point(Point::ORIGIN, "Hello", style.clone());
            t.runs.push(TextRun::inline(InlineArt::new("Box"), style));
            let content = vec![Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))))];
            let kind = EnvelopeKind::Warp { style: "arc".into(), bend, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            Node::new(
                d.alloc_id(),
                NodeKind::Envelope {
                    content,
                    kind: Box::new(kind),
                    fidelity: 50.0,
                    editing: false,
                    options: Default::default(),
                    frame: Box::new(craft_geom::Affine::IDENTITY),
                },
            )
        };
        let (mut s, id) = type_with_graphic(&[("Box", &red_square), ("Envelope", &envelope)]);
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let art = vectorcraft_render::effects::reshape(Some(doc), &node(&s, id), None).unwrap();
        let mut points = vec![];
        art.walk(&mut |c| {
            if c.appearance.fill_paint() == red {
                points.extend(path_points(c));
            }
        });
        assert!(!points.is_empty(), "the square inside the envelope is drawn");
        points
    };
    assert_ne!(drawn_square(0.0), drawn_square(60.0), "the envelope reshapes the square");
}

/// A gradient placed in an inline graphic follows the graphic when the type is warped, and the
/// gradients of the letters are placed as they are without it.
#[test]
fn reshaped_inline_graphics_keep_their_gradients() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientPaint, Paint};
    let art = |d: &mut vectorcraft_doc::Document| {
        let mut n = red_square(d);
        let mut g = GradientPaint::new(Gradient::default());
        g.geom = Some(GradientGeom { start: Point::new(0.0, 30.0), end: Point::new(60.0, 30.0), aspect: 1.0, focal: None });
        n.appearance.set_fill(Paint::Gradient(Box::new(g)));
        n
    };
    let (mut s, id) = type_with_graphic(&[("Box", &art)]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("type") };
    for run in t.runs.iter_mut().filter(|r| r.inline.is_none()) {
        run.style.fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    }
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "warp.arc", "params": {"bend": 60}})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let placed = |n: &vectorcraft_doc::Node| {
        let mut out = vec![];
        n.walk(&mut |c| {
            if let Paint::Gradient(g) = c.appearance.fill_paint() {
                out.push((g.geom.expect("placed gradient"), c.geometric_bounds().unwrap()));
            }
        });
        out
    };
    let (letters, graphics) = split_inlines(&vectorcraft_render::effects::reshape(Some(&doc), &node(&s, id), None).unwrap());
    let alone = placed(&vectorcraft_render::effects::reshape(None, &node(&s, id), None).unwrap());
    assert!(!alone.is_empty());
    assert_eq!(placed(&letters), alone);
    let [(g, b)] = placed(&graphics[0])[..] else { panic!("one gradient") };
    let (start, end) = (Point::new(b.x0, b.center().y), Point::new(b.x1, b.center().y));
    assert!(g.start.distance(start) < 0.01 && g.end.distance(end) < 0.01, "{g:?} in {b:?}");
}

/// Type in perspective that clips is outlined on its plane, where it clips on the canvas.
#[test]
fn outlining_clipping_type_in_perspective_keeps_the_region_it_clips_to() {
    use vectorcraft_render::effects::clip_outline;

    let (mut s, rect) = persp_session();
    let clip = persp_text(&mut s);
    let mask = s.execute("object.clippingMask.make", &json!({"ids": [rect.0, clip.0]})).unwrap()["id"].as_u64().unwrap();
    let want = clip_outline(&node(&s, clip)).unwrap().0.bounding_box();
    s.execute("select.set", &json!({"ids": [mask]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    let out = node(&s, NodeId(mask)).clipping_path().unwrap().clone();
    assert!(out.is_clipping_path() && matches!(out.kind, NodeKind::Group { .. }), "the outlines clip");
    let got = clip_outline(&out).unwrap().0.bounding_box();
    let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
    assert!(off.iter().all(|d| d.abs() < 1e-6), "{got:?}, clipped to {want:?}");
}

/// Outlining type while Edit Text shows it flat puts the outlines where leaving Edit Text draws it.
#[test]
fn outlining_type_during_edit_text_puts_it_on_its_plane() {
    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    let drawn = drawn_bounds(&s, id);
    s.execute("perspective.editText", &json!({"id": id.0})).unwrap();
    assert!(node(&s, id).projection().is_none(), "shown flat");
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let got = node(&s, NodeId(r["ids"][0].as_u64().unwrap())).geometric_bounds().unwrap();
    assert!((got.origin() - drawn.origin()).hypot() < 1e-6 && (got.size() - drawn.size()).to_vec2().hypot() < 1e-6, "{got:?} drawn {drawn:?}");
}

#[test]
fn moving_type_in_perspective_moves_its_projection() {
    let (mut s, rect) = persp_session();
    let id = persp_text(&mut s);
    let NodeKind::Text(t) = &node(&s, id).kind else { panic!("type") };
    let flat = t.xf;
    s.execute("perspective.transform", &json!({"ids": [id.0], "matrix": [1, 0, 0, 1, 40, 0]})).unwrap();
    let n = node(&s, id);
    let NodeKind::Text(t) = &n.kind else { panic!() };
    assert_eq!(t.xf, flat, "the type itself is untouched");
    // Its drawn corner moved 40 pt along the plane.
    let g = grid(&s);
    let hi = g.homography(Plane::Right).unwrap().inverse().unwrap();
    let b0 = {
        s.execute("edit.undo", &json!({})).unwrap();
        drawn_bounds(&s, id)
    };
    s.execute("edit.redo", &json!({})).unwrap();
    let b1 = drawn_bounds(&s, id);
    let d = hi.apply(Point::new(b1.x0, b1.y1)).unwrap() - hi.apply(Point::new(b0.x0, b0.y1)).unwrap();
    assert!((d.x - 40.0).abs() < 1.0 && d.y.abs() < 1.0, "{d:?}");
    let _ = rect;
}

#[test]
fn moving_type_whose_projection_would_overflow_is_refused() {
    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    let NodeKind::Text(t) = &node(&s, id).kind else { panic!("type") };
    let flat = t.bounds().unwrap();
    // A stored projection that maps each point p of the type to k·(p − 0.9·q), with q its top-left
    // corner: a document can hold it (its entries are finite, and its w row is already 1) and the
    // type draws, but its product with a scale by 2 in perspective overflows, since its move,
    // 0.9·k·q, is larger than any point it draws.
    let step = grid(&s).transform_map(Plane::Right, 0.0, craft_geom::Affine::scale(2.0), 0.0).unwrap();
    let q = flat.origin();
    let scaled = |e: i32| {
        let k = 2f64.powf(f64::from(e) / 16.0);
        craft_geom::Homography([[k, 0.0, -0.9 * k * q.x], [0.0, k, -0.9 * k * q.y], [0.0, 0.0, 1.0]])
    };
    let finite = |m: &craft_geom::Homography| m.to_array().iter().all(|v| v.is_finite());
    let draws = |m: &craft_geom::Homography| {
        let drawn = m.map_rect_bbox(flat);
        drawn.is_some_and(|b| step.map_rect_bbox(b).is_some()) && craft_geom::Homography::from_array(m.to_array()) == Some(*m)
    };
    let e = (0..16 * 1024).find(|e| draws(&scaled(*e)) && !finite(&step.then_after(&scaled(*e)))).unwrap_or_else(|| panic!("{step:?} {flat:?}"));
    let big = scaled(e);
    let mut doc = s.doc().unwrap().doc.clone();
    let mut extras = std::sync::Arc::make_mut(&mut doc).node_mut(id).unwrap().extras_mut();
    extras.perspective.as_deref_mut().unwrap().projection = Some(big.to_array());
    drop(extras);
    s.doc_mut().unwrap().doc = doc;
    let before = (node(&s, id), undo_len(&s));
    assert!(s.execute("perspective.transform", &json!({"ids": [id.0], "matrix": [2, 0, 0, 2, 0, 0]})).is_err());
    assert_eq!((node(&s, id), undo_len(&s)), before, "the document is unchanged");
    let stored: [f64; 9] = node(&s, id).extras().perspective.as_deref().and_then(|p| p.projection).unwrap();
    assert!(stored.iter().all(|v| v.is_finite()));
}

#[test]
fn edit_text_shows_it_flat_in_isolation_then_projects_it_again() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    let drawn = node(&s, id).geometric_bounds().unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("perspective.editText", &json!({})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.isolation, Some(id));
    let n = node(&s, id);
    assert!(n.projection().is_none(), "flat while editing");
    // Shown where it is drawn in perspective.
    assert!(n.geometric_bounds().unwrap().center().distance(drawn.center()) < 1e-6);
    let NodeKind::Text(t) = &n.kind else { panic!("type") };
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let (a, b) = vectorcraft_text::caret_position(&layout, 2);
    let p = t.xf * a.midpoint(b);
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
    }
    assert_eq!(s.tool_options()["caret"], 2);
    assert_eq!(s.tool_ime_caret(v), Some((t.xf * a, t.xf * b)));
    s.execute("text.setText", &json!({"id": id.0, "text": "HELLO WORLD"})).unwrap();
    s.execute("object.exitIsolation", &json!({})).unwrap();
    let n = node(&s, id);
    assert!(n.projection().is_some(), "projected again");
    // Nothing left flat anywhere in the history.
    for e in &s.doc().unwrap().history.undo {
        if let Some(p) = e.doc.node(id).and_then(|n| n.extras().perspective.as_deref()) {
            assert!(!p.editing);
        }
    }
    // Not type in perspective: refused.
    let (mut s2, rect) = persp_session();
    assert!(s2.execute("perspective.editText", &json!({"id": rect.0})).is_err());
}

#[test]
fn edit_text_whose_flat_view_would_overflow_is_refused() {
    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    let NodeKind::Text(t) = &node(&s, id).kind else { panic!("type") };
    let flat = t.bounds().unwrap();
    // A stored projection that draws the type `4k` times its size: a document can hold it (its w
    // row is already 1) and the type draws, but the projection that shows it flat where it is
    // drawn overflows.
    let scaled = |e: i32| {
        let k = 2f64.powf(f64::from(e) / 16.0);
        craft_geom::Homography([[4.0 * k, 0.0, 0.0], [0.0, 4.0 * k, 0.0], [0.0, 0.0, 1.0]])
    };
    let overflows = |m: &craft_geom::Homography| {
        let Some(drawn) = m.map_rect_bbox(flat) else { return false };
        let shift = craft_geom::Affine::translate(drawn.center() - flat.center());
        let moved = m.then_after(&craft_geom::Homography::from_affine(shift.inverse()));
        craft_geom::Homography::from_array(m.to_array()) == Some(*m) && moved.to_array().iter().any(|v| !v.is_finite())
    };
    let e = (0..16 * 1024).find(|e| overflows(&scaled(*e))).unwrap_or_else(|| panic!("{flat:?}"));
    let mut doc = s.doc().unwrap().doc.clone();
    let mut extras = std::sync::Arc::make_mut(&mut doc).node_mut(id).unwrap().extras_mut();
    extras.perspective.as_deref_mut().unwrap().projection = Some(scaled(e).to_array());
    drop(extras);
    s.doc_mut().unwrap().doc = doc;
    let before = (node(&s, id), undo_len(&s));
    assert!(s.execute("perspective.editText", &json!({"id": id.0})).is_err());
    assert_eq!((node(&s, id), undo_len(&s)), before, "the document is unchanged");
    assert_eq!(s.doc().unwrap().isolation, None, "not in isolation mode");
}

/// Edit Text refuses type named by `id` that is hidden or locked, or on a locked artboard.
#[test]
fn edit_text_refuses_named_type_that_cannot_be_edited() {
    for state in ["locked", "hidden", "on a locked artboard"] {
        let (mut s, _) = persp_session();
        let id = persp_text(&mut s);
        s.execute("select.none", &json!({})).unwrap();
        let (command, params) = match state {
            "locked" => ("object.setProps", json!({"ids": [id.0], "locked": true})),
            "hidden" => ("object.setProps", json!({"ids": [id.0], "visible": false})),
            _ => ("artboard.setProps", json!({"index": 0, "locked": true})),
        };
        s.execute(command, &params).unwrap();
        let before = (node(&s, id), undo_len(&s));
        let e = s.execute("perspective.editText", &json!({"id": id.0})).unwrap_err().to_string();
        assert!(e.ends_with(&format!("object {} is hidden or locked, or on a locked artboard", id.0)), "{state}: {e}");
        assert_eq!((node(&s, id), undo_len(&s)), before, "{state}: the document is unchanged");
        assert_eq!(s.doc().unwrap().isolation, None, "{state}: not in isolation mode");
    }
}

/// Edit Text, which shows the type in isolation mode, is off while an opacity mask is edited.
#[test]
fn edit_text_is_off_while_an_opacity_mask_is_edited() {
    let (mut s, rect) = persp_session();
    let id = persp_text(&mut s);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [rect.0]})).unwrap();
    let layer = s.doc().unwrap().isolation;
    assert!(layer.is_some(), "editing the new empty mask");
    let err = s.execute("perspective.editText", &json!({"id": id.0})).unwrap_err();
    assert!(matches!(&err, EngineError::Disabled(_, why) if why == "stop editing the opacity mask first"), "{err}");
    assert_eq!(s.doc().unwrap().isolation, layer);
    assert!(node(&s, id).projection().is_some(), "still projected");
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    s.execute("perspective.editText", &json!({"id": id.0})).unwrap();
    assert_eq!(s.doc().unwrap().isolation, Some(id));
}

#[test]
fn isolating_ancestor_after_undo_clears_editing_from_redo_history() {
    let (mut s, rect) = persp_session();
    let id = persp_text(&mut s);
    s.execute("select.set", &json!({"ids": [id.0, rect.0]})).unwrap();
    let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();

    // Start editing text in perspective and make an edit so undo/redo has entries
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("perspective.editText", &json!({})).unwrap();
    s.execute("text.editRange", &json!({"id": id.0, "start": 0, "end": 0, "insert": "Hello "})).unwrap();

    // Undo the text edit so redo stack holds an entry while doc is not actively editing
    s.execute("edit.undo", &json!({})).unwrap();

    // Isolating the parent group must clear editing flag in redo entries too
    s.execute("object.isolate", &json!({"id": g})).unwrap();
    for e in &s.doc().unwrap().history.redo {
        if let Some(p) = e.doc.node(id).and_then(|n| n.extras().perspective.as_deref()) {
            assert!(!p.editing, "redo entry must not retain editing=true");
        }
    }
}

#[test]
fn ending_text_editing_keeps_the_bookmarks_of_the_steps_it_rewrites() {
    let (mut s, rect) = persp_session();
    let id = persp_text(&mut s);
    s.execute("select.set", &json!({"ids": [id.0, rect.0]})).unwrap();
    let g = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("perspective.editText", &json!({})).unwrap();
    s.execute("text.editRange", &json!({"id": id.0, "start": 0, "end": 0, "insert": "Hello "})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let redo = s.doc().unwrap().history.undo.len() + 1;
    let mark = s.execute("history.addBookmark", &json!({"index": redo, "name": "Edited"})).unwrap()["id"].clone();

    s.execute("object.isolate", &json!({"id": g})).unwrap();
    let r = s.execute("history.bookmarks", &json!({})).unwrap();
    assert_eq!(r["bookmarks"].as_array().unwrap().len(), 1);
    assert_eq!((&r["bookmarks"][0]["id"], &r["bookmarks"][0]["index"]), (&mark, &json!(redo)));
}

#[test]
fn isolate_settles_pending_typing_interaction() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, rect) = persp_session();
    let v = crate::ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 200.0, 200.0), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    s.tool_text("abc", v).unwrap();
    assert!(s.in_interaction());

    s.execute("object.isolate", &json!({"id": rect.0})).unwrap();
    assert!(!s.in_interaction(), "isolating another object settles typing interaction");
    let n = node(&s, id);
    let NodeKind::Text(ref t) = n.kind else { panic!("not text") };
    assert_eq!(t.plain_text(), "abc");
}

/// Edit Text ending while a background save writes the file leaves the document saved once the
/// file is written: the flat view is never saved. Saved while editing and edited after: undoing
/// the edit once Edit Text has ended is back at what the file holds.
#[test]
fn ending_edit_text_during_a_save_leaves_the_document_saved() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan, save_with};
    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("perspective.editText", &json!({})).unwrap();
    let uid = s.doc().unwrap().uid;
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": "/x/type.vectorcraft", "modified": 777})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    s.execute("object.exitIsolation", &json!({})).unwrap();
    job.write(|_, _| Ok(())).unwrap();
    job.complete(&mut s, uid);
    assert!(node(&s, id).projection().is_some(), "projected again");
    let st = s.doc().unwrap();
    assert_eq!(st.doc.metadata.modified, Some(777));
    assert!(!st.is_dirty());
    s.execute("perspective.editText", &json!({})).unwrap();
    let plan = save_plan(&s, SaveMode::Save, &json!({"modified": 778})).unwrap();
    save_with(&mut s, plan, |_, _| Ok(())).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    s.execute("text.setText", &json!({"id": id.0, "text": "HELLO WORLD"})).unwrap();
    s.execute("object.exitIsolation", &json!({})).unwrap();
    assert!(s.doc().unwrap().is_dirty());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
}

#[test]
fn symbols_in_perspective_stay_instances() {
    let (mut s, rect) = persp_session();
    s.execute("perspective.release", &json!({"ids": [rect.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    let sym = s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    let _ = sym;
    let r = s.execute("symbol.place", &json!({"name": "Box", "x": 470, "y": 380})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    let n = node(&s, id);
    assert!(matches!(n.kind, NodeKind::SymbolInstance { .. }));
    assert!(n.projection().is_some());
    let baked = vectorcraft_render::effects::bake_document(&s.doc().unwrap().doc).unwrap();
    assert!(!matches!(baked.node(id).unwrap().kind, NodeKind::SymbolInstance { .. }), "exports draw the projected art");
}

/// The art of symbol "Art" in [`art_session`]: 100 × 40 pt, away from the origin.
const ART: Rect = Rect::new(200.0, 300.0, 300.0, 340.0);

/// Where [`placed_art`] and the plain path beside it lie on the page.
const PLACED: Rect = Rect::new(450.0, 360.0, 550.0, 400.0);

fn box_path(d: &mut vectorcraft_doc::Document, r: Rect) -> vectorcraft_doc::Node {
    vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art())
}

fn instance(d: &mut vectorcraft_doc::Document, symbol: &str, xf: craft_geom::Affine) -> vectorcraft_doc::Node {
    vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
}

/// An instance of "Art" whose art lies at [`PLACED`].
fn placed_art(d: &mut vectorcraft_doc::Document) -> vectorcraft_doc::Node {
    instance(d, "Art", craft_geom::Affine::translate((250.0, 60.0)))
}

/// [`persp_session`] with the symbols "Art" (a rectangle at [`ART`]), "Nested" (an instance of "Art",
/// whose art lies at (50, 20)–(150, 60)), "Long" (6000 × 40 pt, 3000 pt to each side of the origin),
/// "Dot" (a path with no size) and "Empty" (a group without objects).
fn art_session() -> Session {
    let mut s = persp_session().0;
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let symbols = [
        ("Art", box_path(d, ART)),
        ("Nested", instance(d, "Art", craft_geom::Affine::translate((-150.0, -280.0)))),
        ("Long", box_path(d, Rect::new(-3000.0, 0.0, 3000.0, 40.0))),
        ("Dot", box_path(d, Rect::new(5.0, 5.0, 5.0, 5.0))),
        ("Empty", vectorcraft_doc::Node::group(d.alloc_id(), vec![])),
    ];
    for (name, art) in symbols {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: std::sync::Arc::new(art) });
    }
    s
}

/// Puts the object `make` builds on top of the first layer.
fn insert(s: &mut Session, make: impl FnOnce(&mut vectorcraft_doc::Document) -> vectorcraft_doc::Node) -> NodeId {
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = d.layers[0].id;
    let n = make(d);
    let id = n.id;
    d.insert(Some(layer), usize::MAX, n).unwrap();
    id
}

/// The box of what `id` draws, in the coordinates of the right plane: its paths' anchors and the
/// corners of its instances' art.
fn box_on_plane(s: &Session, id: NodeId) -> Rect {
    let doc = s.doc().unwrap().doc.clone();
    let symbols = doc.symbol_boxes();
    let hi = grid(s).homography(Plane::Right).unwrap().inverse().unwrap();
    let mut drawn = vec![];
    doc.node(id).unwrap().walk(&mut |n| match &n.kind {
        NodeKind::Path { path, .. } => drawn.extend(path.anchors().map(|(_, _, a)| a.p)),
        _ => drawn.extend(n.drawn_corners(&symbols).into_iter().flatten()),
    });
    let drawn: Vec<Point> = drawn.into_iter().map(|p| hi.apply(p).unwrap()).collect();
    crate::tests_persp_select::bounds_of(&drawn)
}

#[track_caller]
fn assert_same_box(got: Rect, want: Rect, what: &str) {
    for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
        assert!((a - b).abs() < 1e-6, "{what}: {got:?}, not {want:?}");
    }
}

/// Attaching a symbol instance keeps the top-left corner and the proportions of its art, as it does
/// for a path that lies where the art does. It is one undo step.
#[test]
fn attaching_an_instance_keeps_the_corner_and_proportions_of_its_art() {
    use craft_geom::Affine;
    type Make = fn(&mut vectorcraft_doc::Document) -> vectorcraft_doc::Node;
    let cases: [(&str, Make, Rect); 5] = [
        ("an instance", placed_art, PLACED),
        ("nested symbols", |d| instance(d, "Nested", Affine::translate((400.0, 340.0))), PLACED),
        ("a mirrored instance", |d| instance(d, "Art", Affine::new([-1.0, 0.0, 0.0, 1.0, 750.0, 60.0])), PLACED),
        ("a turned instance", |d| instance(d, "Art", Affine::new([0.0, 1.0, -1.0, 0.0, 790.0, 140.0])), Rect::new(450.0, 340.0, 490.0, 440.0)),
        (
            "an instance in a group",
            |d| {
                let art = placed_art(d);
                vectorcraft_doc::Node::group(d.alloc_id(), vec![std::sync::Arc::new(art)])
            },
            PLACED,
        ),
    ];
    for (what, make, at) in cases {
        let mut s = art_session();
        let id = insert(&mut s, make);
        let plain = insert(&mut s, |d| box_path(d, at));
        let flat = node(&s, id);
        let steps = undo_len(&s);
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
        assert_eq!(undo_len(&s), steps + 1, "{what}: one undo step");
        s.execute("perspective.attach", &json!({"ids": [plain.0], "plane": "right"})).unwrap();
        let got = box_on_plane(&s, id);
        assert_same_box(got, box_on_plane(&s, plain), what);
        assert!((got.width() / got.height() - at.width() / at.height()).abs() < 1e-6, "{what}: {got:?} keeps the proportions of {at:?}");
        let corner = grid(&s).to_plane(Plane::Right, Point::new(at.x0, at.y0)).unwrap();
        let corners = [(got.x0, got.y0), (got.x1, got.y0), (got.x1, got.y1), (got.x0, got.y1)];
        assert!(corners.iter().any(|(x, y)| corner.distance(Point::new(*x, *y)) < 1e-6), "{what}: {corner:?} is not a corner of {got:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, id), flat, "{what}: undone");
    }
}

/// An instance that is not in perspective attaches by its art before a perspective move, and Snap to
/// Grid pulls the edges of its art.
#[test]
fn moving_an_instance_in_perspective_places_and_snaps_its_art() {
    let mut s = art_session();
    let id = insert(&mut s, placed_art);
    let plain = insert(&mut s, |d| box_path(d, PLACED));
    for (snap, to) in [(false, 520.0), (true, 507.0)] {
        for id in [id, plain] {
            let p = json!({"ids": [id.0], "plane": "right", "from": [500, 380], "to": [to, 380], "snap": snap});
            s.execute("perspective.move", &p).unwrap();
        }
        assert_same_box(box_on_plane(&s, id), box_on_plane(&s, plain), if snap { "snapped" } else { "moved" });
    }
}

/// Snap to Grid lands an edge of the type's own box on a gridline when a move ends 0.3 pt past it, and
/// moves the type as it moves a path that fills that box.
#[test]
fn moving_type_in_perspective_snaps_its_own_box() {
    let (mut s, _) = persp_session();
    let id = NodeId(s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap()["id"].as_u64().unwrap());
    let flat = node(&s, id).geometric_bounds().unwrap();
    let plain = insert(&mut s, |d| box_path(d, flat));
    for id in [id, plain] {
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    }
    assert_same_box(plane_box(&s, id), plane_box(&s, plain), "attached");
    let g = grid(&s);
    let b = box_on_plane(&s, id);
    let page = g.homography(Plane::Right).unwrap().inverse().unwrap().map_rect_bbox(node(&s, id).geometric_bounds().unwrap()).unwrap();
    assert!(page.height() > b.height() + 1.0, "{page:?} covers more than {b:?}");
    let past = (b.y0 / g.cell).ceil() * g.cell + 0.3 - b.y0;
    let [from, to] = [b.center(), b.center() + craft_geom::Vec2::new(0.0, past)].map(|q| g.to_page(Plane::Right, q).unwrap());
    for id in [id, plain] {
        let p = json!({"ids": [id.0], "from": [from.x, from.y], "to": [to.x, to.y], "snap": true});
        s.execute("perspective.move", &p).unwrap();
    }
    let got = box_on_plane(&s, id);
    let off = [got.y0, got.y1].map(|v| (v - (v / g.cell).round() * g.cell).abs());
    assert!(off[0].min(off[1]) < 1e-6, "{got:?} has no edge on a gridline {} pt apart", g.cell);
    assert_same_box(got, box_on_plane(&s, plain), "snapped");
}

/// Type that was turned before it is attached has the perspective box and the bounds of a path drawn
/// along its own box and turned with it, when it is attached and after a move with Snap to Grid. Edit
/// Text shows it flat about the center of those bounds.
#[test]
fn type_turned_before_it_is_attached_is_measured_by_its_own_box() {
    let (mut s, _) = persp_session();
    let id = NodeId(s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HELLO", "size": 48})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let turned = node(&s, id);
    let NodeKind::Text(t) = &turned.kind else { panic!("type") };
    let outline = craft_geom::shapes::rectangle(t.local_bounds()).transformed(t.xf);
    let plain = insert(&mut s, |d| vectorcraft_doc::Node::path(d.alloc_id(), outline, vectorcraft_doc::Appearance::default_art()));
    for id in [id, plain] {
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    }
    let bounds = |s: &Session, id: NodeId| node(s, id).geometric_bounds().unwrap();
    assert_same_box(plane_box(&s, id), plane_box(&s, plain), "attached");
    assert_same_box(bounds(&s, id), bounds(&s, plain), "bounds when attached");
    for id in [id, plain] {
        let p = json!({"ids": [id.0], "from": [500, 380], "to": [507, 380], "snap": true});
        s.execute("perspective.move", &p).unwrap();
    }
    assert_same_box(plane_box(&s, id), plane_box(&s, plain), "snapped");
    let drawn = bounds(&s, plain);
    assert_same_box(bounds(&s, id), drawn, "bounds when snapped");
    s.execute("perspective.editText", &json!({"id": id.0})).unwrap();
    assert!(node(&s, id).projection().is_none(), "flat while editing");
    assert!(bounds(&s, id).center().distance(drawn.center()) < 1e-6);
}

/// A repeat of an instance is projected about the center of the instance's art.
#[test]
fn attaching_a_repeat_of_an_instance_measures_its_art() {
    let mut s = art_session();
    let repeats = [insert(&mut s, placed_art), insert(&mut s, |d| box_path(d, PLACED))].map(|id| {
        let p = json!({"ids": [id.0], "rows": 1, "cols": 1, "hSpacing": 10, "vSpacing": 10});
        NodeId(s.execute("object.repeat.grid", &p).unwrap()["id"].as_u64().unwrap())
    });
    s.execute("perspective.attach", &json!({"ids": repeats.map(|id| id.0), "plane": "right"})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let symbols = doc.symbol_boxes();
    let [got, want] = repeats.map(|id| doc.node(id).unwrap().geometric_bounds_with(&symbols).unwrap());
    assert_same_box(got, want, "a repeat");
}

/// An envelope that draws `content` on `surface`.
fn envelope(d: &mut vectorcraft_doc::Document, content: vectorcraft_doc::Node, surface: Rect) -> vectorcraft_doc::Node {
    let corners = [(surface.x0, surface.y0), (surface.x1, surface.y0), (surface.x0, surface.y1), (surface.x1, surface.y1)];
    let kind = vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points: corners.map(Point::from).to_vec(), handles: vec![] };
    let kind = NodeKind::Envelope {
        content: vec![std::sync::Arc::new(content)],
        kind: Box::new(kind),
        fidelity: 50.0,
        editing: false,
        options: vectorcraft_doc::live::EnvelopeOptions::NEW,
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    vectorcraft_doc::Node::new(d.alloc_id(), kind)
}

/// A clip group that shows `clipped` through a rectangle at `clip`.
fn clip_group(d: &mut vectorcraft_doc::Document, clip: Rect, clipped: Rect) -> vectorcraft_doc::Node {
    let children = [clip, clipped].map(|r| std::sync::Arc::new(box_path(d, r))).to_vec();
    vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
}

/// A box that [`Plane::Right`] cannot hold when an object at [`PLACED`] is attached to it.
const PAST_THE_HORIZON: Rect = Rect::new(-3000.0, 360.0, -2900.0, 400.0);

/// The perspective box of `id`.
fn plane_box(s: &Session, id: NodeId) -> Rect {
    grid(s).plane_bounds(&s.doc().unwrap().doc, &[id]).unwrap().2
}

/// What an envelope is made from does not keep it off a plane: it attaches, moves and snaps as an
/// envelope does that draws in the same place and whose content lies there.
#[test]
fn an_envelope_goes_onto_a_plane_by_what_it_draws() {
    let mut s = art_session();
    let envelopes = [PAST_THE_HORIZON, PLACED].map(|content| {
        insert(&mut s, |d| {
            let content = box_path(d, content);
            envelope(d, content, PLACED)
        })
    });
    for id in envelopes {
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
        assert_eq!(attached(&s, id), Some((Plane::Right, 0.0)));
    }
    let [far, near] = envelopes;
    assert_same_box(plane_box(&s, far), plane_box(&s, near), "attached");
    for id in envelopes {
        let p = json!({"ids": [id.0], "from": [500, 380], "to": [507, 380], "snap": true});
        s.execute("perspective.move", &p).unwrap();
    }
    assert_same_box(plane_box(&s, far), plane_box(&s, near), "snapped");
}

/// An envelope counts by its own shape on a plane, also when it draws the art of an instance past that
/// shape and past the plane's horizon: it has the perspective box of an envelope of a path there.
#[test]
fn an_envelope_that_draws_past_its_shape_counts_by_its_shape() {
    let mut s = art_session();
    // The envelope draws the 0.02 pt square of the instance 100 pt wide, and so its 6 pt of art 30,000 pt wide.
    let long = insert(&mut s, |d| {
        let content = instance(d, "Long", craft_geom::Affine::new([0.001, 0.0, 0.0, 0.001, 500.0, 380.0]));
        envelope(d, content, PLACED)
    });
    let plain = insert(&mut s, |d| {
        let content = box_path(d, PLACED);
        envelope(d, content, PLACED)
    });
    for id in [long, plain] {
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
        assert_eq!(attached(&s, id), Some((Plane::Right, 0.0)));
    }
    assert_same_box(plane_box(&s, long), plane_box(&s, plain), "attached");
    for id in [long, plain] {
        let p = json!({"ids": [id.0], "from": [500, 380], "to": [507, 380], "snap": true});
        s.execute("perspective.move", &p).unwrap();
    }
    assert_same_box(plane_box(&s, long), plane_box(&s, plain), "snapped");
}

/// An instance whose art reaches past the horizon of its plane, as a grid change can leave it, still
/// moves with the arrow keys. So does a repeat of it, which is moved as a whole.
#[test]
fn an_instance_whose_art_reaches_past_the_horizon_already_still_moves() {
    let mut s = art_session();
    let on_right = |mut n: vectorcraft_doc::Node| {
        persp::set_attachment(&mut n, Plane::Right, 0.0);
        n
    };
    let at = craft_geom::Affine::translate((500.0, 380.0));
    let single = insert(&mut s, |d| on_right(instance(d, "Long", at)));
    let repeat = insert(&mut s, |d| {
        let kind = vectorcraft_doc::RepeatKind::Mirror { angle: 90.0, center: Point::new(500.0, 380.0) };
        let source = vec![std::sync::Arc::new(instance(d, "Long", at))];
        on_right(vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind, source })))
    });
    let hi = grid(&s).homography(Plane::Right).unwrap().inverse().unwrap();
    assert!(hi.apply(Point::new(3500.0, 380.0)).is_none(), "the art reaches past the horizon");
    for id in [single, repeat] {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let (before, steps) = (node(&s, id), undo_len(&s));
        s.execute("perspective.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
        assert_eq!(undo_len(&s), steps + 1);
        assert_ne!(node(&s, id), before);
    }
}

/// The perspective box of a clip group is that of its clipping path when it is attached and after a
/// move that snaps, as for a path that lies where the clipping path does. Clipped art that would lie
/// past the plane's horizon has no place there, and the clip group and the undo history stay as they
/// are.
#[test]
fn a_clip_group_goes_onto_a_plane_by_its_clipping_path() {
    let mut s = art_session();
    let clip = insert(&mut s, |d| clip_group(d, PLACED, Rect::new(420.0, 350.0, 600.0, 420.0)));
    let plain = insert(&mut s, |d| box_path(d, PLACED));
    for id in [clip, plain] {
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    }
    assert_same_box(plane_box(&s, clip), plane_box(&s, plain), "attached");
    for id in [clip, plain] {
        let p = json!({"ids": [id.0], "from": [500, 380], "to": [507, 380], "snap": true});
        s.execute("perspective.move", &p).unwrap();
    }
    assert_same_box(plane_box(&s, clip), plane_box(&s, plain), "snapped");
    // A group of the two halves of the place clips like the whole.
    let halves = insert(&mut s, |d| {
        let halves = [Rect { x1: 500.0, ..PLACED }, Rect { x0: 500.0, ..PLACED }].map(|r| std::sync::Arc::new(box_path(d, r))).to_vec();
        let clip = vectorcraft_doc::Node::group(d.alloc_id(), halves);
        let clipped = box_path(d, Rect::new(420.0, 350.0, 600.0, 420.0));
        let children = [clip, clipped].map(std::sync::Arc::new).to_vec();
        vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
    });
    let plain = insert(&mut s, |d| box_path(d, PLACED));
    for id in [halves, plain] {
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    }
    assert_same_box(plane_box(&s, halves), plane_box(&s, plain), "clipped by a group");
    let past = insert(&mut s, |d| clip_group(d, PLACED, PAST_THE_HORIZON));
    let (flat, steps) = (node(&s, past), undo_len(&s));
    let e = s.execute("perspective.attach", &json!({"ids": [past.0], "plane": "right"})).unwrap_err();
    assert!(e.to_string().contains("horizon"), "{e}");
    assert_eq!((node(&s, past), undo_len(&s)), (flat, steps));
}

/// A clip group on a plane whose clipping paths no longer overlap shows nothing. The arrow keys still
/// move it, measured by its members.
#[test]
fn a_clip_group_that_clips_to_nothing_still_moves_on_its_plane() {
    let mut s = art_session();
    let id = insert(&mut s, |d| {
        let apart = [Rect { x1: 480.0, ..PLACED }, Rect { x0: 520.0, ..PLACED }].map(|r| std::sync::Arc::new(box_path(d, r))).to_vec();
        let mut clip = vectorcraft_doc::Node::group(d.alloc_id(), apart);
        clip.extras_mut().clip_intersect = true;
        let children = [clip, box_path(d, PLACED)].map(std::sync::Arc::new).to_vec();
        let mut n = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        persp::set_attachment(&mut n, Plane::Right, 0.0);
        n
    });
    let plain = insert(&mut s, |d| {
        let mut n = box_path(d, PLACED);
        persp::set_attachment(&mut n, Plane::Right, 0.0);
        n
    });
    assert_same_box(plane_box(&s, id), plane_box(&s, plain), "measured by its members");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let (before, steps) = (node(&s, id), undo_len(&s));
    s.execute("perspective.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
    assert_eq!(undo_len(&s), steps + 1);
    assert_ne!(node(&s, id), before);
}

/// What a clip group draws ends where its clipping type and a path overlap, also when their group is a
/// member of another group.
#[test]
fn clipping_type_in_a_nested_overlap_group_is_measured_by_the_overlap() {
    use std::sync::Arc;
    use vectorcraft_doc::Node;

    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    let (text, letters) = (node(&s, id), drawn_bounds(&s, id));
    let half = Rect::new(letters.x0 - 5.0, letters.y0 - 5.0, letters.center().x, letters.y1 + 5.0);
    let [direct, nested] = [false, true].map(|nested| {
        let id = insert(&mut s, |d| {
            let mut member = text.clone();
            member.id = d.alloc_id();
            let members = vec![Arc::new(member), Arc::new(box_path(d, half))];
            let mut clip = Node::group(d.alloc_id(), members);
            clip.extras_mut().clip_intersect = true;
            if nested {
                clip = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
            }
            let children = vec![Arc::new(clip), Arc::new(box_path(d, half))];
            Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
        });
        let doc = &s.doc().unwrap().doc;
        vectorcraft_render::drawn_bounds(doc, doc.node(id).unwrap()).unwrap()
    });
    assert!(direct.x1 < half.x1 + 0.01, "{direct:?} ends in {half:?}");
    assert_same_box(nested, direct, "in another group");
}

/// Clipping type beside an overlap group is measured with its letters when a member of the overlap has a
/// shadow.
#[test]
fn clipping_type_beside_an_overlap_with_a_shadow_is_measured_with_its_letters() {
    use std::sync::Arc;
    use vectorcraft_doc::Node;

    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    let (text, letters) = (node(&s, id), drawn_bounds(&s, id));
    let corner = Rect::new(letters.x0, letters.y0, letters.x0 + 2.0, letters.y0 + 2.0);
    let id = insert(&mut s, |d| {
        let mut shadowed = box_path(d, corner);
        shadowed.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: json!({"x": 1, "y": 0, "blur": 0}),
            visible: true,
        });
        let mut overlap = Node::group(d.alloc_id(), vec![Arc::new(shadowed), Arc::new(box_path(d, corner))]);
        overlap.extras_mut().clip_intersect = true;
        let mut member = text.clone();
        member.id = d.alloc_id();
        let clip = Node::group(d.alloc_id(), vec![Arc::new(overlap), Arc::new(member)]);
        let children = vec![Arc::new(clip), Arc::new(box_path(d, letters.inflate(20.0, 20.0)))];
        Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
    });
    let doc = &s.doc().unwrap().doc;
    let drawn = vectorcraft_render::drawn_bounds(doc, doc.node(id).unwrap()).unwrap();
    assert_same_box(drawn.inflate(0.01, 0.01).union(letters), drawn.inflate(0.01, 0.01), "the letters are in the box");
}

/// The art of an instance that reaches past the plane's horizon is refused, and the instance and the
/// undo history stay as they are.
#[test]
fn an_instance_whose_art_reaches_past_the_horizon_is_not_attached() {
    let mut s = art_session();
    let id = insert(&mut s, |d| instance(d, "Long", craft_geom::Affine::translate((460.0, 390.0))));
    let (flat, steps) = (node(&s, id), undo_len(&s));
    let e = s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap_err();
    assert!(e.to_string().contains("horizon"), "{e}");
    assert_eq!((node(&s, id), undo_len(&s)), (flat, steps));
}

/// A move that takes only the art of an instance past the plane's horizon is refused, and the
/// instance and the undo history stay as they are. The art lies at least 200 pt to the left of the
/// instance's origin, and the square about that origin stays in front of the viewer.
#[test]
fn moving_the_art_of_an_instance_past_the_horizon_is_refused() {
    let mut s = art_session();
    let id = insert(&mut s, |d| instance(d, "Art", craft_geom::Affine::new([-1.0, 0.0, 0.0, 1.0, 750.0, 60.0])));
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    let (before, steps) = (node(&s, id), undo_len(&s));
    let (from, to) = (Point::new(600.0, 380.0), Point::new(100.0, 380.0));
    let g = grid(&s);
    let offset = g.plane_delta(Plane::Right, 0.0, from, to).unwrap();
    let square = before.geometric_bounds().unwrap();
    for corner in [(square.x0, square.y0), (square.x1, square.y1)] {
        let at = g.to_plane(Plane::Right, Point::from(corner)).unwrap();
        assert!(g.to_page(Plane::Right, at + offset).is_some(), "{corner:?} stays in front of the viewer");
    }
    let p = json!({"ids": [id.0], "from": [from.x, from.y], "to": [to.x, to.y], "snap": false});
    let e = s.execute("perspective.move", &p).unwrap_err();
    assert!(e.to_string().contains("would cross the horizon"), "{e}");
    assert_eq!((node(&s, id), undo_len(&s)), (before, steps));
}

/// A wide image is moved as a whole by the derivative of the move at its center. A move that takes its
/// right edge past the plane's vanishing point that way is refused, although a path in the same place
/// makes the move. The image and the undo history stay as they are.
#[test]
fn moving_an_image_whose_moved_box_would_cross_the_horizon_is_refused() {
    let mut s = art_session();
    // The right edge is 10 pt before the vanishing point at x = 784.
    let place = Rect::new(104.0, 360.0, 774.0, 400.0);
    let image = vectorcraft_doc::ImageObject {
        key: "wide".into(),
        width: 670,
        height: 40,
        xf: craft_geom::Affine::translate((place.x0, place.y0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let [path, image] = [None, Some(image)].map(|image| {
        insert(&mut s, |d| {
            let mut n = match image {
                Some(image) => vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Image(Box::new(image))),
                None => box_path(d, place),
            };
            persp::set_attachment(&mut n, Plane::Right, 0.0);
            n
        })
    });
    assert!((grid(&s).vp_right - 784.0).abs() < 1e-6);
    assert_same_box(plane_box(&s, image), plane_box(&s, path), "before the move");
    let toward_the_viewer = |id: NodeId| json!({"ids": [id.0], "from": [584, 380], "to": [551, 380], "snap": false});
    s.execute("perspective.move", &toward_the_viewer(path)).unwrap();
    let (before, steps) = (node(&s, image), undo_len(&s));
    let e = s.execute("perspective.move", &toward_the_viewer(image)).unwrap_err();
    assert!(e.to_string().contains("would cross the horizon"), "{e}");
    assert_eq!((node(&s, image), undo_len(&s)), (before, steps));
    // A shorter move keeps the whole box in front of the viewer, and the plane can measure it.
    s.execute("perspective.move", &json!({"ids": [image.0], "from": [584, 380], "to": [583, 380], "snap": false})).unwrap();
    assert!(grid(&s).plane_bounds(&s.doc().unwrap().doc, &[image]).is_some());
}

/// A path that lies past the horizon already does not let an image in the same group or blend move past
/// it. The path itself does not keep the group or blend from moving.
#[test]
fn a_member_past_the_horizon_does_not_take_another_one_there() {
    let mut s = art_session();
    let past = Rect::new(800.0, 360.0, 820.0, 400.0);
    let image = vectorcraft_doc::ImageObject {
        key: "wide".into(),
        width: 670,
        height: 40,
        xf: craft_geom::Affine::translate((104.0, 360.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let hi = grid(&s).homography(Plane::Right).unwrap().inverse().unwrap();
    assert!(hi.apply(Point::new(past.x0, past.y0)).is_none(), "the path lies past the horizon");
    let toward_the_viewer = |id: NodeId| json!({"ids": [id.0], "from": [584, 380], "to": [551, 380], "snap": false});
    for what in ["group", "blend"] {
        let [with_path, with_image] = [None, Some(image.clone())].map(|image| {
            insert(&mut s, |d| {
                let other = match image {
                    Some(image) => vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Image(Box::new(image))),
                    None => box_path(d, PLACED),
                };
                let children = [box_path(d, past), other].map(std::sync::Arc::new).to_vec();
                let kind = match what {
                    "group" => NodeKind::Group { children, clip: false },
                    _ => NodeKind::Blend { children, spec: Box::default() },
                };
                let mut n = vectorcraft_doc::Node::new(d.alloc_id(), kind);
                persp::set_attachment(&mut n, Plane::Right, 0.0);
                n
            })
        });
        let before = node(&s, with_path);
        s.execute("perspective.move", &toward_the_viewer(with_path)).unwrap();
        assert_ne!(node(&s, with_path), before, "{what}");
        let (before, steps) = (node(&s, with_image), undo_len(&s));
        let e = s.execute("perspective.move", &toward_the_viewer(with_image)).unwrap_err();
        assert!(e.to_string().contains("would cross the horizon"), "{what}: {e}");
        assert_eq!((node(&s, with_image), undo_len(&s)), (before, steps), "{what}");
    }
}

/// An instance on a plane whose projection puts part of its art behind the viewer can still be moved
/// there, released and attached again.
#[test]
fn an_instance_with_art_behind_the_viewer_still_moves_in_perspective() {
    let mut s = art_session();
    let id = insert(&mut s, |d| instance(d, "Long", craft_geom::Affine::translate((460.0, 390.0))));
    let g = grid(&s);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let n = d.node_mut(id).unwrap();
    // The 20 pt square about the instance's origin lies on the plane in front of the viewer.
    let h = g.keep_shape_homography(Plane::Right, n.geometric_bounds().unwrap()).unwrap();
    assert!(vectorcraft_tools::distort::project_node(n, &h));
    persp::set_attachment(n, Plane::Right, 0.0);
    let symbols = s.doc().unwrap().doc.symbol_boxes();
    assert!(node(&s, id).projected_corners(&symbols).is_none(), "part of the art is behind the viewer");
    drop(symbols);
    let before = node(&s, id).projection();
    s.execute("perspective.move", &json!({"ids": [id.0], "from": [500, 380], "to": [510, 380], "snap": true})).unwrap();
    assert_ne!(node(&s, id).projection(), before);
    s.execute("perspective.release", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(attached(&s, id), None);
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    assert_eq!(attached(&s, id), Some((Plane::Right, 0.0)));
    // An envelope of the instance is measured by its surface and goes onto the plane.
    let bent = insert(&mut s, |d| {
        let mut content = d.node(id).unwrap().clone();
        content.id = d.alloc_id();
        envelope(d, content, PLACED)
    });
    s.execute("perspective.attach", &json!({"ids": [bent.0], "plane": "right"})).unwrap();
    assert_eq!(attached(&s, bent), Some((Plane::Right, 0.0)));
    // A repeat of the instance goes onto the plane and moves there as well.
    let p = json!({"ids": [id.0], "rows": 1, "cols": 1, "hSpacing": 10, "vSpacing": 10});
    let repeat = NodeId(s.execute("object.repeat.grid", &p).unwrap()["id"].as_u64().unwrap());
    s.execute("perspective.attach", &json!({"ids": [repeat.0], "plane": "right"})).unwrap();
    assert!(grid(&s).plane_bounds(&s.doc().unwrap().doc, &[repeat]).is_some(), "the repeat has a perspective box");
    s.execute("perspective.move", &json!({"ids": [repeat.0], "from": [500, 380], "to": [505, 380]})).unwrap();
}

/// An envelope squeezes the art of an instance in it into its own shape, so only that shape counts in
/// perspective. "Long" would reach past the plane's horizon without the envelope, and the origin of
/// "Art" lies far from the envelope. A move takes the center of that shape by the move's distance on
/// the plane, and the shape around it by the projection near that center.
#[test]
fn an_envelope_around_an_instance_counts_as_its_own_shape_in_perspective() {
    for (symbol, at) in [("Long", (500.0, 380.0)), ("Art", (250.0, 60.0))] {
        let mut s = art_session();
        let id = insert(&mut s, |d| instance(d, symbol, craft_geom::Affine::translate(at)));
        let shape = insert(&mut s, |d| box_path(d, PLACED));
        s.execute("select.set", &json!({"ids": [id.0, shape.0]})).unwrap();
        let envelope = NodeId(s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap()["id"].as_u64().unwrap());
        let own_box = |s: &Session| node(s, envelope).geometric_bounds().unwrap();
        assert_same_box(own_box(&s), PLACED, symbol);
        s.execute("perspective.attach", &json!({"ids": [envelope.0], "plane": "right"})).unwrap();
        let before = own_box(&s);
        s.execute("perspective.move", &json!({"ids": [envelope.0], "from": [500, 380], "to": [505, 380]})).unwrap();
        assert_ne!(own_box(&s), before, "{symbol} moves");
        assert_eq!(attached(&s, envelope), Some((Plane::Right, 0.0)), "{symbol}");
        let g = grid(&s);
        let center = |s: &Session| g.to_plane(Plane::Right, own_box(s).center()).unwrap();
        let (before, size) = (center(&s), own_box(&s).size());
        s.execute("perspective.move", &json!({"ids": [envelope.0], "from": [500, 380], "to": [505, 380], "snap": false})).unwrap();
        assert_eq!(attached(&s, envelope), Some((Plane::Right, 0.0)), "{symbol}");
        let offset = g.plane_delta(Plane::Right, 0.0, Point::new(500.0, 380.0), Point::new(505.0, 380.0)).unwrap();
        assert!(offset.hypot() > 1.0, "{offset:?}");
        let moved = center(&s) - before;
        assert!((moved - offset).hypot() < 1e-6, "{symbol}: moved by {moved:?}, not {offset:?}");
        // The move goes toward the vanishing point, so the envelope gets smaller on the page.
        let after = own_box(&s).size();
        assert!(after.width < size.width - 0.1 && after.height < size.height - 0.1, "{symbol}: {after:?}, from {size:?}");
        let (_, _, got) = g.plane_bounds(&s.doc().unwrap().doc, &[envelope]).unwrap();
        let hi = g.homography(Plane::Right).unwrap().inverse().unwrap();
        assert_same_box(got, hi.map_rect_bbox(own_box(&s)).unwrap(), symbol);
    }
}

/// The guides cut the triangle of a mask and its patterned rectangle, as a clipping path keeps its shape
/// whatever its paint. The corners end where the two shapes overlap, not where their boxes do, which share the whole
/// height of 10 pt.
#[test]
fn the_corners_of_a_sliced_instance_end_at_the_overlap_its_mask_clips_to() {
    use craft_geom::{Affine, PathData, SubPath};
    use std::sync::Arc;
    use vectorcraft_doc::{Node, PatternDef, Symbol, SymbolNineSlice};

    let mut s = art_session();
    let id = insert(&mut s, |d| {
        let stamp = instance(d, "Art", Affine::IDENTITY);
        d.patterns.push(PatternDef::new("Symbols", vec![Arc::new(stamp)]));
        let triangle = SubPath::polyline(&[Point::ZERO, Point::new(40.0, 0.0), Point::new(40.0, 10.0)], true);
        let triangle = Node::path(d.alloc_id(), PathData::single(triangle), vectorcraft_doc::Appearance::default_art());
        let mut patterned = box_path(d, Rect::new(5.0, 0.0, 25.0, 10.0));
        patterned.appearance.set_fill(vectorcraft_color::Paint::Pattern { pattern: "Symbols".into(), xf: Affine::IDENTITY });
        let mut mask = Node::group(d.alloc_id(), vec![Arc::new(triangle), Arc::new(patterned)]);
        mask.extras_mut().clip_intersect = true;
        let content = box_path(d, Rect::new(0.0, 0.0, 40.0, 10.0));
        let mut frame = content.clone();
        frame.visible = false;
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(content)], clip: true });
        let art = Node::group(d.alloc_id(), vec![Arc::new(clipped), Arc::new(frame)]);
        d.symbols.push(Symbol { dynamic: false, name: "Masked".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Masked", Some(SymbolNineSlice::default()));
        instance(d, "Masked", Affine::scale_non_uniform(3.0, 1.0))
    });
    let doc = s.doc().unwrap().doc.clone();
    for symbols in [doc.symbol_boxes(), doc.symbol_boxes().with_exact_geometry()] {
        let [a, _, c, _] = doc.node(id).unwrap().drawn_corners(&symbols).unwrap();
        // The rectangle is cut from x 5 to 85, where the triangle is 6.25 pt high.
        let (got, want) = (Rect::from_points(a, c), Rect::new(5.0, 0.0, 85.0, 6.25));
        for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
            assert!((a - b).abs() < 0.01, "{got:?}, not {want:?}");
        }
    }
}

/// The guides lie at x 10 and 30, and the 20 pt between them grow to 100. In a group of a clipping path,
/// two members that lie apart clip to their overlap, which is empty in the symbol's art. The guides place
/// the live one whole, from x 0 to 30, where it covers the path that stays from 2 to 6. The path beside
/// that group is cut from 60 to 115.
#[test]
fn the_corners_of_a_sliced_instance_hold_members_that_overlap_once_the_guides_place_them() {
    use craft_geom::Affine;
    use std::sync::Arc;
    use vectorcraft_doc::{Node, Symbol, SymbolNineSlice};

    let mut s = art_session();
    let id = insert(&mut s, |d| {
        let mut path = |x0: f64, x1: f64| Arc::new(box_path(d, Rect::new(x0, 0.0, x1, 10.0)));
        let (left, woven, beside) = (path(2.0, 6.0), vec![path(8.0, 14.0), path(9.0, 13.0)], path(20.0, 35.0));
        let content = path(0.0, 40.0);
        let live = Node::new(d.alloc_id(), NodeKind::Intertwine { children: woven });
        let mut apart = Node::group(d.alloc_id(), vec![left, Arc::new(live)]);
        apart.extras_mut().clip_intersect = true;
        let mask = Node::group(d.alloc_id(), vec![Arc::new(apart), beside]);
        let mut frame = Node::clone(&content);
        frame.visible = false;
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), content], clip: true });
        let art = Node::group(d.alloc_id(), vec![Arc::new(clipped), Arc::new(frame)]);
        d.symbols.push(Symbol { dynamic: false, name: "Apart".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Apart", Some(SymbolNineSlice::default()));
        instance(d, "Apart", Affine::scale_non_uniform(3.0, 1.0))
    });
    let doc = s.doc().unwrap().doc.clone();
    for symbols in [doc.symbol_boxes(), doc.symbol_boxes().with_exact_geometry()] {
        let [a, _, c, _] = doc.node(id).unwrap().drawn_corners(&symbols).unwrap();
        let (got, want) = (Rect::from_points(a, c), Rect::new(2.0, 0.0, 115.0, 10.0));
        for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
            assert!((a - b).abs() < 0.01, "{got:?}, not {want:?}");
        }
    }
}

/// An instance of a missing symbol, or of one whose art has no box, attaches as the 20 pt square it
/// is measured by elsewhere, and art without a size attaches at the scale of the plane.
#[test]
fn instances_without_measurable_art_attach() {
    for symbol in ["Missing", "Empty", "Dot"] {
        let mut s = art_session();
        let id = insert(&mut s, |d| instance(d, symbol, craft_geom::Affine::translate((470.0, 380.0))));
        s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
        assert!(node(&s, id).projection().is_some(), "{symbol}");
        let b = box_on_plane(&s, id);
        assert!((b.width() - b.height()).abs() < 1e-6, "{symbol}: {b:?}");
        assert_eq!(b.width() > 1.0, symbol != "Dot", "{symbol}: {b:?}");
    }
}

#[test]
fn copies_pastes_and_duplicates_stay_attached() {
    let (mut s, id) = persp_session();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let pasted = *s.doc().unwrap().selection.objects.first().unwrap();
    assert_ne!(pasted, id);
    assert_eq!(attached(&s, pasted), Some((Plane::Right, 0.0)));
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, 30, 0], "copy": true})).unwrap();
    let copy = *s.doc().unwrap().selection.objects.first().unwrap();
    assert_eq!(attached(&s, copy), Some((Plane::Right, 0.0)));
    // Deleting leaves nothing stale behind.
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(grid(&s).attached_plane(copy).is_none());
}

#[test]
fn a_selection_tool_move_keeps_the_attachment_and_type_follows() {
    let (mut s, rect) = persp_session();
    let id = persp_text(&mut s);
    let before = drawn_bounds(&s, id);
    s.execute("select.set", &json!({"ids": [id.0, rect.0]})).unwrap();
    let c = node(&s, rect).geometric_bounds().unwrap().center();
    s.select_tool("selection", ViewInfo::default()).unwrap();
    drag(&mut s, &[c, Point::new(c.x + 25.0, c.y + 10.0), Point::new(c.x + 25.0, c.y + 10.0)], Mods::default());
    assert_eq!(attached(&s, rect), Some((Plane::Right, 0.0)));
    assert_eq!(attached(&s, id), Some((Plane::Right, 0.0)));
    let after = drawn_bounds(&s, id);
    assert!((after.x0 - before.x0 - 25.0).abs() < 1e-6 && (after.y0 - before.y0 - 10.0).abs() < 1e-6, "{before:?} {after:?}");
}

#[test]
fn release_keeps_the_look_of_type_in_perspective() {
    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    let b = drawn_bounds(&s, id);
    s.execute("perspective.release", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(attached(&s, id), None);
    assert_eq!(drawn_bounds(&s, id), b);
    assert!(persp::attachment(&node(&s, id)).is_none());
}

#[test]
fn flare_spiral_and_polar_grid_draw_in_perspective() {
    let (mut s, _) = persp_session();
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": "left"})).unwrap();
    for (tool, pts) in [("spiral", [(300.0, 380.0), (320.0, 390.0), (330.0, 400.0)]), ("polarGrid", [(250.0, 350.0), (280.0, 380.0), (300.0, 410.0)])]
    {
        let n = undo_len(&s);
        s.select_tool(tool, ViewInfo::default()).unwrap();
        drag(&mut s, &pts.map(|(x, y)| Point::new(x, y)), Mods::default());
        assert_eq!(undo_len(&s), n + 1, "{tool}");
        assert_eq!(s.journal.last().unwrap().0, "perspective.draw", "{tool}");
        let id = *s.doc().unwrap().selection.objects.first().unwrap();
        assert_eq!(attached(&s, id).map(|a| a.0), Some(Plane::Left), "{tool}");
    }
    let r = s.execute("perspective.draw", &json!({"command": "shape.flare", "params": {"cx": 300, "cy": 380, "diameter": 40}})).unwrap();
    assert_eq!(attached(&s, NodeId(r["id"].as_u64().unwrap())).map(|a| a.0), Some(Plane::Left));
}

/// Alt-click (Option-click on macOS) with the Flare tool draws one flare with the tool's options as
/// one undo step, without a dialog. On the active plane it is the flare the click-opened Flare Tool
/// Options draw there; without the grid it is drawn flat. A plain click opens the dialog.
#[test]
fn an_alt_click_with_the_flare_tool_draws_the_flare_the_click_dialog_draws() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut s, _) = persp_session();
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": "left"})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("flare", v).unwrap();
    s.set_tool_option_cmd(&json!({"tool": "flare", "values": {"diameter": 40, "rays": 6, "ringsOn": false}})).unwrap();
    let options = s.tool_options_of("flare");
    let at = Point::new(300.0, 380.0);
    let alt = Mods { alt: true, ..Default::default() };
    let alt_click = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(alt), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(alt), v).unwrap()
    };
    let n = undo_len(&s);
    assert_eq!(alt_click(&mut s), vec![], "no dialog");
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(s.journal.last().unwrap().0, "perspective.draw");
    let id = *s.doc().unwrap().selection.objects.first().unwrap();
    assert_eq!(attached(&s, id).map(|a| a.0), Some(Plane::Left));
    let drawn = node(&s, id).geometric_bounds().unwrap();
    assert_eq!(s.tool_options_of("flare"), options, "the click leaves the options as they are");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).is_none());
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(node(&s, id).geometric_bounds(), Some(drawn));
    s.execute("edit.undo", &json!({})).unwrap();
    let params = vectorcraft_tools::extra::flare_params(&options, at, 0.0);
    let (cmd, p) = crate::perspective_click(&s, "shape.flare", &params, at).unwrap();
    let dialog = NodeId(s.execute(&cmd, &p).unwrap()["id"].as_u64().unwrap());
    assert_eq!(node(&s, dialog).geometric_bounds(), Some(drawn), "the flare the dialog's OK draws");
    // A click above the ground plane's horizon draws nothing and reports the error.
    s.execute("perspective.plane.set", &json!({"plane": "ground"})).unwrap();
    let above = grid(&s).horizon - 50.0;
    let n = undo_len(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, above).with_mods(alt), v).unwrap();
    assert!(s.pointer(&PointerEvent::new(PointerKind::Up, at.x, above).with_mods(alt), v).is_err());
    assert_eq!(undo_len(&s), n);
    // Without the grid the flare is drawn flat; a plain click opens the dialog.
    s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    assert_eq!(alt_click(&mut s), vec![]);
    assert_eq!(s.journal.last().unwrap().0, "shape.flare");
    let flat = *s.doc().unwrap().selection.objects.first().unwrap();
    assert_eq!(attached(&s, flat), None);
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
    let ui = s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), v).unwrap();
    assert_eq!(ui, vec![UiRequest::Dialog("flare".into(), json!({"x": at.x, "y": at.y}))]);
}

#[test]
fn click_to_size_dialogs_draw_on_the_active_plane_in_plane_units() {
    let (mut s, _) = persp_session();
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": "right"})).unwrap();
    let at = Point::new(470.0, 300.0);
    let (cmd, p) = crate::perspective_click(&s, "shape.rectangle", &json!({"x": at.x, "y": at.y, "width": 50, "height": 30}), at).unwrap();
    assert_eq!(cmd, "perspective.draw");
    let r = s.execute(&cmd, &p).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let g = grid(&s);
    let hi = g.homography(Plane::Right).unwrap().inverse().unwrap();
    let q: Vec<Point> = node(&s, id).path_data().unwrap().anchors().map(|(_, _, a)| hi.apply(a.p).unwrap()).collect();
    let b = q.iter().skip(1).fold(Rect::from_points(q[0], q[0]), |r, p| r.union_pt(*p));
    assert!((b.width() - 50.0).abs() < 1e-6 && (b.height() - 30.0).abs() < 1e-6, "{b:?}");
    assert!(q.iter().any(|p| (g.homography(Plane::Right).unwrap().apply(*p).unwrap() - at).hypot() < 1e-6), "the click stays a corner");
    // Without a shown grid (or with no active plane) nothing changes.
    s.execute("perspective.plane.set", &json!({"plane": "none"})).unwrap();
    assert!(crate::perspective_click(&s, "shape.rectangle", &json!({}), at).is_none());
}

/// The Ellipse dialog's anchor count reaches the ellipse drawn on the active plane.
#[test]
fn an_ellipse_of_six_anchors_made_by_a_click_draws_on_the_active_plane() {
    let (mut s, _) = persp_session();
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": "right"})).unwrap();
    let at = Point::new(470.0, 300.0);
    let p = json!({"x": at.x, "y": at.y, "width": 50, "height": 30, "anchors": 6});
    let (cmd, p) = crate::perspective_click(&s, "shape.ellipse", &p, at).unwrap();
    let n = undo_len(&s);
    let id = NodeId(s.execute(&cmd, &p).unwrap()["id"].as_u64().unwrap());
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!(attached(&s, id).map(|a| a.0), Some(Plane::Right));
    assert_eq!(node(&s, id).path_data().unwrap().anchor_count(), 6);
}

#[test]
fn the_canvas_draws_type_in_perspective_foreshortened() {
    let (mut s, rect) = persp_session();
    s.execute("edit.clear", &json!({"ids": [rect.0]})).ok();
    let id = persp_text(&mut s);
    let b = drawn_bounds(&s, id);
    let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, b, 2.0, true);
    // The inked height of a strip of columns near each end of the line.
    let height = |x0: f64, x1: f64| {
        let (mut lo, mut hi) = (u32::MAX, 0);
        for x in (x0 * img.width as f64) as u32..(x1 * img.width as f64) as u32 {
            for y in 0..img.height {
                if img.pixel(x, y)[0] < 128 {
                    lo = lo.min(y);
                    hi = hi.max(y);
                }
            }
        }
        hi.saturating_sub(lo)
    };
    let (near, far) = (height(0.0, 0.25), height(0.75, 1.0));
    assert!(near > 10 && far * 100 < near * 97, "near {near} far {far}");
}

#[test]
fn double_clicking_type_in_perspective_edits_it_and_projections_round_trip() {
    let (mut s, _) = persp_session();
    let id = persp_text(&mut s);
    // Saved and opened again: still type, still projected.
    let doc = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(doc.node(id).unwrap().projection(), node(&s, id).projection());
    let v = ViewInfo::default();
    s.select_tool("perspectiveSelection", v).unwrap();
    let c = node(&s, id).geometric_bounds().unwrap().center();
    let r = s.pointer(&vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::DoubleClick, c.x, c.y), v).unwrap();
    assert_eq!(r, vec![crate::UiRequest::SwitchTool("type".into())]);
    assert_eq!(s.doc().unwrap().isolation, Some(id));
    // Saved while editing: the file has it projected.
    let doc = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert!(doc.node(id).unwrap().projection().is_some());
    s.execute("object.exitIsolation", &json!({})).unwrap();
    assert!(node(&s, id).projection().is_some());
}
