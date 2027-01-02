//! #3784: with File Handling › Warn When Type Runs Over an Artboard's Edge on, exports that crop
//! to artboards say when type runs over an artboard's edge, where the part past it isn't drawn.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::*;

const LONG: &str = "This line is much too long for a 300 pt wide artboard";

/// Short words that, in a 400 pt wide frame 20 pt from the left edge, run past 300 pt on its first
/// line in any font, and fit in two lines of 24 pt type.
const WRAPPING: &str = "ab ab ab ab ab ab ab ab ab ab ab ab ab ab ab";

/// A 300 × 200 pt document, with the warning turned on.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    warn(&mut s, true);
    s
}

/// Turns File Handling › Warn When Type Runs Over an Artboard's Edge on or off.
fn warn(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "warnTypeOverArtboardEdge", "value": on})).unwrap();
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// Point type at (x, y) in 24 pt.
fn point(s: &mut Session, x: f64, y: f64, text: &str) -> NodeId {
    id_of(&s.execute("text.create", &json!({"x": x, "y": y, "text": text, "size": 24})).unwrap())
}

/// The warnings of `document.export {format, …options}` about type over an artboard's edge.
fn edge_warnings(s: &mut Session, format: &str, options: Value) -> Vec<String> {
    let mut p = json!({ "format": format });
    if let (Some(p), Some(o)) = (p.as_object_mut(), options.as_object()) {
        p.extend(o.clone());
    }
    let v = s.execute("document.export", &p).unwrap();
    v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|w| w.contains("text object") && w.contains("edge"))
        .map(str::to_string)
        .collect()
}

/// The exports that crop to the artboards, with the options that pick the first one.
fn cropping() -> [(&'static str, Value); 9] {
    [
        ("pdf", json!({})),
        ("png", json!({})),
        ("jpg", json!({})),
        ("tiff", json!({})),
        ("emf", json!({})),
        ("hpgl", json!({})),
        ("svg", json!({"range": "1"})),
        ("eps", json!({"useArtboards": true, "range": "1"})),
        ("pdf", json!({"range": "1"})),
    ]
}

fn one(id: NodeId) -> String {
    format!("1 text object runs over the edge of its artboard: the part past the edge isn't drawn in the export (id {})", id.0)
}

#[test]
fn type_over_the_artboard_edge_is_named_by_every_export_that_crops() {
    let mut s = session();
    let id = point(&mut s, 20.0, 100.0, LONG);
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), [one(id)], "{format} {options}");
    }
}

#[test]
fn exports_that_hold_all_the_art_say_nothing() {
    let mut s = session();
    point(&mut s, 20.0, 100.0, LONG);
    // An SVG of the whole document, an EPS of the art's bounds, a WMF, CMX page or DXF drawing (art over its
    // edge is written whole) and a .ai file (its editing data) hold the whole line.
    for format in ["svg", "eps", "wmf", "cmx", "dxf", "ai"] {
        assert_eq!(edge_warnings(&mut s, format, json!({})), Vec::<String>::new(), "{format}");
    }
}

#[test]
fn type_inside_or_wholly_outside_the_artboard_is_left_alone() {
    let mut s = session();
    point(&mut s, 20.0, 100.0, "Fits");
    // A note on the pasteboard, past the right edge.
    point(&mut s, 400.0, 100.0, LONG);
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), Vec::<String>::new(), "{format} {options}");
    }
}

#[test]
fn hidden_type_and_type_on_a_template_layer_are_left_alone() {
    let mut s = session();
    let id = point(&mut s, 20.0, 100.0, LONG);
    s.execute("object.setProps", &json!({"ids": [id.0], "visible": false})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), Vec::<String>::new());
    s.execute("object.setProps", &json!({"ids": [id.0], "visible": true})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.setProps", &json!({"id": layer.0, "template": true})).unwrap();
    assert_eq!(edge_warnings(&mut s, "png", json!({})), Vec::<String>::new());
}

#[test]
fn type_on_a_layer_that_does_not_print_is_named_only_where_it_is_drawn() {
    let mut s = session();
    point(&mut s, 20.0, 100.0, LONG);
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.setProps", &json!({"id": layer.0, "printable": false})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), Vec::<String>::new());
    assert_eq!(edge_warnings(&mut s, "pdf", json!({"includeNonPrinting": true})).len(), 1);
    assert_eq!(edge_warnings(&mut s, "png", json!({})).len(), 1);
}

#[test]
fn type_cut_by_its_own_clipping_path_inside_the_artboard_is_left_alone() {
    let mut s = session();
    let text = point(&mut s, 20.0, 100.0, LONG);
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 200, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [text.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), Vec::<String>::new(), "{format} {options}");
    }
    // A clipping path that itself reaches past the edge lets the type run over it.
    s.execute("object.move", &json!({"ids": [mask.0], "dx": 150, "dy": 0})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(text)]);
}

#[test]
fn area_type_is_judged_by_its_glyphs_not_its_frame() {
    let mut s = session();
    // The frame reaches past the right edge, the words stay well inside it.
    let v = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Short", "size": 24, "area": {"width": 400, "height": 60}})).unwrap();
    assert!(v.get("overflow").is_none(), "{v}");
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), Vec::<String>::new());
    // Words that fill the 400 pt wide frame's first line do cross it, whatever the font.
    let id = id_of(&v);
    s.execute("text.setText", &json!({"id": v["id"], "text": WRAPPING})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(id)]);
}

#[test]
fn type_flush_with_the_edges_is_inside() {
    let mut s = session();
    // The glyphs' box, not the line's: a cap height under the top edge, a baseline on the bottom
    // one (nothing below it in "HI").
    let top = point(&mut s, 0.0, 18.0, "HI");
    let bottom = point(&mut s, 0.0, 200.0, "HI");
    let ink = |s: &Session, id: NodeId| {
        crate::cmd::pathops::text_outline(match &s.doc().unwrap().doc.node(id).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => t,
            k => panic!("not text: {k:?}"),
        })
    };
    let (t, b) = (ink(&s, top).bounds().unwrap(), ink(&s, bottom).bounds().unwrap());
    assert!(t.y0 >= 0.0 && b.y1 <= 200.0, "{t:?} {b:?}");
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), Vec::<String>::new());
}

#[test]
fn type_across_two_artboards_is_named_on_both_and_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    warn(&mut s, true);
    let (a, b) = {
        let d = &s.doc().unwrap().doc;
        (d.artboards[0].rect, d.artboards[1].rect)
    };
    assert!(b.x0 > a.x1, "side by side: {a:?} {b:?}");
    let v = s.execute("text.create", &json!({"x": a.x1 - 40.0, "y": 100, "text": LONG, "size": 24})).unwrap();
    let id = id_of(&v);
    let right = v["bounds"]["x"].as_f64().unwrap() + v["bounds"]["width"].as_f64().unwrap();
    assert!(right > b.x0 + 10.0, "reaches into the second artboard: {v}");
    // Both pages cut it: one warning naming it once.
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(id)]);
    assert_eq!(edge_warnings(&mut s, "pdf", json!({"range": "1"})), [one(id)]);
    assert_eq!(edge_warnings(&mut s, "pdf", json!({"range": "2"})), [one(id)]);
}

#[test]
fn many_objects_are_counted_past_twenty() {
    let mut s = session();
    let ids: Vec<NodeId> = (0..23).map(|i| point(&mut s, 20.0, 20.0 + 8.0 * f64::from(i), LONG)).collect();
    let w = edge_warnings(&mut s, "pdf", json!({}));
    let named = ids[..20].iter().map(|i| i.0.to_string()).collect::<Vec<_>>().join(", ");
    assert_eq!(
        w,
        [format!(
            "23 text objects run over the edges of their artboards: the parts past the edges aren't drawn in the export (ids {named} and 3 more)"
        )]
    );
}

#[test]
fn two_objects_read_in_the_plural() {
    let mut s = session();
    let a = point(&mut s, 20.0, 60.0, LONG);
    let b = point(&mut s, -100.0, 140.0, LONG);
    assert_eq!(
        edge_warnings(&mut s, "png", json!({})),
        [format!("2 text objects run over the edges of their artboards: the parts past the edges aren't drawn in the export (ids {}, {})", a.0, b.0)]
    );
}

#[test]
fn type_in_a_group_with_an_effect_of_its_own_is_named() {
    let mut s = session();
    let id = point(&mut s, 20.0, 100.0, LONG);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    // The group prints where its effect paints, so its members are walked without the areas.
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow"})).unwrap();
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), [one(id)], "{format} {options}");
    }
}

#[test]
fn type_in_a_group_moved_by_an_effect_is_judged_where_it_is_drawn() {
    let mut s = session();
    let id = point(&mut s, 250.0, 100.0, "Moved");
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 240, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [id.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(id)]);
    // The Transform effect draws the type and its clipping path 200 pt further left, off the edge.
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": -200}, "item": null})).unwrap();
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), Vec::<String>::new(), "{format} {options}");
    }
    let inside = point(&mut s, 220.0, 180.0, "Moved");
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), Vec::<String>::new());
    s.execute("select.set", &json!({"ids": [inside.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 50}, "item": null})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(inside)]);
}

/// An export of a document full of type builds outlines only of the type that paints over an edge.
#[test]
fn only_type_that_paints_over_an_edge_is_outlined() {
    use crate::cmd::fonts::EDGE_OUTLINES;

    let mut s = session();
    for i in 0..5 {
        point(&mut s, 20.0, 30.0 + 30.0 * f64::from(i), "Fits");
        point(&mut s, 400.0, 30.0 + 30.0 * f64::from(i), LONG);
    }
    EDGE_OUTLINES.set(0);
    assert_eq!(edge_warnings(&mut s, "png", json!({})), Vec::<String>::new());
    assert_eq!(EDGE_OUTLINES.get(), 0);
    let id = point(&mut s, 20.0, 190.0, LONG);
    assert_eq!(edge_warnings(&mut s, "png", json!({})), [one(id)]);
    assert_eq!(EDGE_OUTLINES.get(), 1);
}

/// Type beside a brushed path is measured once, also in a group whose effect makes other art for the
/// check of the brush. A Trap effect keeps the type in that art.
#[test]
fn type_in_a_group_whose_brushes_are_checked_after_its_effect_is_measured_once() {
    use crate::cmd::fonts::EDGE_OUTLINES;

    let mut s = session();
    let dot = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap());
    s.execute("brush.new", &json!({"type": "scatter", "name": "Dots", "ids": [dot.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [dot.0]})).unwrap();
    let shape = id_of(&s.execute("shape.rectangle", &json!({"x": 40, "y": 20, "width": 100, "height": 40})).unwrap());
    s.execute("brush.apply", &json!({"name": "Dots", "ids": [shape.0]})).unwrap();
    let id = point(&mut s, 20.0, 190.0, LONG);
    group_with(&mut s, &[shape, id], "pathfinder.trap", json!({}));
    EDGE_OUTLINES.set(0);
    assert_eq!(edge_warnings(&mut s, "png", json!({})), [one(id)]);
    assert_eq!(EDGE_OUTLINES.get(), 1);
}

#[test]
fn type_inside_one_artboard_and_over_the_edge_of_an_overlapping_one_is_named() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 150, "y": 0, "width": 300, "height": 200})).unwrap();
    let v = s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Twenty characters ok", "size": 24})).unwrap();
    let id = id_of(&v);
    let right = v["bounds"]["x"].as_f64().unwrap() + v["bounds"]["width"].as_f64().unwrap();
    assert!(right > 160.0 && right < 290.0, "inside the first artboard, into the second: {v}");
    // The second page cuts it, though the first holds all of it.
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(id)]);
    assert_eq!(edge_warnings(&mut s, "pdf", json!({"range": "2"})), [one(id)]);
    assert_eq!(edge_warnings(&mut s, "pdf", json!({"range": "1"})), Vec::<String>::new());
}

#[test]
fn type_cut_by_the_clipping_path_of_a_clip_group_with_an_effect_is_left_alone() {
    let mut s = session();
    let text = point(&mut s, 20.0, 100.0, LONG);
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 200, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [text.0, mask.0]})).unwrap();
    let group = s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [group["id"]]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow"})).unwrap();
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), Vec::<String>::new(), "{format} {options}");
    }
}

#[test]
fn a_drop_shadow_past_the_edge_does_not_widen_the_clipping_path() {
    let mut s = session();
    let text = point(&mut s, 20.0, 100.0, LONG);
    // The clipping path ends 4 pt short of the right edge; the group's shadow paints past it.
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 286, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [text.0, mask.0]})).unwrap();
    let group = s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [group["id"]]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow"})).unwrap();
    let painted = {
        let d = &s.doc().unwrap().doc;
        vectorcraft_render::painted_bounds(d, d.node(id_of(&group)).unwrap()).unwrap()
    };
    assert!(painted.x1 > 300.0, "the shadow paints past the edge: {painted:?}");
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), Vec::<String>::new(), "{format} {options}");
    }
}

#[test]
fn a_miter_spike_past_the_edge_is_named() {
    let mut s = session();
    let id = point(&mut s, 100.0, 100.0, "k");
    s.execute(
        "text.setRangeStyle",
        &json!({"id": id.0, "stroke": "#000000", "strokeWidth": 6, "strokeOptions": {"join": "miter", "miterLimit": 10}}),
    )
    .unwrap();
    let t = |s: &Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    };
    // Put the glyph's right side 1 pt inside the right edge with the stroke's even reach.
    let ink = crate::cmd::pathops::text_outline(&t(&s)).bounds().unwrap();
    let dx = 300.0 - t(&s).char_stroke_outset() - 1.0 - ink.x1;
    s.execute("object.move", &json!({"ids": [id.0], "dx": dx, "dy": 0})).unwrap();
    let t = t(&s);
    let outline = crate::cmd::pathops::text_outline(&t);
    let ink = outline.bounds().unwrap();
    assert!(ink.x1 + t.char_stroke_outset() < 300.0, "{ink:?}");
    let stroked = t.runs[0].style.stroke_layer().bounds_on(&outline.to_bezpath(), ink);
    assert!(stroked.x1 > 300.5, "the spike at the arm of the k crosses the edge: {stroked:?}");
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(id)]);
}

#[test]
fn a_round_joined_stroke_inside_the_edge_is_left_alone() {
    let mut s = session();
    let id = point(&mut s, 100.0, 100.0, "k");
    s.execute(
        "text.setRangeStyle",
        &json!({"id": id.0, "stroke": "#000000", "strokeWidth": 6, "strokeOptions": {"join": "round", "miterLimit": 10}}),
    )
    .unwrap();
    let t = |s: &Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    };
    // Within the miter limit's reach of the right edge, but no spike to cross it.
    let ink = crate::cmd::pathops::text_outline(&t(&s)).bounds().unwrap();
    let dx = 300.0 - t(&s).char_stroke_outset() - 1.0 - ink.x1;
    s.execute("object.move", &json!({"ids": [id.0], "dx": dx, "dy": 0})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), Vec::<String>::new());
}

/// A clipping path whose bounds cross the edge but whose shape doesn't reach past it over the type
/// (a compound path of two rectangles, the second off the artboard beside the line, not over it)
/// shows none of the type past the edge.
#[test]
fn a_compound_clipping_path_is_judged_by_its_shape_not_its_bounds() {
    let mut s = session();
    let text = point(&mut s, 20.0, 100.0, LONG);
    let inside = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 200, "height": 100})).unwrap());
    let away = id_of(&s.execute("shape.rectangle", &json!({"x": 350, "y": 0, "width": 50, "height": 20})).unwrap());
    s.execute("select.set", &json!({"ids": [inside.0, away.0]})).unwrap();
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let b = s.doc().unwrap().doc.node(compound).unwrap().geometric_bounds().unwrap();
    assert!(b.x1 > 300.0 && b.y1 > 100.0, "its bounds reach past the edge, over the line: {b:?}");
    s.execute("select.set", &json!({"ids": [text.0, compound.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), Vec::<String>::new(), "{format} {options}");
    }
    // Moved so the second rectangle lies over the line across the edge, it shows the type there.
    s.execute("object.move", &json!({"ids": [compound.0], "dx": -60, "dy": 80})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(text)]);
}

/// Type whose glyphs and even stroke lie past the left edge, with only a miter spike reaching onto
/// the artboard, is cut by that edge too: what type paints (the cull before the edge check) takes
/// its strokes' full miter reach, so the spike is never culled with it.
#[test]
fn a_miter_spike_alone_reaching_onto_the_artboard_is_named() {
    let mut s = session();
    let id = point(&mut s, 100.0, 100.0, "k");
    s.execute(
        "text.setRangeStyle",
        &json!({"id": id.0, "stroke": "#000000", "strokeWidth": 6, "strokeOptions": {"join": "miter", "miterLimit": 10}}),
    )
    .unwrap();
    let t = |s: &Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => (**t).clone(),
        k => panic!("not text: {k:?}"),
    };
    // The glyph's right side, with the stroke's even reach, 1 pt left of the left edge.
    let ink = crate::cmd::pathops::text_outline(&t(&s)).bounds().unwrap();
    let dx = -t(&s).char_stroke_outset() - 1.0 - ink.x1;
    s.execute("object.move", &json!({"ids": [id.0], "dx": dx, "dy": 0})).unwrap();
    let painted = vectorcraft_render::painted_bounds(&s.doc().unwrap().doc, s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let t = t(&s);
    let outline = crate::cmd::pathops::text_outline(&t);
    let ink = outline.bounds().unwrap();
    assert!(ink.x1 + t.char_stroke_outset() < 0.0, "the glyph and its even stroke are off the artboard: {ink:?}");
    let stroked = t.runs[0].style.stroke_layer().bounds_on(&outline.to_bezpath(), ink);
    assert!(stroked.x1 > 0.5, "the spike at the arm of the k reaches onto the artboard: {stroked:?}");
    assert!(painted.x1 >= stroked.x1, "the painted bounds hold the spike: {painted:?} {stroked:?}");
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(id)]);
}

/// A clip group whose clipping path has nothing to clip by (here one turned into a guide, as a
/// file can hold it; a symbol instance is another) hides the type it clips, as the renderer and the
/// PDF and SVG writers do: nothing of it is drawn, so nothing is cut off, even where the clipping
/// path's box crosses the edge.
#[test]
fn type_hidden_by_a_clipping_path_with_nothing_to_clip_by_is_left_alone() {
    let mut s = session();
    let text = point(&mut s, 20.0, 100.0, LONG);
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 400, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [text.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(text)], "a clipping path past the edge shows the type there");
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    if let vectorcraft_doc::NodeKind::Path { guide, .. } = &mut d.node_mut(mask).unwrap().kind {
        *guide = true;
    }
    let clip = s.doc().unwrap().doc.node(mask).unwrap();
    assert!(clip.geometric_bounds().is_some_and(|b| b.x1 > 300.0));
    assert!(vectorcraft_render::effects::clip_outline(clip).is_none(), "nothing to clip by");
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), Vec::<String>::new(), "{format} {options}");
    }
}

/// While the warning is off no type is measured against the edges: no outline is built, on or over an edge.
#[test]
fn no_type_is_measured_while_the_warning_is_off() {
    use crate::cmd::fonts::EDGE_OUTLINES;

    let mut s = session();
    point(&mut s, 20.0, 100.0, LONG);
    for on in [false, true, false] {
        warn(&mut s, on);
        EDGE_OUTLINES.set(0);
        for (format, options) in cropping() {
            assert_eq!(edge_warnings(&mut s, format, options.clone()).len(), usize::from(on), "{on}: {format} {options}");
        }
        assert_eq!(EDGE_OUTLINES.get() > 0, on, "type measured: {}", EDGE_OUTLINES.get());
    }
}

/// The bounds of the glyphs of type `id`, where it lies.
fn glyphs(s: &Session, id: NodeId) -> craft_geom::Rect {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    vectorcraft_render::effects::outline_text(n).and_then(|o| o.geometric_bounds()).unwrap()
}

/// What object `id` paints, its effects applied.
fn painted(s: &Session, id: NodeId) -> craft_geom::Rect {
    let d = &s.doc().unwrap().doc;
    vectorcraft_render::painted_bounds(d, d.node(id).unwrap()).unwrap()
}

/// Groups `ids` and gives the group `effect` with `params`. → the group.
fn group_with(s: &mut Session, ids: &[NodeId], effect: &str, params: Value) -> NodeId {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": effect, "params": params, "item": null})).unwrap();
    group
}

/// Type in a group that its Transform effect scales is judged where the group draws it: type over
/// the edge where it lies but drawn inside is left alone, type off the artboard where it lies but
/// drawn over the edge is named.
#[test]
fn type_in_a_scaled_group_is_judged_where_the_group_draws_it() {
    let mut s = session();
    let over = point(&mut s, 0.0, 60.0, "This line is too long");
    // Its glyphs over the edge where they lie and inside at half their size, whatever the font:
    // the left end at 300 - 3/4 of the width puts the right end a quarter of the width past 300.
    let g = glyphs(&s, over);
    let w = g.width();
    assert!(w > 120.0, "wide enough to leave room on both sides: {w}");
    s.execute("object.move", &json!({"ids": [over.0], "dx": 300.0 - 0.75 * w - g.x0, "dy": 0})).unwrap();
    let left = glyphs(&s, over).x0;
    assert!(left + w > 310.0 && left + w / 2.0 < 290.0, "over the edge, inside at half its size: {w}");
    // A word off the artboard that half the size about `left` takes to the edge: its center at
    // 600 - left.
    let off = point(&mut s, 0.0, 150.0, "Fitsfits");
    let at = glyphs(&s, off);
    s.execute("object.move", &json!({"ids": [off.0], "dx": 600.0 - left - at.center().x, "dy": 0})).unwrap();
    assert!(glyphs(&s, off).x0 > 310.0, "off the artboard: {:?}", glyphs(&s, off));
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(over)]);
    // Half the size from the group's top left corner: the first line inside, the word over the edge.
    let group = group_with(&mut s, &[over, off], "distort.transform", json!({"scaleH": 50, "scaleV": 50, "reference": 0}));
    assert!(painted(&s, group).x1 > 300.0, "the group still crosses the edge: {:?}", painted(&s, group));
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), [one(off)], "{format} {options}");
    }
}

/// Type in a group that a warp bends over the top edge is named, as the group draws it there.
#[test]
fn type_in_a_warped_group_is_judged_where_the_group_draws_it() {
    let mut s = session();
    let id = point(&mut s, 50.0, 30.0, "Warped type");
    let top = glyphs(&s, id).y0;
    s.execute("object.move", &json!({"ids": [id.0], "dx": 0, "dy": 4.0 - top})).unwrap();
    assert!(glyphs(&s, id).y0 > 2.0, "inside where it lies: {:?}", glyphs(&s, id));
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), Vec::<String>::new());
    let group = group_with(&mut s, &[id], "warp.arc", json!({"bend": 100}));
    assert!(painted(&s, group).y0 < 0.0, "the arc bends it over the top edge: {:?}", painted(&s, group));
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(id)]);
    assert_eq!(edge_warnings(&mut s, "png", json!({})), [one(id)]);
}

/// Warped type (an envelope made with a warp) is judged where the envelope draws it.
#[test]
fn warped_type_is_judged_where_the_envelope_draws_it() {
    let mut s = session();
    let id = point(&mut s, 50.0, 30.0, "Warped type");
    let top = glyphs(&s, id).y0;
    s.execute("object.move", &json!({"ids": [id.0], "dx": 0, "dy": 4.0 - top})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), Vec::<String>::new());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let envelope = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 100})).unwrap());
    assert!(painted(&s, envelope).y0 < 0.0, "the arc bends it over the top edge: {:?}", painted(&s, envelope));
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(id)]);
    assert_eq!(edge_warnings(&mut s, "png", json!({})), [one(id)]);
}

/// A clipping path that ends past the edge between two words shows neither past it: each glyph is
/// cut by the clipping path on its own, not one box round them all.
#[test]
fn a_clipping_path_is_judged_against_each_glyph() {
    let mut s = session();
    let id = point(&mut s, 0.0, 100.0, "H          H");
    let contours = |s: &Session| {
        let t = match &s.doc().unwrap().doc.node(id).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => (**t).clone(),
            k => panic!("not text: {k:?}"),
        };
        let outline = crate::cmd::pathops::text_outline(&t);
        outline.subpaths.iter().filter_map(|sub| craft_geom::PathData::new(vec![sub.clone()]).bounds()).collect::<Vec<_>>()
    };
    // The first H ends 10 pt before the edge, the second starts 15 pt past it at least.
    let dx = 290.0 - contours(&s)[0].x1;
    s.execute("object.move", &json!({"ids": [id.0], "dx": dx, "dy": 0})).unwrap();
    let c = contours(&s);
    assert!(c.iter().all(|b| b.x1 < 295.0 || b.x0 > 315.0), "nothing between 295 and 315: {c:?}");
    assert!(c.iter().any(|b| b.x0 > 315.0), "{c:?}");
    // The clipping path ends at 310, between the two letters.
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 300, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [id.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, options.clone()), Vec::<String>::new(), "{format} {options}");
    }
    // Moved 100 pt to the right, it shows the second H past the edge as well.
    s.execute("object.move", &json!({"ids": [mask.0], "dx": 100, "dy": 0})).unwrap();
    assert_eq!(edge_warnings(&mut s, "pdf", json!({})), [one(id)]);
}

/// A clipping path's outline is made once for all the glyphs it cuts, and only the glyphs across
/// the edge are cut to it: those inside the page or past it lie where they are cut.
#[test]
fn a_clipping_path_is_outlined_once_and_cuts_only_the_glyphs_across_the_edge() {
    use crate::cmd::fonts::{CLIP_CUTS, CLIP_OUTLINES, EDGE_OUTLINES};

    let mut s = session();
    let id = point(&mut s, 0.0, 100.0, &"H".repeat(40));
    assert!(glyphs(&s, id).x1 > 400.0, "{:?}", glyphs(&s, id));
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": -10, "y": 50, "width": 500, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [id.0, mask.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    for (format, options) in cropping() {
        EDGE_OUTLINES.set(0);
        CLIP_OUTLINES.set(0);
        CLIP_CUTS.set(0);
        assert_eq!(edge_warnings(&mut s, format, options.clone()), [one(id)], "{format} {options}");
        let measured = EDGE_OUTLINES.get();
        assert!(measured > 0, "{format}");
        assert_eq!(CLIP_OUTLINES.get(), measured, "one outline each time the type is measured: {format}");
        assert!(CLIP_CUTS.get() <= measured, "one cut, of the glyph across the edge: {} for {measured} ({format})", CLIP_CUTS.get());
    }
}
