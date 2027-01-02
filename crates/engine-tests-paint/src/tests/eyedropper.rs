//! Eyedropper Options and modes (M3.52): the Picks Up / Applies trees, type attributes, Alt-click
//! (reverse) and Shift+Alt-click (append), image pixels, colour models and the preference.

use craft_geom::Point;
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{ImageBlob, ImageObject, Justify, LineCap, Node, NodeKind};
use vectorcraft_engine::cmd::CHARACTER_BLEND_WARNING;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

include!("../../../engine/src/tests/support/eyedropper.rs");

fn click(s: &mut Session, x: f64, y: f64, mods: Mods) {
    s.select_tool("eyedropper", ViewInfo::default()).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, x, y).with_mods(mods), ViewInfo::default()).unwrap();
}

/// Two synthetic overlapping rectangles supply editable parts and hidden construction paths.
fn live_paint_sampling_selection(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    use vectorcraft_tools::builder::{edge_near, face_at};

    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.default", &json!({})).unwrap();
    let a = rect(s, 10.0);
    let b = rect(s, 35.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let group = id_of(s.execute("livePaint.make", &json!({})).unwrap());
    let art = node(s, group);
    let face = face_at(&art, Point::new(20.0, 35.0)).unwrap().id;
    let edge = edge_near(&art, Point::new(10.0, 35.0), 0.5).unwrap().id;
    s.select_tool("livePaintSelection", ViewInfo::default()).unwrap();
    s.execute("select.set", &json!({"ids": [face.0, edge.0]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![face, edge]);
    (group, face, edge)
}

fn assert_sampling_leaves_other_live_paint_art(s: &Session, before: &Node, face: NodeId, edge: NodeId) {
    let after = node(s, before.id);
    assert_eq!(after.appearance, before.appearance);
    assert_eq!(after.opacity, before.opacity);
    assert_eq!(after.blend, before.blend);
    let untouched = |group: &Node| group.children().unwrap().iter().filter(|n| n.id != face && n.id != edge).cloned().collect::<Vec<_>>();
    assert_eq!(untouched(&after), untouched(before), "unselected parts and hidden construction paths");
}

#[test]
fn live_paint_selection_sampling_copies_appearance_to_selected_parts_and_defaults() {
    let mut s = session();
    let src = rect(&mut s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#d52b38"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#254ac7"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 5, "cap": "round"})).unwrap();
    let source = node(&s, src);
    let (group, face, edge) = live_paint_sampling_selection(&mut s);
    s.execute("eyedropper.setOptions", &json!({"pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let undo = undo_len(&s);
    let edge_weight = node(&s, edge).appearance.stroke_width();
    let default_weight = s.paint.stroke_width;
    let v = ViewInfo::default();
    let press = PointerEvent::new(PointerKind::Down, 325.0, 35.0).with_mods(Mods { alt: true, ..Default::default() });

    s.pointer(&press, v).unwrap();
    let picked_fill = source.appearance.fill_paint();
    let picked_stroke = source.appearance.stroke_paint();
    assert_eq!(node(&s, face).appearance.fill_paint(), picked_fill);
    let styled_edge = node(&s, edge);
    assert_eq!(styled_edge.appearance.stroke_paint(), picked_stroke);
    assert_eq!(styled_edge.appearance.stroke().unwrap().cap, source.appearance.stroke().unwrap().cap);
    assert_eq!(styled_edge.appearance.stroke_width(), edge_weight, "the pickup option keeps the edge weight");
    let strokes = |n: &Node| n.appearance.items.iter().filter(|item| !item.is_fill()).count();
    assert_eq!(strokes(&styled_edge), strokes(before.node(edge).unwrap()), "the existing stroke takes the pick");
    assert_eq!((&s.paint.fill, &s.paint.stroke, s.paint.stroke_width), (&picked_fill, &picked_stroke, default_weight));
    let after_press = s.doc().unwrap().doc.clone();
    s.pointer(&PointerEvent::new(PointerKind::Up, 325.0, 35.0), v).unwrap();
    assert_eq!(s.doc().unwrap().doc, after_press);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(s.tool_id(), "livePaintSelection");
    assert_eq!(node(&s, src), source);
    assert_sampling_leaves_other_live_paint_art(&s, before.node(group).unwrap(), face, edge);
    assert_eq!(undo_len(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before, "one undo restores both parts' paint");
}

#[test]
fn live_paint_selection_sampling_with_shift_uses_the_active_paint_and_the_point_color() {
    let mut s = session();
    let src = rect(&mut s, 300.0);
    s.execute(
        "paint.setFill",
        &json!({"gradient": {
            "start": [300, 35], "end": [350, 35],
            "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]
        }}),
    )
    .unwrap();
    let source = node(&s, src);
    let (group, face, edge) = live_paint_sampling_selection(&mut s);
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let v = ViewInfo::default();
    let mods = Mods { alt: true, shift: true, ..Default::default() };
    for fill_active in [true, false] {
        s.fill_active = fill_active;
        let undo = undo_len(&s);
        let defaults = s.paint.clone();
        let press = PointerEvent::new(PointerKind::Down, 325.0, 35.0).with_mods(mods);
        s.pointer(&press, v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 325.0, 35.0).with_mods(mods), v).unwrap();

        let face_after = node(&s, face);
        let edge_after = node(&s, edge);
        let (applied, current) = if fill_active {
            assert_eq!(s.paint.stroke, defaults.stroke);
            assert_eq!(edge_after.appearance.stroke_paint(), before.node(edge).unwrap().appearance.stroke_paint());
            (face_after.appearance.fill_paint(), &s.paint.fill)
        } else {
            assert_eq!(s.paint.fill, defaults.fill);
            assert_eq!(face_after.appearance.fill_paint(), before.node(face).unwrap().appearance.fill_paint());
            (edge_after.appearance.stroke_paint(), &s.paint.stroke)
        };
        let color = applied.color().expect("a solid point sample");
        let [r, g, b] = color.to_rgb();
        assert!(r > 0.1 && b > 0.1 && g < 0.01, "the midpoint mixes both stops: {color:?}");
        assert_eq!(&applied, current);
        assert_eq!(edge_after.appearance.stroke_width(), before.node(edge).unwrap().appearance.stroke_width());
        assert_eq!(node(&s, src), source, "the source still has its gradient");
        assert_sampling_leaves_other_live_paint_art(&s, before.node(group).unwrap(), face, edge);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(s.tool_id(), "livePaintSelection");
        assert_eq!(undo_len(&s), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before, "undo restores the selected parts");
    }
}

#[test]
fn live_paint_selection_sampling_reads_an_image_with_both_selection_options_off() {
    let mut s = session();
    // Two opaque pixels, orange and teal, drawn at 100 pt per pixel.
    let rgba = vec![255, 128, 0, 255, 0, 128, 128, 255];
    let image = craft_image_codecs::Image::from_raw(2, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba).unwrap();
    let png = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let src = s
        .edit("Place", |d, _| {
            let key = String::from("px");
            d.images.insert(key.clone(), ImageBlob::png(png.to_vec()));
            let xf = craft_geom::Affine::translate((300.0, 0.0)) * craft_geom::Affine::scale(100.0);
            let image = ImageObject { key, width: 2, height: 1, xf, link: None, placement: Default::default(), pixels: None };
            let id = d.alloc_id();
            d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Image(Box::new(image))))
                .map_err(|e| crate::EngineError::Other(e.to_string()))?;
            Ok(id)
        })
        .unwrap();
    let (group, face, edge) = live_paint_sampling_selection(&mut s);
    s.set_tool_option_cmd(&json!({"tool": "livePaintSelection", "values": {"selectFills": false, "selectStrokes": false}})).unwrap();
    // Ordinary Eyedropper image samples follow the active paint even without Shift.
    s.fill_active = false;
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let default_fill = s.paint.fill.clone();
    let undo = undo_len(&s);
    let v = ViewInfo::default();
    let alt = Mods { alt: true, ..Default::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 450.0, 50.0).with_mods(alt), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 450.0, 50.0), v).unwrap();

    let teal = Paint::solid(Color::rgb8(0, 128, 128));
    let sampled_face = node(&s, face);
    assert_eq!(sampled_face.appearance.stroke_paint(), teal);
    assert_eq!(node(&s, edge).appearance.stroke_paint(), teal);
    assert_eq!(node(&s, edge).appearance.stroke_width(), before.node(edge).unwrap().appearance.stroke_width());
    assert_eq!(s.paint.stroke, teal);
    assert_eq!(s.paint.fill, default_fill);
    let mut expected_face = before.node(face).unwrap().clone();
    expected_face.appearance.set_stroke(teal);
    assert_eq!(sampled_face, expected_face, "only the sampled stroke changes on the face");
    assert_eq!(&node(&s, src), before.node(src).unwrap());
    assert_sampling_leaves_other_live_paint_art(&s, before.node(group).unwrap(), face, edge);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(s.tool_id(), "livePaintSelection");
    assert_eq!(undo_len(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn picking_up_without_weight_keeps_the_target_weight() {
    let mut s = session();
    let (src, dst) = source_and_target(&mut s);
    s.execute("eyedropper.setOptions", &json!({"pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
    let weight = s.paint.stroke_width;
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let n = node(&s, dst);
    let st = n.appearance.stroke().unwrap();
    assert_eq!((st.paint.color().unwrap().to_hex(), st.width, st.cap), ("#0000ff".into(), 2.0, LineCap::Round));
    assert_eq!(n.appearance.fill_paint().color().unwrap().to_hex(), "#ff0000");
    assert_eq!(n.opacity, 0.5);
    assert_eq!(s.paint.stroke_width, weight, "new art keeps its weight too");
    // Applying no transparency (one call) keeps the target's opacity; undo is one step per copy.
    s.execute("transparency.set", &json!({"opacity": 100, "ids": [dst.0]})).unwrap();
    // A green fill, which the copy turns red again.
    s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": [dst.0]})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("appearance.copyFrom", &json!({"source": src.0, "apply": {"appearance": {"transparency": false}}})).unwrap();
    assert_eq!((node(&s, dst).opacity, s.doc().unwrap().history.undo.len()), (1.0, undo + 1));
    assert!(s.execute("appearance.copyFrom", &json!({"source": src.0, "pickUp": {"nope": true}})).is_err());
}

#[test]
fn bucket_attribute_sample_changes_only_defaults_and_respects_options() {
    let mut s = session();
    let (src, dst) = source_and_target(&mut s);
    let art = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let undo = undo_len(&s);
    s.execute("eyedropper.setOptions", &json!({"pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
    let width = s.paint.stroke_width;
    s.execute("appearance.copyFrom", &json!({"source": src.0, "defaultsOnly": true})).unwrap();
    assert_eq!(s.paint.fill.color().unwrap().to_hex(), "#ff0000");
    assert_eq!(s.paint.stroke.color().unwrap().to_hex(), "#0000ff");
    assert_eq!(s.paint.stroke_width, width);
    assert_eq!(s.doc().unwrap().doc, art);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(undo_len(&s), undo);
    assert_eq!(node(&s, dst).appearance.fill_paint().color().unwrap().to_hex(), "#ffffff");
    for extra in [json!({"ids": []}), json!({"reverse": true}), json!({"append": true})] {
        let mut p = json!({"source": src.0, "defaultsOnly": true});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        assert!(s.execute("appearance.copyFrom", &p).is_err());
    }
    assert!(s.execute("appearance.copyFrom", &json!({"source": src.0, "defaultsOnly": "yes"})).is_err());
    assert_eq!(s.doc().unwrap().doc, art);
    assert_eq!(undo_len(&s), undo);
}

#[test]
fn bucket_attribute_sample_does_not_replace_last_eyedropper_sample() {
    let mut s = session();
    let (src, dst) = source_and_target(&mut s);
    s.execute("appearance.copyFrom", &json!({"source": src.0, "defaultsOnly": true})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("appearance.copyFrom", &json!({"source": dst.0, "reverse": true})).is_err());
}

#[test]
fn bucket_attribute_sample_does_not_commit_highlighted_type() {
    let mut s = session();
    s.prefs.placeholder_text = false;
    let src = rect(&mut s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("type", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 20.0, 300.0), view).unwrap();
    }
    let dst = s.doc().unwrap().selection.objects[0];
    s.tool_text("ABCD", view).unwrap();
    s.set_tool_option("select", &json!({"start": 0, "end": 2}));
    let before = node(&s, dst);
    let undo = undo_len(&s);
    s.execute("appearance.copyFrom", &json!({"source": src.0, "defaultsOnly": true})).unwrap();
    assert_eq!(node(&s, dst), before);
    assert_eq!(undo_len(&s), undo, "sampling does not commit pending typing");
    assert_eq!(s.paint.fill.color().unwrap().to_hex(), "#ff0000");
}

#[test]
fn bucket_color_sample_changes_only_defaults_and_supplies_next_fill() {
    let mut s = session();
    let src = rect(&mut s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let dst = rect(&mut s, 10.0);
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [dst.0]})).unwrap();
    let dst_before = node(&s, dst);
    let art = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);
    s.execute("paint.sampleColor", &json!({"color": "#00ff00", "ids": []})).unwrap();
    assert_eq!(s.paint.fill.color().unwrap().to_hex(), "#00ff00");
    assert_eq!(node(&s, dst), dst_before);
    assert_eq!(s.doc().unwrap().doc, art);
    assert_eq!(undo_len(&s), undo);
    s.execute("appearance.copyFrom", &json!({"source": src.0, "defaultsOnly": true})).unwrap();
    assert_eq!(node(&s, dst), dst_before);
    assert_eq!(undo_len(&s), undo);
    let r = s.execute("livePaint.fill", &json!({"ids": [dst.0], "point": [35, 35]})).unwrap();
    let face = NodeId(r["face"].as_u64().unwrap());
    assert_eq!(node(&s, face).appearance.fill_paint().color().unwrap().to_hex(), "#ff0000");
}

#[test]
fn image_color_sample_sets_only_fill_default_and_clears_stroke() {
    let mut s = session();
    let dst = rect(&mut s, 10.0);
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let before = (node(&s, dst), s.doc().unwrap().selection.clone());
    s.execute("paint.sampleColor", &json!({"color": "#00ff00", "stroke": false, "ids": [], "clearStroke": true})).unwrap();
    assert_eq!(s.paint.fill.color(), Some(Color::rgb8(0, 255, 0)));
    assert!(s.paint.stroke.is_none());
    assert_eq!((node(&s, dst), s.doc().unwrap().selection.clone()), before);
    let state = (s.paint.clone(), node(&s, dst));
    for p in [
        json!({"color": "#ffffff", "stroke": true, "ids": [], "clearStroke": true}),
        json!({"color": "#ffffff", "ids": [], "clearStroke": true}),
        json!({"color": "#ffffff", "stroke": false, "clearStroke": true}),
        json!({"color": "#ffffff", "stroke": false, "ids": [dst.0], "clearStroke": true}),
        json!({"color": "#ffffff", "stroke": false, "ids": [], "stop": 0, "clearStroke": true}),
        json!({"color": "#ffffff", "stroke": false, "ids": [], "clearStroke": "yes"}),
        json!({"color": "#ffffff", "stroke": "no", "ids": [], "clearStroke": true}),
        json!({"color": {"bad": true}, "stroke": false, "ids": [], "clearStroke": true}),
    ] {
        assert!(s.execute("paint.sampleColor", &p).is_err(), "{p}");
        assert_eq!((s.paint.clone(), node(&s, dst)), state, "{p}");
    }
}

#[test]
fn a_stop_sampled_with_empty_ids_recolors_the_default_gradient() {
    let three = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]);
    let two = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    let cyan = Color::from_hex("#00ffff").unwrap();
    for stroke in [false, true] {
        let default = |s: &Session| (if stroke { &s.paint.stroke } else { &s.paint.fill }).clone();
        let mut s = session();
        let art = rect(&mut s, 10.0);
        s.execute("paint.editGradient", &json!({"stroke": stroke, "kind": "linear", "stops": three, "ids": [art.0]})).unwrap();
        s.execute("paint.editGradient", &json!({"stroke": stroke, "kind": "linear", "stops": two, "ids": []})).unwrap();
        s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
        let (art_before, Paint::Gradient(before)) = (node(&s, art), default(&s)) else { panic!("{stroke}: a default gradient") };
        let state = s.paint.clone();
        let err = s.execute("paint.sampleColor", &json!({"color": "#00ffff", "stop": 2, "stroke": stroke, "ids": []})).unwrap_err();
        assert!(err.to_string().contains("no stop 2"), "{stroke}: {err}");
        assert_eq!((s.paint.clone(), node(&s, art)), (state, art_before.clone()), "{stroke}: an out-of-range stop changes nothing");
        s.execute("paint.sampleColor", &json!({"color": "#00ffff", "stop": 1, "stroke": stroke, "ids": []})).unwrap();
        let Paint::Gradient(after) = default(&s) else { panic!("{stroke}: the default is still a gradient") };
        assert_eq!(after.gradient.stops.len(), before.gradient.stops.len(), "{stroke}: the default keeps its stops");
        assert_eq!(after.gradient.stops[1].color, cyan, "{stroke}: the sampled stop");
        assert_eq!(after.gradient.stops[0], before.gradient.stops[0], "{stroke}: the other stop");
        assert_eq!(node(&s, art), art_before, "{stroke}: the selected object");
    }
}

#[test]
fn a_stop_sampled_with_empty_ids_survives_selection_inheritance() {
    for stroke in [false, true] {
        let mut s = session();
        let art = rect(&mut s, 10.0);
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        s.execute("paint.editGradient", &json!({"stroke": stroke, "kind": "linear", "defaultsOnly": true})).unwrap();
        let original = node(&s, art);
        s.execute("paint.sampleColor", &json!({"color": "#00ffff", "stop": 0, "stroke": stroke, "ids": []})).unwrap();
        let paint = if stroke { &s.paint.stroke } else { &s.paint.fill };
        let Paint::Gradient(gradient) = paint else { panic!("{stroke}: the default gradient survives appearance inheritance") };
        assert_eq!(gradient.gradient.stops[0].color, Color::from_hex("#00ffff").unwrap());
        assert_eq!(node(&s, art), original, "{stroke}: the selected paint stays the same");

        let baseline = s.paint.clone();
        s.begin_interaction("Sample Color").unwrap();
        s.execute("paint.sampleColor", &json!({"color": "#ff00ff", "stop": 0, "stroke": stroke, "ids": []})).unwrap();
        assert_ne!(s.paint, baseline);
        s.cancel_interaction().unwrap();
        assert_eq!(s.paint, baseline, "{stroke}: cancel restores the default instead of inheriting the selection");
        assert_eq!(node(&s, art), original);
    }
}

#[test]
fn a_default_stop_sample_preview_rejects_a_gradient_from_the_previous_preview() {
    let mut s = session();
    let art = rect(&mut s, 10.0);
    let original = (s.paint.clone(), node(&s, art));
    let sample = json!({"color": "#00ffff", "stop": 0, "stroke": false, "ids": []});

    s.begin_interaction("Sample Color").unwrap();
    s.preview("paint.editGradient", &json!({"stroke": false, "kind": "linear", "ids": []})).unwrap();
    assert!(matches!(s.paint.fill, Paint::Gradient(_)));
    for _ in 0..2 {
        let err = s.preview("paint.sampleColor", &sample).unwrap_err();
        assert!(err.to_string().contains("the default paint is not a gradient"), "{err}");
        assert_eq!((s.paint.clone(), node(&s, art)), original);
    }
    s.cancel_interaction().unwrap();
    assert_eq!((s.paint.clone(), node(&s, art)), original);
}

#[test]
fn a_default_stop_sample_preview_keeps_the_baseline_gradient() {
    let mut s = session();
    let art = rect(&mut s, 10.0);
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    s.execute("paint.editGradient", &json!({"stroke": false, "kind": "linear", "stops": stops, "defaultsOnly": true})).unwrap();
    let original = (s.paint.clone(), node(&s, art));
    let Paint::Gradient(baseline) = &original.0.fill else { panic!("a default gradient") };
    let sample = json!({"color": "#00ffff", "stop": 1, "stroke": false, "ids": []});

    s.begin_interaction("Sample Color").unwrap();
    s.preview("paint.setFill", &json!({"color": "#808080", "ids": []})).unwrap();
    let solid = s.paint.fill.clone();
    assert!(solid.color().is_some());
    s.preview("paint.setStroke", &json!({"color": "#ff00ff", "ids": []})).unwrap();
    assert_eq!(s.paint.fill, solid, "ordinary paint previews can build on each other");
    assert_ne!(s.paint.stroke, original.0.stroke);
    for _ in 0..2 {
        s.preview("paint.sampleColor", &sample).unwrap();
        let Paint::Gradient(gradient) = &s.paint.fill else { panic!("a previewed default gradient") };
        assert_eq!(gradient.gradient.stops.len(), baseline.gradient.stops.len());
        assert_eq!(gradient.gradient.stops[0], baseline.gradient.stops[0]);
        assert_eq!(gradient.gradient.stops[1].color, Color::from_hex("#00ffff").unwrap());
        assert_eq!(s.paint.stroke, original.0.stroke, "the sample starts from the original default paints");
        assert_eq!(node(&s, art), original.1);
    }
    s.cancel_interaction().unwrap();
    assert_eq!((s.paint.clone(), node(&s, art)), original);
}

#[test]
fn a_stop_sample_rejects_conflicting_default_targets() {
    let mut s = session();
    let art = rect(&mut s, 10.0);
    let state = (s.paint.clone(), node(&s, art));
    for ids in [json!([]), json!([art.0])] {
        let params = json!({"color": "#00ffff", "stop": 0, "defaultsOnly": true, "ids": ids});
        let err = s.execute("paint.sampleColor", &params).unwrap_err();
        assert!(err.to_string().ends_with("`defaultsOnly` cannot be combined with `ids`"), "{err}");
        assert_eq!((s.paint.clone(), node(&s, art)), state);
    }
}

#[test]
fn a_rejected_stop_sample_names_the_paint_it_read() {
    for stroke in [false, true] {
        let mut s = session();
        let art = rect(&mut s, 10.0);
        s.execute("paint.editGradient", &json!({"stroke": stroke, "kind": "linear", "ids": [art.0]})).unwrap();
        let solid = if stroke { "paint.setStroke" } else { "paint.setFill" };
        s.execute(solid, &json!({"color": "#808080", "ids": []})).unwrap();
        s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
        let state = (s.paint.clone(), node(&s, art));
        for mut params in [json!({"defaultsOnly": true}), json!({"ids": []})] {
            params["color"] = json!("#00ffff");
            params["stop"] = json!(0);
            params["stroke"] = json!(stroke);
            let err = s.execute("paint.sampleColor", &params).unwrap_err();
            assert!(err.to_string().contains("the default paint is not a gradient"), "{params}: {err}");
            assert_eq!((s.paint.clone(), node(&s, art)), state, "{params}: a solid default changes nothing");
        }

        let add = if stroke { "appearance.addStroke" } else { "appearance.addFill" };
        s.execute(add, &json!({"ids": [art.0]})).unwrap();
        s.execute(solid, &json!({"color": "#808080", "ids": [art.0]})).unwrap();
        let stack = node(&s, art).appearance;
        assert!(stack.items.iter().any(|row| row.is_fill() != stroke && matches!(row.paint(), Paint::Gradient(_))));
        s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
        s.execute("paint.editGradient", &json!({"stroke": stroke, "kind": "linear", "ids": []})).unwrap();
        let state = (s.paint.clone(), node(&s, art));
        let err = s.execute("paint.sampleColor", &json!({"color": "#00ffff", "stop": 0, "stroke": stroke})).unwrap_err();
        assert!(err.to_string().contains("the paint behind the proxy is not a gradient"), "{stroke}: {err}");
        assert_eq!((s.paint.clone(), node(&s, art)), state, "{stroke}: a solid proxy paint changes nothing");
        let err = s.execute("paint.sampleColor", &json!({"color": "#00ffff", "stop": 0, "stroke": stroke, "ids": [art.0]})).unwrap_err();
        assert!(err.to_string().contains("the paint of the first object targeted by `ids` is not a gradient"), "{stroke}: {err}");
        assert_eq!((s.paint.clone(), node(&s, art)), state, "{stroke}: a solid named paint changes nothing");
    }
}

#[test]
fn a_stop_sampled_with_named_ids_requires_a_paintable_object() {
    for stroke in [false, true] {
        let mut s = session();
        let art = rect(&mut s, 10.0);
        let layer = id_of(s.execute("layer.new", &json!({})).unwrap());
        s.execute("paint.editGradient", &json!({"stroke": stroke, "kind": "linear", "ids": [art.0]})).unwrap();
        s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
        let state = (s.paint.clone(), node(&s, art));
        let err = s.execute("paint.sampleColor", &json!({"color": "#00ffff", "stop": 0, "stroke": stroke, "ids": [layer.0]})).unwrap_err();
        assert!(err.to_string().contains("no paintable objects in `ids`"), "{stroke}: {err}");
        assert_eq!((s.paint.clone(), node(&s, art)), state, "{stroke}: the empty layer supplies no paint");

        s.execute("paint.sampleColor", &json!({"color": "#00ffff", "stop": 0, "stroke": stroke, "ids": [layer.0, art.0]})).unwrap();
        let art = node(&s, art);
        let paint = if stroke { art.appearance.stroke_paint() } else { art.appearance.fill_paint() };
        let Paint::Gradient(gradient) = paint else { panic!("{stroke}: the object has a gradient") };
        assert_eq!(gradient.gradient.stops[0].color, Color::from_hex("#00ffff").unwrap());
    }
}

#[test]
fn every_appearance_attribute_copies_the_whole_stack() {
    let mut s = session();
    let (src, dst) = source_and_target(&mut s);
    s.execute("select.set", &json!({"ids": [src.0]})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [dst.0]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    assert_eq!(node(&s, dst).appearance, node(&s, src).appearance);
    // Without the fill's overprint only the focal attributes go: the target keeps its two items.
    let dst2 = rect(&mut s, 150.0);
    s.execute("appearance.copyFrom", &json!({"source": src.0, "apply": {"appearance": {"fill": {"overprint": false}}}})).unwrap();
    assert_eq!(node(&s, dst2).appearance.items.len(), 2);
}

#[test]
fn type_picks_up_font_and_size() {
    let mut s = session();
    let src = id_of(s.execute("text.create", &json!({"x": 10, "y": 300, "text": "Source"})).unwrap());
    s.execute("text.setStyle", &json!({"font": "Inter", "size": 30, "tracking": 50, "justify": "center", "fill": "#00ff00"})).unwrap();
    let dst = id_of(s.execute("text.create", &json!({"x": 10, "y": 400, "text": "Target"})).unwrap());
    let style = |s: &Session, id| match &node(s, id).kind {
        NodeKind::Text(t) => (t.first_style(), t.para.justify),
        _ => panic!("not type"),
    };
    let width = |s: &Session, id| node(s, id).geometric_bounds().unwrap().width();
    let before = width(&s, dst);
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let (st, justify) = style(&s, dst);
    assert_eq!((st.font_family.as_str(), st.size, st.tracking, justify), ("Inter", 30.0, 50.0, Justify::Center));
    assert_eq!(st.fill.color().unwrap().to_hex(), "#00ff00");
    assert!(width(&s, dst) > before, "laid out again at the new size");
    // Without character or paragraph attributes only the paints go.
    let dst2 = id_of(s.execute("text.create", &json!({"x": 10, "y": 500, "text": "Other"})).unwrap());
    let preserved_alignment = style(&s, dst2).1;
    s.execute("appearance.copyFrom", &json!({"source": src.0, "pickUp": {"character": false, "paragraph": false}})).unwrap();
    let (st, justify) = style(&s, dst2);
    assert_eq!((st.size, justify, st.fill.color().unwrap().to_hex()), (12.0, preserved_alignment, "#00ff00".into()));
}

/// Sample document-space typography between text objects with different local transforms.
#[test]
fn scaled_type_pick_matches_effective_character_dimensions() {
    for source_area in [false, true] {
        for target_area in [false, true] {
            let mut s = session();
            let create = |s: &mut Session, area: bool, x: f64| {
                let mut p = json!({"x": x, "y": 100, "text": "Sample", "size": 12});
                if area {
                    p["area"] = json!({"width": 160, "height": 80});
                }
                id_of(s.execute("text.create", &p).unwrap())
            };
            let src = create(&mut s, source_area, 100.0);
            s.execute("object.transform", &json!({"matrix": [3, 0, 0, 2, 0, 0]})).unwrap();
            let dst = create(&mut s, target_area, 300.0);
            s.execute("object.transform", &json!({"matrix": [0.5, 0, 0, 1.5, 0, 0]})).unwrap();
            let before = node(&s, dst);
            let source = node(&s, src);
            let history = undo_len(&s);
            s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
            let after = node(&s, dst);
            let NodeKind::Text(t) = &after.kind else { panic!("not text") };
            let NodeKind::Text(old) = &before.kind else { panic!("not text") };
            let effective = t.effective_char_style(&t.first_style()).unwrap();
            assert!((effective.size - 24.0).abs() < 1e-8, "sampled font size: {}", effective.size);
            assert!((effective.h_scale - 150.0).abs() < 1e-8, "sampled horizontal scale: {}", effective.h_scale);
            assert_eq!(t.xf, old.xf, "sampling keeps the target's transform");
            assert_eq!(node(&s, src), source);
            assert_eq!(undo_len(&s), history + 1);
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(node(&s, dst), before);
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(node(&s, dst), after);
        }
    }
}

/// Compare the dimensional character attributes that text controls display in document units.
fn assert_sampled_dimensions(actual: &vectorcraft_doc::CharStyle, expected: &vectorcraft_doc::CharStyle) {
    assert_eq!(actual.leading.is_some(), expected.leading.is_some());
    for (a, e) in [
        (actual.size, expected.size),
        (actual.h_scale, expected.h_scale),
        (actual.v_scale, expected.v_scale),
        (actual.leading.unwrap_or(0.0), expected.leading.unwrap_or(0.0)),
        (actual.baseline_shift, expected.baseline_shift),
        (actual.tcy_up_down, expected.tcy_up_down),
        (actual.tcy_left_right, expected.tcy_left_right),
    ] {
        assert!((a - e).abs() < 1e-8, "sampled dimension: {a} != {e}");
    }
}

/// Rotation, shear, reflection and grouping stay on the objects while typography is copied.
#[test]
fn scaled_type_pick_preserves_affines_and_document_dimensions() {
    for grouped in [false, true] {
        let mut s = session();
        let src = id_of(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Source", "size": 12})).unwrap());
        s.execute("text.setStyle", &json!({"leading": 18})).unwrap();
        s.execute("text.setFormat", &json!({"hScale": 80, "vScale": 125, "baselineShift": 3, "tcyUpDown": 2, "tcyLeftRight": -1})).unwrap();
        if grouped {
            s.execute("object.group", &json!({})).unwrap();
        }
        s.execute("object.transform", &json!({"matrix": [0, -3, -2, 1, 0, 0]})).unwrap();
        let src_text = sampled_type(&s, src);
        let expected = src_text.effective_char_style(&src_text.first_style()).unwrap();
        let dst = id_of(s.execute("text.create", &json!({"x": 300, "y": 100, "text": "Target", "size": 20})).unwrap());
        if grouped {
            s.execute("object.group", &json!({})).unwrap();
        }
        s.execute("object.transform", &json!({"matrix": [-1, 0.5, 1, 2, 0, 0]})).unwrap();
        let before = sampled_type(&s, dst);
        s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
        let after = sampled_type(&s, dst);
        assert_sampled_dimensions(&after.effective_char_style(&after.first_style()).unwrap(), &expected);
        assert_eq!(after.xf, before.xf);
        assert_eq!(sampled_type(&s, src), src_text);
        let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
        let reopened = vectorcraft_format::load(&bytes).unwrap();
        let NodeKind::Text(t) = &reopened.node(dst).unwrap().kind else { panic!("not text") };
        assert_sampled_dimensions(&t.effective_char_style(&t.first_style()).unwrap(), &expected);
    }
}

/// A transformed target compensates only the highlighted characters, retaining the others.
#[test]
fn scaled_type_pick_changes_only_the_highlighted_range() {
    let mut s = session();
    let src = id_of(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Source", "size": 12})).unwrap());
    s.execute("object.transform", &json!({"matrix": [3, 0, 0, 2, 0, 0]})).unwrap();
    let source = sampled_type(&s, src);
    let expected = source.effective_char_style(&source.first_style()).unwrap();
    let dst = id_of(s.execute("text.create", &json!({"x": 300, "y": 100, "text": "Sample", "size": 10})).unwrap());
    s.execute("object.transform", &json!({"matrix": [0.5, 0, 0, 3, 0, 0]})).unwrap();
    let before = sampled_type(&s, dst);
    s.select_tool("type", ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"id": dst.0, "start": 1, "end": 4}));
    s.select_tool("eyedropper", ViewInfo::default()).unwrap();
    let history = undo_len(&s);
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let after = sampled_type(&s, dst);
    assert_eq!(after.runs.len(), 3);
    assert_eq!((&*after.runs[0].text, &*after.runs[1].text, &*after.runs[2].text), ("S", "amp", "le"));
    assert_eq!(after.runs[0].style, before.first_style());
    assert_eq!(after.runs[2].style, before.first_style());
    assert_sampled_dimensions(&after.effective_char_style(&after.runs[1].style).unwrap(), &expected);
    assert_eq!(after.xf, before.xf);
    assert_eq!(undo_len(&s), history + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(sampled_type(&s, dst), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(sampled_type(&s, dst), after);
}

/// Disabled character copying and append preserve typography; reverse and cached picks convert it.
#[test]
fn scaled_type_pick_respects_options_and_reverse_sampling() {
    let mut s = session();
    let src = id_of(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Source", "size": 12})).unwrap());
    s.execute("object.scale", &json!({"sx": 300, "sy": 200})).unwrap();
    let source = sampled_type(&s, src);
    let expected = source.effective_char_style(&source.first_style()).unwrap();
    let dst = id_of(s.execute("text.create", &json!({"x": 300, "y": 100, "text": "Target", "size": 20})).unwrap());
    s.execute("object.scale", &json!({"sx": 50, "sy": 150})).unwrap();
    let before = sampled_type(&s, dst);
    for options in [json!({"pickUp": {"character": false}}), json!({"apply": {"character": false}}), json!({"append": true})] {
        let mut p = json!({"source": src.0, "ids": [dst.0]});
        p.as_object_mut().unwrap().extend(options.as_object().unwrap().clone());
        s.execute("appearance.copyFrom", &p).unwrap();
        assert_sampled_dimensions(&sampled_type(&s, dst).first_style(), &before.first_style());
    }
    s.execute("select.set", &json!({"ids": [src.0]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": dst.0, "reverse": true})).unwrap();
    let after = sampled_type(&s, dst);
    assert_sampled_dimensions(&after.effective_char_style(&after.first_style()).unwrap(), &expected);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": dst.0, "reverse": true})).unwrap();
    let cached = sampled_type(&s, dst);
    assert_sampled_dimensions(&cached.effective_char_style(&cached.first_style()).unwrap(), &expected);
}

#[test]
fn alt_click_applies_the_selection_to_the_clicked_object() {
    let mut s = session();
    let (src, dst) = source_and_target(&mut s);
    // `dst` is selected; Alt-click `src`: it takes the selection's white fill and 2 pt stroke.
    let defaults = s.paint.clone();
    click(&mut s, 325.0, 35.0, Mods { alt: true, ..Default::default() });
    let n = node(&s, src);
    assert_eq!((n.appearance.fill_paint(), n.appearance.stroke_width()), (Paint::solid(Color::WHITE), 2.0));
    assert_eq!(node(&s, dst).appearance.fill_paint(), Paint::solid(Color::WHITE), "the selection is unchanged");
    assert_eq!(s.paint, defaults, "the defaults stay");
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("appearance.copyFrom", &json!({"source": src.0, "reverse": true})).is_err(), "nothing to copy from");
}

/// #4382: with nothing selected, a click picks up an object's attributes and an Alt-click puts
/// them on the object clicked, as the reference app's Eyedropper does.
#[test]
fn alt_click_with_nothing_selected_applies_what_was_picked_up() {
    let mut s = session();
    let (src, dst) = source_and_target(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    click(&mut s, 325.0, 35.0, Mods::default());
    // The source changes afterwards: what was picked up stays as it was.
    s.execute("paint.setFill", &json!({"ids": [src.0], "color": "#00ff00"})).unwrap();
    click(&mut s, 35.0, 35.0, Mods { alt: true, ..Default::default() });
    let n = node(&s, dst);
    assert_eq!((n.appearance.fill_paint().color().unwrap().to_hex(), n.appearance.stroke_width(), n.opacity), ("#ff0000".into(), 5.0, 0.5));
    assert!(s.doc().unwrap().selection.objects.is_empty(), "nothing gets selected");
}

#[test]
fn shift_alt_click_appends_the_appearance() {
    let mut s = session();
    let (_, dst) = source_and_target(&mut s);
    click(&mut s, 325.0, 35.0, Mods { alt: true, shift: true, ..Default::default() });
    let items = node(&s, dst).appearance.items.clone();
    assert_eq!(items.len(), 4, "the source's fill and stroke on top of the target's");
    assert_eq!((items[0].paint().color().unwrap().to_hex(), items[2].paint().color().unwrap().to_hex()), ("#ffffff".into(), "#ff0000".into()));
}

#[test]
fn cmyk_stays_cmyk() {
    let mut s = session();
    let src = rect(&mut s, 300.0);
    let cmyk = Color::cmyk(0.1, 0.5, 0.9, 0.2);
    s.execute("paint.setFill", &json!({"color": {"c": 0.1, "m": 0.5, "y": 0.9, "k": 0.2}})).unwrap();
    let dst = rect(&mut s, 10.0);
    click(&mut s, 325.0, 35.0, Mods { shift: true, ..Default::default() });
    assert_eq!(node(&s, dst).appearance.fill_paint().color(), Some(cmyk), "a sampled colour keeps its model");
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    click(&mut s, 325.0, 35.0, Mods::default());
    assert_eq!(node(&s, dst).appearance.fill_paint().color(), Some(cmyk));
    let _ = src;
}

#[test]
fn clicking_an_image_samples_its_pixel() {
    let mut s = session();
    // Two pixels, orange and teal, 100 pt each, at (300, 0).
    let img = image::RgbaImage::from_raw(2, 1, [[255, 128, 0, 255], [0, 128, 128, 255]].concat()).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    s.edit("Place", |d, _| {
        d.images.insert("px".into(), ImageBlob::png(png));
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let xf = craft_geom::Affine::translate((300.0, 0.0)) * craft_geom::Affine::scale(100.0);
        let im = ImageObject { key: "px".into(), width: 2, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).map_err(|e| crate::EngineError::Other(e.to_string()))
    })
    .unwrap();
    let dst = rect(&mut s, 10.0);
    click(&mut s, 450.0, 50.0, Mods::default());
    // Compared as stored (not as displayed through the working RGB space).
    assert_eq!(node(&s, dst).appearance.fill_paint().color(), Some(Color::rgb8(0, 128, 128)));
    s.execute("eyedropper.setOptions", &json!({"sampleSize": 5})).unwrap();
    click(&mut s, 350.0, 50.0, Mods::default());
    assert_eq!(node(&s, dst).appearance.fill_paint().color(), Some(Color::rgb8(128, 128, 64)), "5 x 5 average of both pixels");
}

/// Gradient mesh points picked with Direct Selection or the Mesh tool take the color the
/// Eyedropper then samples from an image or from other art, each sample one undo step, and only
/// they change: the mesh's other points and its appearance stay as they were (#8090).
#[test]
fn picked_mesh_points_take_the_eyedropper_sample() {
    let mut s = session();
    // Two pixels, orange and teal, 100 pt each, at (300, 0).
    let rgba = [[255u8, 128, 0, 255], [0, 128, 128, 255]].concat();
    let img = craft_image_codecs::Image::from_raw(2, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    s.edit("Place", |d, _| {
        d.images.insert("px".into(), ImageBlob::png(png.to_vec()));
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let xf = craft_geom::Affine::translate((300.0, 0.0)) * craft_geom::Affine::scale(100.0);
        let im = ImageObject { key: "px".into(), width: 2, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).map_err(|e| crate::EngineError::Other(e.to_string()))
    })
    .unwrap();
    let m = rect(&mut s, 10.0);
    s.execute("object.mesh.create", &json!({"ids": [m.0], "rows": 1, "cols": 1})).unwrap();
    let red = rect(&mut s, 100.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let colors = |s: &Session| match node(s, m).kind {
        NodeKind::Mesh(g) => g.points.iter().map(|p| p.color).collect::<Vec<_>>(),
        k => panic!("not a mesh: {k:?}"),
    };
    let white = colors(&s)[0];
    assert!(colors(&s).iter().all(|c| *c == white && *c != Color::rgb8(255, 0, 0)));
    let appearance = node(&s, m).appearance;
    let v = ViewInfo::default();
    let pick = |s: &mut Session, tool: &str, i: usize, shift: bool| {
        s.select_tool(tool, v).unwrap();
        let q = match node(s, m).kind {
            NodeKind::Mesh(g) => g.points[i].p,
            k => panic!("not a mesh: {k:?}"),
        };
        let mods = Mods { shift, ..Default::default() };
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, q.x, q.y).with_mods(mods), v).unwrap();
        }
    };
    let (teal, orange) = (Color::rgb8(0, 128, 128), Color::rgb8(255, 128, 0));
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    pick(&mut s, "directSelection", 0, false);
    let undo = undo_len(&s);
    click(&mut s, 450.0, 50.0, Mods::default());
    assert_eq!(colors(&s), [teal, white, white, white], "the picked point takes the image's color");
    assert_eq!(node(&s, m).appearance, appearance, "the mesh's appearance stays");
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    // The Eyedropper keeps the picks: a Shift-click samples into the point again.
    s.pointer(&PointerEvent::new(PointerKind::Down, 350.0, 50.0).with_mods(Mods { shift: true, ..Default::default() }), v).unwrap();
    assert_eq!(colors(&s), [orange, white, white, white]);
    assert_eq!(undo_len(&s), undo + 2);
    // A sample of the color the point already has changes nothing and adds no step.
    s.pointer(&PointerEvent::new(PointerKind::Down, 350.0, 50.0), v).unwrap();
    assert_eq!(undo_len(&s), undo + 2, "no step when nothing changes");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colors(&s), [teal, white, white, white]);
    // Two points picked with the Mesh tool both take a plain click's sample of other art, and the
    // art keeps its fill.
    pick(&mut s, "mesh", 1, false);
    pick(&mut s, "mesh", 3, true);
    let undo = undo_len(&s);
    click(&mut s, 125.0, 35.0, Mods::default());
    let r = Color::rgb8(255, 0, 0);
    assert_eq!(colors(&s), [teal, r, white, r]);
    assert_eq!(undo_len(&s), undo + 1, "one undo step for every picked point");
    assert_eq!(node(&s, m).appearance, appearance);
    assert_eq!(node(&s, red).appearance.fill_paint().color(), Some(r));
    // A color from the screen is meant for the same points, while a tool that has them is active.
    let target = s.tool_screen_sample(v).unwrap();
    let params = Some(json!({"stroke": false, "ids": [m.0]}));
    assert_eq!(s.screen_sample_params(&target), params);
    // Back in the Mesh tool the two points are still picked: a fill color recolors just them.
    s.select_tool("mesh", v).unwrap();
    assert_eq!(s.screen_sample_params(&target), params);
    pick(&mut s, "mesh", 3, false);
    assert_eq!(s.screen_sample_params(&target), None, "one of the two points is no longer picked");
    pick(&mut s, "mesh", 1, true);
    assert_eq!(s.screen_sample_params(&target), params, "the same points in another order");
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    let b = Color::rgb8(0, 0, 255);
    assert_eq!(colors(&s), [teal, b, white, b], "the picks go back to the Mesh tool");
    // Without picked points a click on an image samples into the whole selected mesh as before.
    s.select_tool("selection", v).unwrap();
    assert_eq!(s.screen_sample_params(&target), None, "the color would fill the whole mesh");
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    click(&mut s, 450.0, 50.0, Mods::default());
    assert_eq!(colors(&s), [teal, b, white, b], "the points keep their colors");
    assert_ne!(node(&s, m).appearance, appearance);
}

/// A Cmd-click with the Direct Selection tool the Eyedropper lends picks gradient mesh points for
/// the Eyedropper: the lent tool starts from the Eyedropper's picks, so a Shift-click adds to
/// them, and the Eyedropper samples into what the lent tool left picked (#8090).
#[test]
fn mesh_points_picked_through_the_lent_tool_take_the_eyedropper_sample() {
    let mut s = session();
    // Two pixels, orange and teal, 100 pt each, at (300, 0).
    let rgba = [[255u8, 128, 0, 255], [0, 128, 128, 255]].concat();
    let img = craft_image_codecs::Image::from_raw(2, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    s.edit("Place", |d, _| {
        d.images.insert("px".into(), ImageBlob::png(png.to_vec()));
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let xf = craft_geom::Affine::translate((300.0, 0.0)) * craft_geom::Affine::scale(100.0);
        let im = ImageObject { key: "px".into(), width: 2, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).map_err(|e| crate::EngineError::Other(e.to_string()))
    })
    .unwrap();
    let m = rect(&mut s, 10.0);
    s.execute("object.mesh.create", &json!({"ids": [m.0], "rows": 1, "cols": 1})).unwrap();
    let colors = |s: &Session| match node(s, m).kind {
        NodeKind::Mesh(g) => g.points.iter().map(|p| p.color).collect::<Vec<_>>(),
        k => panic!("not a mesh: {k:?}"),
    };
    let white = colors(&s)[0];
    let v = ViewInfo::default();
    let press = |s: &mut Session, i: usize, mods: Mods| {
        let q = match node(s, m).kind {
            NodeKind::Mesh(g) => g.points[i].p,
            k => panic!("not a mesh: {k:?}"),
        };
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, q.x, q.y).with_mods(mods), v).unwrap();
        }
    };
    let (teal, orange) = (Color::rgb8(0, 128, 128), Color::rgb8(255, 128, 0));
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    s.select_tool("directSelection", v).unwrap();
    press(&mut s, 0, Mods::default());
    s.select_tool("eyedropper", v).unwrap();
    // Cmd-click point 3: Direct Selection, lent, picks it in place of point 0.
    press(&mut s, 3, Mods { cmd: true, ..Default::default() });
    assert_eq!(s.tool_id(), "eyedropper");
    click(&mut s, 450.0, 50.0, Mods::default());
    assert_eq!(colors(&s), [white, white, white, teal], "the point the lent tool picked takes the sample");
    // Cmd+Shift-click point 0 adds it to the Eyedropper's pick.
    press(&mut s, 0, Mods { cmd: true, shift: true, ..Default::default() });
    click(&mut s, 350.0, 50.0, Mods::default());
    assert_eq!(colors(&s), [orange, white, white, orange], "both picked points take the sample");
}

/// A CMYK document with one image of `px` (one row, 100 pt a pixel) at (300, 0).
fn cmyk_doc_with_image(px: &[[u8; 4]]) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600, "colorMode": "cmyk"})).unwrap();
    let w = px.len() as u32;
    let img = image::RgbaImage::from_raw(w, 1, px.concat()).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    s.edit("Place", |d, _| {
        d.images.insert("px".into(), ImageBlob::png(png));
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let xf = craft_geom::Affine::translate((300.0, 0.0)) * craft_geom::Affine::scale(100.0);
        let im = ImageObject { key: "px".into(), width: w, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).map_err(|e| crate::EngineError::Other(e.to_string()))
    })
    .unwrap();
    s
}

/// The CMYK color the color settings separate `rgb` into (with their intent).
fn managed_cmyk(rgb: Color) -> Color {
    let cms = vectorcraft_color::cms::active();
    cms.convert(&rgb, vectorcraft_color::cms::Model::Cmyk, cms.settings().intent)
}

/// #2276: an RGB image's pixel sampled into a CMYK document separates through the color
/// settings, as Document Color Mode converts it, not by the profile-free formula
/// (83/170/223 came in as C63 M24 Y0 K13).
#[test]
fn an_rgb_image_sampled_in_a_cmyk_document_separates_through_the_color_settings() {
    let mut s = cmyk_doc_with_image(&[[83, 170, 223, 255], [224, 238, 255, 255]]);
    let dst = rect(&mut s, 10.0);
    click(&mut s, 350.0, 50.0, Mods::default());
    let got = node(&s, dst).appearance.fill_paint().color().unwrap();
    assert_eq!(got, managed_cmyk(Color::rgb8(83, 170, 223)));
    let Color::Cmyk { c, m, y, k } = got else { panic!("{got:?}") };
    // Generic CMYK: about C62 M19 Y0 K0, with no black, where the formula gave K13.
    assert!((0.5..0.75).contains(&c) && (0.1..0.25).contains(&m) && y < 0.05 && k < 0.02, "{c} {m} {y} {k}");
    // A light blue shows close to the color it was picked from; the formula's C12 M7 showed duller.
    click(&mut s, 450.0, 50.0, Mods::default());
    let got = node(&s, dst).appearance.fill_paint().color().unwrap();
    assert!(matches!(got, Color::Cmyk { .. }), "{got:?}");
    let light = Color::rgb8(224, 238, 255);
    let off = |c: Color| vectorcraft_color::cms::delta_e2000(c.to_lab(), light.to_lab());
    let naive = light.in_model(vectorcraft_color::cms::Model::Cmyk);
    assert!(off(got) < 2.0, "{} is ΔE {} from #e0eeff ({} at ΔE {} before)", got.to_hex(), off(got), naive.to_hex(), off(naive));
}

/// #2276: colors typed or sent in RGB to a CMYK document separate through the color settings:
/// fills and strokes, gradient stops, new swatches and a sampled gradient stop.
#[test]
fn rgb_colors_given_to_a_cmyk_document_separate_through_the_color_settings() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600, "colorMode": "cmyk"})).unwrap();
    let a = rect(&mut s, 10.0);
    let blue = Color::rgb8(83, 170, 223);
    s.execute("paint.setFill", &json!({"color": "#53aadf"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#53AADF"})).unwrap();
    let n = node(&s, a);
    assert_eq!(n.appearance.fill_paint().color(), Some(managed_cmyk(blue)));
    assert_eq!(n.appearance.stroke_paint().color(), Some(managed_cmyk(blue)));
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#53aadf"}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
    let Paint::Gradient(g) = node(&s, a).appearance.fill_paint() else { panic!("a gradient") };
    assert_eq!(g.gradient.stops[1].color, managed_cmyk(blue));
    // The Gradient panel's eyedropper samples into the selected stop.
    s.execute("paint.sampleColor", &json!({"color": "#53aadf", "stop": 0})).unwrap();
    let Paint::Gradient(g) = node(&s, a).appearance.fill_paint() else { panic!("a gradient") };
    assert_eq!(g.gradient.stops[0].color, managed_cmyk(blue));
    let name = s.execute("swatch.new", &json!({"color": "#53aadf"})).unwrap()["name"].as_str().unwrap().to_string();
    assert_eq!(s.doc().unwrap().doc.swatch(&name).and_then(|w| w.paint.color()), Some(managed_cmyk(blue)));
    // keepModel still keeps RGB.
    s.execute("paint.setFill", &json!({"color": "#53aadf", "keepModel": true})).unwrap();
    assert_eq!(node(&s, a).appearance.fill_paint().color(), Some(blue));
}

/// A new CMYK document.
fn cmyk_session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600, "colorMode": "cmyk"})).unwrap();
    s
}

/// `cmd` with `p` fails with "`keepModel` must be true or false".
fn refuses_keep_model(s: &mut Session, cmd: &str, p: &Value) {
    let r = s.execute(cmd, p);
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`keepModel` must be true or false"), "{cmd} {p}: {r:?}");
}

/// In a CMYK document, `paint.setFill`, `paint.setStroke`, `appearance.setItem`, `livePaint.fill`,
/// `livePaint.strokeEdge` and a `shapeBuilder.merge` fill refuse a `keepModel` given as text or as
/// another value that is not true or false. The objects, the defaults for new art and the undo
/// history stay as they were. Null is read as `keepModel` left out.
#[test]
fn the_paint_commands_refuse_a_keep_model_given_as_text() {
    let mut s = cmyk_session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 40.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.paint.clone(), undo_len(s));
    let before = state(&s);
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#ff0000"}]);
    let calls = [
        ("paint.setFill", json!({"color": "#ff0000", "keepModel": "true"})),
        ("paint.setStroke", json!({"color": "#ff0000", "keepModel": 1})),
        ("paint.setFill", json!({"gradient": {"stops": stops}, "keepModel": "false"})),
        ("appearance.setItem", json!({"index": 0, "color": "#ff0000", "keepModel": "true"})),
        ("livePaint.fill", json!({"ids": [a.0, b.0], "point": [20, 30], "color": "#ff0000", "keepModel": [true]})),
        ("shapeBuilder.merge", json!({"ids": [a.0, b.0], "points": [[20, 30], [80, 30]], "fill": {"color": "#ff0000", "keepModel": "true"}})),
    ];
    for (cmd, p) in &calls {
        refuses_keep_model(&mut s, cmd, p);
        assert_eq!(state(&s), before, "{cmd} {p}");
    }
    assert!(s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#ff0000", "keepModel": null})).is_err());
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#ff0000"})).unwrap();
    assert_eq!(node(&s, a).appearance.fill_paint().color(), Some(managed_cmyk(Color::rgb8(255, 0, 0))));
    let r = s.execute("livePaint.fill", &json!({"ids": [a.0, b.0], "point": [20, 30], "color": "#ff0000"})).unwrap();
    let g = NodeId(r["group"].as_u64().unwrap());
    let before = state(&s);
    refuses_keep_model(&mut s, "livePaint.strokeEdge", &json!({"group": g.0, "point": [10, 30], "color": "#ff0000", "keepModel": "true"}));
    assert_eq!(state(&s), before, "livePaint.strokeEdge");
}

/// RGB colors given to the type commands in a CMYK document separate through the color settings,
/// as `paint.setFill` stores them: `text.create {color}`, `text.setStyle {fill}` and
/// `text.setRangeStyle {fill, stroke}`. CMYK colors are stored as given.
#[test]
fn rgb_type_colors_given_to_a_cmyk_document_separate_through_the_color_settings() {
    let mut s = cmyk_session();
    let blue = managed_cmyk(Color::rgb8(83, 170, 223));
    let t = id_of(s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hello", "color": "#53aadf"})).unwrap());
    let runs = |s: &Session| match node(s, t).kind {
        NodeKind::Text(o) => o.runs.iter().map(|r| (r.style.fill.color(), r.style.stroke.color())).collect::<Vec<_>>(),
        k => panic!("not type: {k:?}"),
    };
    assert_eq!(runs(&s)[0].0, Some(blue));
    s.execute("text.setStyle", &json!({"ids": [t.0], "fill": "#ff0000"})).unwrap();
    assert_eq!(runs(&s)[0].0, Some(managed_cmyk(Color::rgb8(255, 0, 0))));
    s.execute("text.setRangeStyle", &json!({"id": t.0, "start": 0, "end": 2, "fill": "#53aadf", "stroke": "#53aadf"})).unwrap();
    assert_eq!(runs(&s)[0], (Some(blue), Some(blue)));
    s.execute("text.setStyle", &json!({"ids": [t.0], "fill": {"c": 10, "m": 20, "y": 30, "k": 40}})).unwrap();
    assert!(runs(&s).iter().all(|r| r.0 == Some(Color::cmyk(0.1, 0.2, 0.3, 0.4))), "{:?}", runs(&s));
    s.execute("text.setRangeStyle", &json!({"id": t.0, "start": 0, "end": 2, "stroke": "#53aadf", "keepModel": true})).unwrap();
    assert_eq!(runs(&s)[0].1, Some(Color::rgb8(83, 170, 223)), "keepModel keeps RGB");
}

/// In a CMYK document, `text.create`, `text.createInPath`, `text.setStyle` and `text.setRangeStyle`
/// refuse a `keepModel` given as text or as another value that is not true or false: no type is made,
/// and the type, the path and the undo history stay as they were. Null is read as `keepModel` left out.
#[test]
fn the_type_commands_refuse_a_keep_model_given_as_text() {
    let mut s = cmyk_session();
    let t = id_of(s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hello"})).unwrap());
    let path = rect(&mut s, 200.0);
    let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let calls = [
        ("text.create", json!({"x": 10, "y": 90, "text": "Hi", "color": "#ff0000", "keepModel": "true"})),
        ("text.createInPath", json!({"path": path.0, "mode": "area", "text": "Hi", "color": "#ff0000", "keepModel": 1})),
        ("text.setStyle", json!({"ids": [t.0], "fill": "#ff0000", "keepModel": "false"})),
        ("text.setRangeStyle", json!({"id": t.0, "start": 0, "end": 2, "fill": "#ff0000", "keepModel": [true]})),
    ];
    for (cmd, p) in &calls {
        refuses_keep_model(&mut s, cmd, p);
        assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before, "{cmd} {p}");
    }
    s.execute("text.setRangeStyle", &json!({"id": t.0, "start": 0, "end": 2, "fill": "#ff0000"})).unwrap();
    let NodeKind::Text(o) = node(&s, t).kind else { panic!("not type") };
    assert_eq!(o.runs[0].style.fill.color(), Some(managed_cmyk(Color::rgb8(255, 0, 0))));
}

/// `shapeBuilder.merge {fill: "#rrggbb"}` in a CMYK document fills the merged shape as
/// `fill: {color}` does.
#[test]
fn a_shape_builder_hex_fill_in_a_cmyk_document_separates_through_the_color_settings() {
    let mut s = cmyk_session();
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 40.0));
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [a.0, b.0], "points": [[20, 30], [80, 30]], "fill": "#53aadf"})).unwrap();
    let merged = NodeId(r["merged"].as_u64().unwrap());
    assert_eq!(node(&s, merged).appearance.fill_paint().color(), Some(managed_cmyk(Color::rgb8(83, 170, 223))));
    // The paint form takes keepModel.
    let (a, b) = (rect(&mut s, 200.0), rect(&mut s, 230.0));
    let fill = json!({"color": "#53aadf", "keepModel": true});
    let r = s.execute("shapeBuilder.merge", &json!({"ids": [a.0, b.0], "points": [[210, 30], [270, 30]], "fill": fill})).unwrap();
    let merged = NodeId(r["merged"].as_u64().unwrap());
    assert_eq!(node(&s, merged).appearance.fill_paint().color(), Some(Color::rgb8(83, 170, 223)));
}

/// RGB colors given to gradient stops, freeform gradient points and gradient mesh points in a CMYK
/// document separate through the color settings: `paint.editGradient {stops}`, a freeform
/// `gradient` given to `paint.setFill`, `paint.freeform.addPoint` and `setPoint`, and
/// `object.mesh.setPointColor` and `addLine`. The Mesh tool adds a line in the fill's own model.
#[test]
fn rgb_gradient_and_mesh_colors_given_to_a_cmyk_document_separate_through_the_color_settings() {
    let mut s = cmyk_session();
    let (blue, red) = (managed_cmyk(Color::rgb8(83, 170, 223)), managed_cmyk(Color::rgb8(255, 0, 0)));
    let a = rect(&mut s, 10.0);
    let gradient = |s: &Session| match node(s, a).appearance.fill_paint() {
        Paint::Gradient(g) => *g,
        p => panic!("not a gradient: {p:?}"),
    };
    let stops = |s: &Session| gradient(s).gradient.stops.iter().map(|st| st.color).collect::<Vec<_>>();
    s.execute("paint.editGradient", &json!({"stops": [{"offset": 0, "color": {"gray": 0}}, {"offset": 1, "color": "#53aadf"}]})).unwrap();
    assert_eq!(stops(&s), vec![Color::gray(0.0), blue]);
    // keepModel keeps RGB, and stops sent back with only their offsets changed keep their colors.
    let rgb = [Color::rgb8(255, 0, 0), Color::rgb8(83, 170, 223)];
    s.execute("paint.editGradient", &json!({"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#53aadf"}], "keepModel": true}))
        .unwrap();
    assert_eq!(stops(&s), rgb);
    s.execute("paint.editGradient", &json!({"stops": [{"offset": 0.2, "color": "#ff0000"}, {"offset": 1, "color": "#53aadf"}]})).unwrap();
    assert_eq!(stops(&s), rgb);
    // A stop naming an RGB process swatch takes the swatch's color as it is.
    let orange = Color::rgb8(255, 128, 0);
    s.execute("swatch.new", &json!({"name": "Screen", "color": "#ff8000", "keepModel": true})).unwrap();
    let named = json!([{"offset": 0, "swatch": "Screen"}, {"offset": 1, "color": "#53aadf"}]);
    s.execute("paint.editGradient", &json!({"stops": named})).unwrap();
    assert_eq!(stops(&s), [orange, rgb[1]], "the RGB blue the gradient has stays RGB");
    s.execute("paint.setFill", &json!({"gradient": {"stops": named}})).unwrap();
    assert_eq!(stops(&s), [orange, blue]);
    let magenta = Color::cmyk(0.0, 1.0, 0.0, 0.0);
    let points = json!([{"at": [20, 20], "color": "#53aadf"}, {"at": [50, 50], "color": {"c": 0, "m": 100, "y": 0, "k": 0}}]);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "freeform", "freeform": {"points": points}}})).unwrap();
    let colors = |s: &Session| gradient(s).freeform.map(|f| f.points.iter().map(|p| p.color).collect::<Vec<_>>()).unwrap_or_default();
    assert_eq!(colors(&s), vec![blue, magenta]);
    let i = s.execute("paint.freeform.addPoint", &json!({"at": [40, 20], "color": "#ff0000"})).unwrap()["index"].as_u64().unwrap() as usize;
    assert_eq!(colors(&s)[i], red);
    s.execute("paint.freeform.setPoint", &json!({"index": 1, "color": "#53aadf"})).unwrap();
    assert_eq!(colors(&s)[1], blue);
    // New stops recolor the three points from their CMYK values.
    s.execute("paint.editGradient", &json!({"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#ff0000"}]})).unwrap();
    let stored = vectorcraft_color::Gradient::new(
        Default::default(),
        vec![vectorcraft_color::GradientStop::new(0.0, managed_cmyk(Color::WHITE)), vectorcraft_color::GradientStop::new(1.0, red)],
    );
    // The points mix in the model the stops share (#2829): CMYK here.
    assert_eq!(colors(&s), [0.0, 0.5, 1.0].map(|t| stored.sample_with(t, Color::lerp_keep_model).0), "{:?}", colors(&s));

    let m = rect(&mut s, 300.0);
    s.execute("object.mesh.create", &json!({"ids": [m.0], "rows": 1, "cols": 1})).unwrap();
    let mesh = |s: &Session| match node(s, m).kind {
        NodeKind::Mesh(g) => g.points.iter().map(|p| p.color).collect::<Vec<_>>(),
        k => panic!("not a mesh: {k:?}"),
    };
    s.execute("object.mesh.setPointColor", &json!({"id": m.0, "index": 1, "color": "#53aadf", "keepModel": true})).unwrap();
    assert_eq!(mesh(&s)[1], Color::rgb8(83, 170, 223), "keepModel keeps RGB");
    s.execute("object.mesh.setPointColor", &json!({"id": m.0, "index": 0, "color": "#53aadf"})).unwrap();
    assert_eq!(mesh(&s)[0], blue);
    let i = s.execute("object.mesh.addLine", &json!({"id": m.0, "x": 320, "y": 30, "color": "#ff0000"})).unwrap()["index"].as_u64().unwrap() as usize;
    assert_eq!(mesh(&s)[i], red);
    let cyan = Color::cmyk(0.5, 0.2, 0.0, 0.0);
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 50, "m": 20, "y": 0, "k": 0}})).unwrap();
    let before = mesh(&s).len();
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 335.0, 45.0), ViewInfo::default()).unwrap();
    let after = mesh(&s);
    assert!(after.len() > before, "the click adds a line");
    assert!(after.contains(&cyan), "{after:?}");
    // An RGB fill kept with keepModel stays RGB on the new point.
    let orange = Color::rgb8(255, 128, 0);
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff8000", "keepModel": true})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 340.0, 20.0), ViewInfo::default()).unwrap();
    assert!(mesh(&s).contains(&orange), "{:?}", mesh(&s));
}

/// In a CMYK document, `paint.editGradient`, `paint.freeform.addPoint` and `setPoint`, and
/// `object.mesh.setPointColor` and `addLine` refuse a `keepModel` given as text or as another value
/// that is not true or false. The gradient, the mesh and the undo history stay as they were. Null is
/// read as `keepModel` left out.
#[test]
fn the_gradient_and_mesh_commands_refuse_a_keep_model_given_as_text() {
    let mut s = cmyk_session();
    let a = rect(&mut s, 10.0);
    let (cyan, magenta) = (json!({"c": 100, "m": 0, "y": 0, "k": 0}), json!({"c": 0, "m": 100, "y": 0, "k": 0}));
    let points = json!([{"at": [20, 20], "color": cyan}, {"at": [50, 50], "color": magenta}]);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "freeform", "freeform": {"points": points}}})).unwrap();
    let m = rect(&mut s, 300.0);
    s.execute("object.mesh.create", &json!({"ids": [m.0], "rows": 1, "cols": 1})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let before = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#53aadf"}]);
    let calls = [
        ("paint.editGradient", json!({"stops": stops, "keepModel": "true"})),
        ("paint.freeform.addPoint", json!({"at": [40, 20], "color": "#ff0000", "keepModel": "true"})),
        ("paint.freeform.setPoint", json!({"index": 1, "color": "#ff0000", "keepModel": 1})),
        ("object.mesh.setPointColor", json!({"id": m.0, "index": 1, "color": "#ff0000", "keepModel": "false"})),
        ("object.mesh.addLine", json!({"id": m.0, "x": 320, "y": 30, "color": "#ff0000", "keepModel": [true]})),
    ];
    for (cmd, p) in &calls {
        refuses_keep_model(&mut s, cmd, p);
        assert_eq!((s.doc().unwrap().doc.clone(), undo_len(&s)), before, "{cmd} {p}");
    }
    s.execute("object.mesh.setPointColor", &json!({"id": m.0, "index": 1, "color": "#ff0000"})).unwrap();
    let NodeKind::Mesh(g) = node(&s, m).kind else { panic!("not a mesh") };
    assert_eq!(g.points[1].color, managed_cmyk(Color::rgb8(255, 0, 0)));
}

#[test]
fn the_options_are_a_preference() {
    let mut s = Session::new();
    assert!(s.execute("eyedropper.setOptions", &json!({"sampleSize": 4})).is_err());
    assert!(s.execute("eyedropper.setOptions", &json!({"apply": {"character": 1}})).is_err());
    s.execute("eyedropper.setOptions", &json!({"sampleSize": 3, "apply": {"paragraph": false}})).unwrap();
    let got = s.execute("prefs.get", &json!({"key": "eyedropper"})).unwrap();
    assert_eq!((&got["sampleSize"], &got["apply"]["paragraph"], &got["pickUp"]["paragraph"]), (&json!(3), &json!(false), &json!(true)));
    s.execute("prefs.set", &json!({"key": "eyedropper", "value": {"pickUp": {"appearance": false}}})).unwrap();
    assert!(!s.prefs.eyedropper.pick_up.appearance.fill.color && s.prefs.eyedropper.sample_size == 3);
    // Saved with the preferences; older preferences (no options) load the defaults.
    let back: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(back, s.prefs);
    let mut old = Prefs::default().to_json();
    old.as_object_mut().unwrap().remove("eyedropper");
    assert_eq!(serde_json::from_value::<Prefs>(old).unwrap().eyedropper, EyedropperOptions::default());
    s.execute("prefs.reset", &json!({})).unwrap();
    assert_eq!(s.prefs.eyedropper, EyedropperOptions::default());
}

#[test]
fn type_takes_the_stroke_options_it_has() {
    let mut s = session();
    let (src, _) = source_and_target(&mut s);
    s.execute("select.set", &json!({"ids": [src.0]})).unwrap();
    s.execute("stroke.set", &json!({"dash": [4, 2]})).unwrap();
    let dst = id_of(s.execute("text.create", &json!({"x": 10, "y": 400, "text": "Target"})).unwrap());
    s.execute("eyedropper.setOptions", &json!({"apply": {"appearance": {"stroke": {"dash": false}}}})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let NodeKind::Text(t) = &node(&s, dst).kind else { panic!("not type") };
    let st = t.first_style();
    assert_eq!((st.stroke.color().unwrap().to_hex(), st.stroke_width, st.stroke_cap), ("#0000ff".into(), 5.0, LineCap::Round));
    assert!(st.stroke_dash.is_none(), "the dash pattern isn't applied");
}

/// Unsupported object transparency must fail atomically; opting out still samples the range.
#[test]
fn eyedropper_text_range_rejects_object_transparency_without_changes() {
    for transparency in [json!({"opacity": 50}), json!({"blend": "multiply"})] {
        let mut s = session();
        s.prefs.placeholder_text = false;
        let src = rect(&mut s, 300.0);
        s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
        s.execute("transparency.set", &transparency).unwrap();
        let view = ViewInfo::default();
        s.select_tool("type", view).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 20.0, 300.0), view).unwrap();
        }
        s.tool_text("MAMA NA KAZI", view).unwrap();
        s.set_tool_option("select", &json!({"start": 0, "end": 4}));
        s.select_tool("eyedropper", view).unwrap();
        s.execute("paint.setFill", &json!({"color": "#b00000"})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let paint = s.paint.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let selection = s.tool_options();
        let err = s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap_err();
        assert!(err.to_string().contains("object transparency"), "{err}");
        assert_eq!(s.doc().unwrap().doc, doc);
        assert_eq!(s.paint, paint);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        assert_eq!(s.tool_options(), selection);
        // Disabling transparency still copies the paint to just the highlighted characters.
        s.execute("appearance.copyFrom", &json!({"source": src.0, "apply": {"appearance": {"transparency": false}}})).unwrap();
        let dst = s.doc().unwrap().selection.objects[0];
        let NodeKind::Text(t) = node(&s, dst).kind else { panic!() };
        assert_eq!(t.runs[0].text, "MAMA");
        assert_eq!(t.runs[0].style.fill.color().unwrap().to_hex(), "#00ff00");
        assert_eq!(t.runs[1].text, " NA KAZI");
        let NodeKind::Text(before) = &doc.node(dst).unwrap().kind else { panic!() };
        assert_eq!(t.runs[1].style, before.runs.last().unwrap().style);
    }
}

/// An opaque sample cannot replace only a range's inherited object transparency.
#[test]
fn eyedropper_text_range_rejects_target_transparency_without_changes() {
    for transparency in [json!({"opacity": 50}), json!({"blend": "multiply"})] {
        let mut s = session();
        s.prefs.placeholder_text = false;
        let src = rect(&mut s, 300.0);
        s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
        let view = ViewInfo::default();
        s.select_tool("type", view).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 20.0, 300.0), view).unwrap();
        }
        s.tool_text("MAMA NA KAZI", view).unwrap();
        let dst = s.doc().unwrap().selection.objects[0];
        s.execute("transparency.set", &transparency).unwrap();
        s.set_tool_option("select", &json!({"start": 0, "end": 4}));
        s.select_tool("eyedropper", view).unwrap();
        s.execute("paint.setFill", &json!({"color": "#b00000"})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let paint = s.paint.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let selection = s.tool_options();
        let err = s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap_err();
        assert!(err.to_string().contains("object transparency"), "{err}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.paint, paint);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        assert_eq!(s.tool_options(), selection);
        // An explicit opt-out samples the range while retaining the object's transparency.
        s.execute("appearance.copyFrom", &json!({"source": src.0, "apply": {"appearance": {"transparency": false}}})).unwrap();
        let n = node(&s, dst);
        assert_eq!((n.opacity, n.blend), (before.node(dst).unwrap().opacity, before.node(dst).unwrap().blend));
        let NodeKind::Text(t) = n.kind else { panic!("not text") };
        assert_eq!(t.runs[0].text, "MAMA");
        assert_eq!(t.runs[0].style.fill.color().unwrap().to_hex(), "#00ff00");
        let NodeKind::Text(old) = &before.node(dst).unwrap().kind else { panic!("not text") };
        assert_eq!(t.runs[1].text, " NA KAZI");
        assert_eq!(t.runs[1].style, old.runs.last().unwrap().style);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

/// Choosing the Eyedropper from highlighted type must preserve the character target.
#[test]
fn eyedropper_styles_only_highlighted_characters() {
    let mut s = session();
    s.prefs.placeholder_text = false;
    let src = id_of(s.execute("text.create", &json!({"x": 300, "y": 100, "text": "Source"})).unwrap());
    s.execute("text.setStyle", &json!({"font": "Inter", "size": 30, "fill": "#00ff00"})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("type", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 20.0, 300.0), view).unwrap();
    }
    let dst = s.doc().unwrap().selection.objects[0];
    s.tool_text("MAMA NA KAZI", view).unwrap();
    s.set_tool_option("select", &json!({"start": 0, "end": 4}));
    let before = match node(&s, dst).kind {
        NodeKind::Text(t) => t.first_style(),
        _ => panic!(),
    };
    s.select_tool("eyedropper", view).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let NodeKind::Text(t) = node(&s, dst).kind else { panic!() };
    assert_eq!(t.runs.len(), 2, "only MAMA takes the sampled style");
    assert_eq!(t.runs[0].text, "MAMA");
    assert_eq!(t.runs[0].style.size, 30.0);
    assert_eq!(t.runs[0].style.fill.color().unwrap().to_hex(), "#00ff00");
    assert_eq!(t.runs[1].text, " NA KAZI");
    assert_eq!(t.runs[1].style, before);
    s.execute("edit.undo", &json!({})).unwrap();
    let NodeKind::Text(t) = node(&s, dst).kind else { panic!() };
    assert_eq!(t.plain_text(), "MAMA NA KAZI", "undo keeps the separate typing step");
    assert_eq!(t.runs[0].style, before);
    s.execute("edit.redo", &json!({})).unwrap();
    s.select_tool("type", view).unwrap();
    assert_eq!(s.tool_options()["editing"], dst.0);
    assert_eq!((s.tool_options()["start"].as_u64(), s.tool_options()["end"].as_u64()), (Some(0), Some(4)));
}

/// A rectangle with a red fill at 50% that multiplies and a blue stroke that screens.
fn blending_rect(s: &mut Session) -> NodeId {
    let id = rect(s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.setItem", &json!({"index": 0, "opacity": 50, "blend": "multiply"})).unwrap();
    s.execute("appearance.setItem", &json!({"index": 1, "blend": "screen"})).unwrap();
    id
}

/// Characters have no blend mode. Those that take the fill and the stroke of art that blends get their paint and
/// opacity, and the reply names the blend modes that were not applied.
#[test]
fn a_pick_onto_characters_names_the_blend_modes_that_were_not_applied() {
    let mut s = session();
    s.prefs.placeholder_text = false;
    let src = blending_rect(&mut s);
    let whole = id_of(s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Whole"})).unwrap());
    let view = ViewInfo::default();
    s.select_tool("type", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 20.0, 300.0), view).unwrap();
    }
    let edited = s.doc().unwrap().selection.objects[0];
    s.tool_text("MAMA NA KAZI", view).unwrap();
    s.set_tool_option("select", &json!({"start": 0, "end": 4}));
    s.select_tool("eyedropper", view).unwrap();
    for (target, params, text) in [(edited, json!({"source": src.0}), "MAMA"), (whole, json!({"source": src.0, "ids": [whole.0]}), "Whole")] {
        let reply = s.execute("appearance.copyFrom", &params).unwrap();
        assert_eq!(reply["warning"], format!("{CHARACTER_BLEND_WARNING} Multiply, Screen"), "{text}");
        let type_object = sampled_type(&s, target);
        let run = &type_object.runs[0];
        assert_eq!(run.text, text);
        assert_eq!((run.style.fill.color().unwrap().to_hex(), run.style.fill_opacity), ("#ff0000".into(), 0.5), "{text}");
        assert_eq!(run.style.stroke.color().unwrap().to_hex(), "#0000ff", "{text}");
    }
    let fill_only = json!({"source": src.0, "ids": [whole.0], "apply": {"appearance": {"stroke": {"transparency": false}}}});
    let reply = s.execute("appearance.copyFrom", &fill_only).unwrap();
    assert_eq!(reply["warning"], format!("{CHARACTER_BLEND_WARNING} Multiply"));

    // Characters that keep their own paint lose the blend mode of a fill without one, and none of a stroke they lack.
    s.execute("appearance.setItem", &json!({"ids": [src.0], "index": 0, "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [whole.0], "none": true})).unwrap();
    let own_paint = json!({"appearance": {"fill": {"color": false}, "stroke": {"color": false}}});
    let reply = s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [whole.0], "apply": own_paint})).unwrap();
    assert_eq!(reply["warning"], format!("{CHARACTER_BLEND_WARNING} Multiply"));
    let style = &sampled_type(&s, whole).runs[0].style;
    assert_eq!(style.fill.color().unwrap().to_hex(), "#ff0000");
    assert!(style.stroke.is_none());
}

/// A pick gives no warning when the rows it writes keep their blend modes, or when it leaves transparency out.
#[test]
fn a_pick_that_loses_no_blend_mode_gives_no_warning() {
    let mut s = session();
    let src = blending_rect(&mut s);
    let path = rect(&mut s, 10.0);
    let plain = id_of(s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Plain"})).unwrap());
    let with_rows = type_with_rows(&mut s, 200.0, "#000000", &[("#00ff00", None)], &[("#00ff00", Some(2.0))]);
    let opaque = json!({"appearance": {"fill": {"transparency": false}, "stroke": {"transparency": false}}});
    for (what, params) in [
        ("a path", json!({"source": src.0, "ids": [path.0]})),
        ("type whose rows are replaced", json!({"source": src.0, "ids": [with_rows.0]})),
        ("characters without the transparency", json!({"source": src.0, "ids": [plain.0], "apply": opaque})),
        ("rows added to type", json!({"source": src.0, "ids": [plain.0], "append": true})),
        ("rows from type to type", json!({"source": with_rows.0, "ids": [plain.0]})),
    ] {
        assert_eq!(s.execute("appearance.copyFrom", &params).unwrap().get("warning"), None, "{what}");
    }
    for id in [path, with_rows, plain] {
        let n = node(&s, id);
        assert_eq!((n.appearance.fill().unwrap().blend, n.appearance.stroke().unwrap().blend), (BlendMode::Multiply, BlendMode::Screen), "{id:?}");
    }
}

/// Color-only sampling preserves multibyte ranges and clears stale targets on deselection.
#[test]
fn eyedropper_shift_color_preserves_other_characters_and_clears_on_deselect() {
    let mut s = session();
    s.prefs.placeholder_text = false;
    let src = rect(&mut s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#b00000"})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("type", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 20.0, 300.0), view).unwrap();
    }
    let dst = s.doc().unwrap().selection.objects[0];
    s.tool_text("Aé中Z", view).unwrap();
    s.set_tool_option("select", &json!({"start": 1, "end": 6}));
    let NodeKind::Text(before) = node(&s, dst).kind else { panic!() };
    click(&mut s, 325.0, 35.0, Mods { shift: true, ..Default::default() });
    let NodeKind::Text(t) = node(&s, dst).kind else { panic!() };
    assert_eq!(t.runs.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["A", "é中", "Z"]);
    assert_eq!(t.runs[0].style, before.first_style());
    assert_eq!(t.runs[2].style, before.first_style());
    assert_eq!(t.runs[1].style.fill.color().unwrap().to_hex(), "#00ff00");
    assert_eq!(t.runs[1].style.size, before.first_style().size);
    assert!(s.overlays(view).iter().any(|o| matches!(o, vectorcraft_tools::Overlay::TextSelection { .. })), "the highlighted range remains visible");
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.tool_options().get("editing").is_none_or(Value::is_null));
    s.execute("select.set", &json!({"ids": [dst.0]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let NodeKind::Text(t) = node(&s, dst).kind else { panic!() };
    assert!(
        t.runs.iter().all(|r| r.style.fill.color().unwrap().to_hex() == "#00ff00"),
        "after deselecting, ordinary object sampling styles the whole object"
    );
}

/// A screen color meant for highlighted characters goes to them or to nothing: once another tool drops the highlight,
/// it would fill the whole type object.
#[test]
fn a_screen_color_for_highlighted_characters_does_not_fill_the_whole_type() {
    let mut s = session();
    s.prefs.placeholder_text = false;
    let view = ViewInfo::default();
    s.select_tool("type", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 20.0, 300.0), view).unwrap();
    }
    s.tool_text("MAMA NA KAZI", view).unwrap();
    s.set_tool_option("select", &json!({"start": 0, "end": 4}));
    s.select_tool("eyedropper", view).unwrap();
    let target = s.tool_screen_sample(view).unwrap();
    assert_eq!(s.screen_sample_params(&target), Some(json!({"stroke": false})));
    s.select_tool("selection", view).unwrap();
    assert_eq!(s.screen_sample_params(&target), None);
}

/// A screen color meant for picked mesh points is dropped when their mesh was deselected or locked before it arrived,
/// though the Eyedropper keeps the picks.
#[test]
fn a_screen_color_for_picked_mesh_points_needs_their_mesh_selected() {
    let mut s = session();
    let m = rect(&mut s, 10.0);
    s.execute("object.mesh.create", &json!({"ids": [m.0], "rows": 1, "cols": 1})).unwrap();
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("eyedropper", view).unwrap();
    s.set_tool_option("meshPoints", &json!([{"id": m.0, "index": 1}]));
    let target = s.tool_screen_sample(view).unwrap();
    let params = Some(json!({"stroke": false, "ids": [m.0]}));
    assert_eq!(s.screen_sample_params(&target), params);
    s.active_mut().unwrap().selection.set([]);
    assert_eq!(s.tool_options()["meshPoints"], json!([{"id": m.0, "index": 1}]), "the pick stays");
    assert_eq!(s.screen_sample_params(&target), None, "deselected");
    s.active_mut().unwrap().selection.set([m]);
    assert_eq!(s.screen_sample_params(&target), params);
    std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(m).unwrap().locked = true;
    assert_eq!(s.screen_sample_params(&target), None, "locked");
}

/// A screen color goes to the selection even when a tool that paints with the chosen color is active when it arrives.
#[test]
fn a_screen_color_goes_to_the_selection_while_the_live_paint_bucket_is_active() {
    let mut s = session();
    let r = rect(&mut s, 10.0);
    let view = ViewInfo::default();
    s.select_tool("eyedropper", view).unwrap();
    let target = s.tool_screen_sample(view).unwrap();
    s.select_tool("livePaintBucket", view).unwrap();
    assert!(s.tool_paints(false));
    let mut params = s.screen_sample_params(&target).unwrap();
    params["color"] = json!("#123456");
    s.execute("paint.sampleColor", &params).unwrap();
    assert_eq!(node(&s, r).appearance.fill_paint().color(), Some(Color::rgb8(0x12, 0x34, 0x56)));
    // With nothing selected it changes only the default.
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.screen_sample_params(&target), Some(json!({"stroke": false})));
}

/// A red-filled source rectangle, and selected type with a blue object fill above its black characters.
fn source_and_type_with_a_fill(s: &mut Session) -> (NodeId, NodeId) {
    let src = rect(s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let dst = id_of(s.execute("text.create", &json!({"x": 10, "y": 300, "text": "Target"})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let at = node(s, dst).appearance.items.iter().position(|it| it.is_fill()).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": at})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    (src, dst)
}

fn character_fill(n: &Node) -> String {
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    t.runs[0].style.fill.color().map_or("none".into(), |c| c.to_hex())
}

fn fill_hex(n: &Node, at: Option<usize>) -> String {
    n.appearance.fill_at(at).unwrap().paint.color().unwrap().to_hex()
}

/// A pick of some attributes writes type's active object fill row and leaves its characters' fill as it was.
#[test]
fn a_pick_of_some_attributes_writes_the_active_fill_row_of_type() {
    let mut s = session();
    let (src, dst) = source_and_type_with_a_fill(&mut s);
    let row = s.appearance_item().unwrap();
    s.execute("eyedropper.setOptions", &json!({"pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
    let undo = undo_len(&s);
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let n = node(&s, dst);
    assert_eq!(fill_hex(&n, Some(row)), "#ff0000");
    assert_eq!(character_fill(&n), "#000000");
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    // The same pick again changes nothing and records no step.
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    assert_eq!(undo_len(&s), undo + 1);
}

/// With no row active, a pick of some attributes writes type's topmost object fill, not its characters.
#[test]
fn a_pick_of_some_attributes_without_an_active_row_writes_the_top_object_fill_of_type() {
    let mut s = session();
    let (src, dst) = source_and_type_with_a_fill(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [dst.0]})).unwrap();
    assert_eq!(s.appearance_item(), None);
    s.execute("eyedropper.setOptions", &json!({"pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let n = node(&s, dst);
    assert_eq!(fill_hex(&n, None), "#ff0000");
    assert_eq!(character_fill(&n), "#000000");
}

/// A whole pick with no active row replaces type's own rows: the picked rows paint below the characters, which
/// keep no fill or stroke of their own.
#[test]
fn a_whole_pick_puts_the_picked_rows_below_the_characters_of_type_with_rows() {
    let mut s = session();
    let (src, dst) = source_and_type_with_a_fill(&mut s);
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let n = node(&s, dst);
    let fills: Vec<String> = (0..n.appearance.items.len()).filter(|i| n.appearance.items[*i].is_fill()).map(|i| fill_hex(&n, Some(i))).collect();
    assert_eq!(fills, ["#ff0000"], "the blue row is replaced");
    assert_eq!(n.appearance.contents_at(), n.appearance.items.len());
    assert_eq!(character_fill(&n), "none");
    let NodeKind::Text(t) = &n.kind else { panic!() };
    assert!(t.runs[0].style.stroke.is_none());
}

/// Type with rows of its own gives those rows when it is the source.
#[test]
fn type_with_its_own_rows_gives_those_rows_as_a_source() {
    let mut s = session();
    let (src, typed) = source_and_type_with_a_fill(&mut s);
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let dst = rect(&mut s, 10.0);
    s.execute("appearance.copyFrom", &json!({"source": typed.0})).unwrap();
    let n = node(&s, dst);
    assert_eq!(fill_hex(&n, None), "#ff0000", "the rows the first pick gave the type");
}

/// Type with only an object fill row gives that row with its characters' stroke above it.
#[test]
fn type_with_a_fill_row_gives_its_characters_stroke_as_a_source() {
    let mut s = session();
    let typed = id_of(s.execute("text.create", &json!({"x": 10, "y": 300, "text": "Source"})).unwrap());
    s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let at = node(&s, typed).appearance.items.iter().position(|it| it.is_fill()).unwrap();
    s.execute("appearance.setItem", &json!({"index": at, "color": "#0000ff"})).unwrap();
    let dst = rect(&mut s, 10.0);
    s.execute("appearance.copyFrom", &json!({"source": typed.0})).unwrap();
    let n = node(&s, dst);
    assert_eq!(fill_hex(&n, None), "#0000ff");
    assert_eq!(n.appearance.stroke().unwrap().paint.color().unwrap().to_hex(), "#00ff00");
}

/// The colors of the rows below and above the characters of type, from the bottom up.
fn rows_around(n: &Node) -> (Vec<String>, Vec<String>) {
    let (below, above) = n.appearance.split_contents();
    let hex = |rows: &[vectorcraft_doc::AppearanceItem]| rows.iter().map(|it| it.paint().color().unwrap().to_hex()).collect();
    (hex(below), hex(above))
}

/// A copy from type with a white stroke behind red characters keeps the stroke behind them, on plain type and on type
/// with rows, given by `ids` (a drop of the Appearance panel's thumbnail) or selected (#14345).
#[test]
fn type_gives_other_type_its_stroke_behind_the_characters() {
    for (rows, by_ids) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut s = session();
        let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", Some(5.0))], &[]);
        let own: &[(&str, Option<f64>)] = if rows { &[("#0000ff", None)] } else { &[] };
        let dst = type_with_rows(&mut s, 10.0, "#000000", &[], own);
        let (before, undo) = (node(&s, dst), undo_len(&s));
        let pick = if by_ids { json!({"source": src.0, "ids": [dst.0]}) } else { json!({"source": src.0}) };
        s.execute("appearance.copyFrom", &pick).unwrap();
        let n = node(&s, dst);
        assert_eq!(rows_around(&n), (vec!["#ffffff".into()], vec![]), "rows: {rows}, by ids: {by_ids}");
        assert_eq!(n.appearance.stroke_width(), 5.0);
        assert_eq!(character_fill(&n), "#ff0000");
        let NodeKind::Text(t) = &n.kind else { panic!("not type") };
        assert!(t.runs[0].style.stroke.is_none(), "the row's stroke stays off the characters");
        assert_eq!(undo_len(&s), undo + 1, "one undo step");
        s.execute("appearance.copyFrom", &pick).unwrap();
        assert_eq!(undo_len(&s), undo + 1, "the same copy again changes nothing");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, dst), before);
    }
}

/// Every row of type goes to other type on its side of the characters, with the object's effects.
#[test]
fn type_gives_other_type_every_row_and_effect() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", Some(9.0)), ("#00ff00", Some(5.0))], &[("#0000ff", None)]);
    s.execute("effect.apply", &json!({"effect": "distort.roughen", "ids": [src.0]})).unwrap();
    let dst = type_with_rows(&mut s, 10.0, "#000000", &[], &[]);
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
    let (from, to) = (node(&s, src), node(&s, dst));
    assert_eq!(rows_around(&to), (vec!["#ffffff".into(), "#00ff00".into()], vec!["#0000ff".into()]));
    assert_eq!(to.appearance.effects.len(), 1);
    assert_eq!(to.appearance, from.appearance);
    assert_eq!(character_fill(&to), "#ff0000");
}

/// Plain type clears the rows and effects of the type it is copied to, whose characters take its paints.
#[test]
fn plain_type_clears_the_rows_of_other_type() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[], &[]);
    let dst = type_with_rows(&mut s, 10.0, "#000000", &[("#ffffff", Some(5.0))], &[("#0000ff", None)]);
    s.execute("effect.apply", &json!({"effect": "distort.roughen", "ids": [dst.0]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
    let n = node(&s, dst);
    assert_eq!(rows_around(&n), (vec![], vec![]));
    assert!(n.appearance.effects.is_empty());
    assert_eq!(character_fill(&n), "#ff0000");
}

/// Alt-click gives the clicked type the rows of the selected type, or with nothing selected those of the type picked up
/// last, on their side of the characters.
#[test]
fn a_reverse_copy_and_the_remembered_type_keep_the_stroke_behind_the_characters() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", Some(5.0))], &[]);
    let [first, second] = [10.0, 150.0].map(|x| type_with_rows(&mut s, x, "#000000", &[], &[]));
    s.execute("select.set", &json!({"ids": [src.0]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": first.0, "reverse": true})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": second.0, "reverse": true})).unwrap();
    for id in [first, second] {
        let n = node(&s, id);
        assert_eq!(rows_around(&n), (vec!["#ffffff".into()], vec![]));
        assert_eq!(character_fill(&n), "#ff0000");
    }
}

/// Type "Type" with a blue "Ty" and a red "pe" with wide tracking. `rectangle`: over a yellow fill row with a Rectangle
/// effect.
fn mixed_type(s: &mut Session, x: f64, rectangle: bool) -> NodeId {
    let rows: &[(&str, Option<f64>)] = if rectangle { &[("#ffff00", None)] } else { &[] };
    let id = type_with_rows(s, x, "#0000ff", rows, &[]);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 2, "end": 4, "fill": "#ff0000", "tracking": 200})).unwrap();
    if rectangle {
        s.execute("effect.apply", &json!({"effect": "convertToShape.rectangle", "ids": [id.0], "item": 0})).unwrap();
    }
    id
}

/// The text, fill and tracking of each run of type `id`.
fn run_styles(s: &Session, id: NodeId) -> Vec<(String, String, f64)> {
    let NodeKind::Text(t) = node(s, id).kind else { panic!("not type") };
    t.runs.iter().map(|r| (r.text.clone(), r.style.fill.color().unwrap().to_hex(), r.style.tracking)).collect()
}

fn run_style(text: &str, fill: &str, tracking: f64) -> (String, String, f64) {
    (text.into(), fill.into(), tracking)
}

/// An Eyedropper click on the last character of type `id`.
fn click_last_character(s: &mut Session, id: NodeId, mods: Mods) {
    let b = node(s, id).geometric_bounds().unwrap();
    click(s, b.x1 - 0.1 * b.width(), b.center().y, mods);
}

/// A click on a word of the selected type gives the word's style to all of it, also with a Rectangle effect, whose row
/// stays. The same click again records no undo step (#16816).
#[test]
fn a_click_on_a_word_of_the_selected_type_styles_all_of_it() {
    for rectangle in [false, true] {
        let mut s = session();
        let id = mixed_type(&mut s, 10.0, rectangle);
        s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 50})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let (before, undo) = (node(&s, id), undo_len(&s));
        click_last_character(&mut s, id, Mods::default());
        let n = node(&s, id);
        assert_eq!(run_styles(&s, id), [run_style("Type", "#ff0000", 200.0)], "rectangle: {rectangle}");
        assert_eq!((&n.appearance, n.opacity), (&before.appearance, before.opacity));
        assert_eq!(undo_len(&s), undo + 1);
        click_last_character(&mut s, id, Mods::default());
        assert_eq!(undo_len(&s), undo + 1, "the same click again changes nothing");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, id), before);
    }
}

/// Type takes the sampled character's zero stroke weight across all its runs.
#[test]
fn a_click_on_a_word_of_its_own_type_keeps_zero_stroke_weight() {
    let mut s = session();
    let id = mixed_type(&mut s, 10.0, false);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": 2, "stroke": "#000000", "strokeWidth": 3})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 2, "end": 4, "stroke": "#00ff00", "strokeWidth": 0})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    click_last_character(&mut s, id, Mods::default());
    assert_eq!(run_styles(&s, id), [run_style("Type", "#ff0000", 200.0)]);
    let style = sampled_type(&s, id).first_style();
    assert_eq!((style.stroke, style.stroke_width), (Paint::solid(Color::rgb8(0, 255, 0)), 0.0));
}

/// Type takes its own character's style when the other target is graph design art.
#[test]
fn a_copy_to_its_own_type_skips_graph_design_art() {
    let mut s = session();
    let id = mixed_type(&mut s, 10.0, false);
    let art = rect(&mut s, 300.0);
    super::gradient::wrap_in_graph_design(Arc::make_mut(&mut s.doc_mut().unwrap().doc), art);
    let before = node(&s, art);
    let result = s.execute("appearance.copyFrom", &json!({"source": id.0, "at": 2, "ids": [id.0, art.0]})).unwrap();
    assert_eq!(result["ids"], json!([id.0]));
    assert_eq!(run_styles(&s, id), [run_style("Type", "#ff0000", 200.0)]);
    assert_eq!(node(&s, art), before);
}

/// A click on a word of other type gives the selected type that word's style and the clicked type's rows, whether one
/// or both have a Rectangle effect. Alt-click with nothing selected then copies the same word.
#[test]
fn a_click_on_a_word_of_other_type_copies_that_word() {
    for (from, to) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut s = session();
        let src = mixed_type(&mut s, 300.0, from);
        let [dst, later] = [10.0, 150.0].map(|x| mixed_type(&mut s, x, to));
        let before = node(&s, src);
        s.execute("select.set", &json!({"ids": [dst.0]})).unwrap();
        click_last_character(&mut s, src, Mods::default());
        s.execute("select.none", &json!({})).unwrap();
        click_last_character(&mut s, later, Mods { alt: true, ..Default::default() });
        for id in [dst, later] {
            let styles = run_styles(&s, id);
            assert!(!styles.is_empty() && styles.iter().all(|(_, fill, tracking)| fill == "#ff0000" && *tracking == 200.0), "{styles:?}");
            assert_eq!(node(&s, id).appearance, before.appearance, "rectangle from {from} to {to}");
        }
        assert_eq!(node(&s, src), before);
    }
}

/// The selected part of a dynamic symbol instance takes the clicked character's fill and stroke, and an Alt-click with
/// nothing selected gives them again.
#[test]
fn a_dynamic_symbol_part_takes_and_remembers_the_clicked_character() {
    let mut s = session();
    let src = mixed_type(&mut s, 300.0, false);
    s.execute("text.setRangeStyle", &json!({"id": src.0, "start": 2, "end": 4, "stroke": "#00ff00", "strokeWidth": 2})).unwrap();
    let [a, b, target] = [10.0, 80.0, 150.0].map(|x| rect(&mut s, x));
    let inst = id_of(s.execute("symbol.new", &json!({"name": "Pair", "ids": [a.0, b.0], "type": "dynamic"})).unwrap());
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    assert_eq!(s.execute("appearance.copyFrom", &json!({"source": src.0, "at": 2})).unwrap()["ids"], json!([inst.0]));
    let instance = node(&s, inst);
    let [part] = instance.extras().symbol_overrides.as_slice() else { panic!("expected one part override") };
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let green = Paint::solid(Color::rgb8(0, 255, 0));
    assert_eq!(part.path, [1]);
    assert_eq!((&part.fill, &part.stroke), (&Some(red.clone()), &Some(green.clone())));

    s.execute("select.none", &json!({})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": target.0, "reverse": true})).unwrap();
    let appearance = node(&s, target).appearance;
    assert_eq!((appearance.fill_paint(), appearance.stroke_paint(), appearance.stroke_width()), (red, green, 2.0));
}

/// A graph label that took the style of its own character keeps it, its rows and its opacity when the graph is redrawn.
#[test]
fn a_graph_label_keeps_its_clicked_character_paint_after_redrawing() {
    let mut s = session();
    let csv = ",2024\nQ1,3\nQ2,5";
    let graph = id_of(s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap());
    let label = |s: &Session| {
        let graph = node(s, graph);
        let axes = graph.children().unwrap().iter().find(|n| n.name.as_deref() == Some("Axes")).unwrap();
        axes.children().unwrap().iter().find(|n| matches!(&n.kind, NodeKind::Text(t) if t.plain_text() == "Q1")).unwrap().id
    };
    let id = label(&s);
    s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [id.0], "index": 0, "color": "#ffff00"})).unwrap();
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 40})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 1, "end": 2, "fill": "#ff0000", "stroke": "#00ff00", "strokeWidth": 2})).unwrap();
    let before = node(&s, id);
    s.execute("appearance.copyFrom", &json!({"source": id.0, "at": 1, "ids": [id.0]})).unwrap();
    s.execute("graph.setData", &json!({"id": graph.0, "csv": ",2024\nQ1,4\nQ2,6"})).unwrap();
    let id = label(&s);
    assert_eq!(run_styles(&s, id), [run_style("Q1", "#ff0000", 0.0)]);
    let text = sampled_type(&s, id);
    assert_eq!((text.first_style().stroke.clone(), text.first_style().stroke_width), (Paint::solid(Color::rgb8(0, 255, 0)), 2.0));
    let after = node(&s, id);
    assert_eq!((&after.appearance.items, after.opacity), (&before.appearance.items, 0.4));
}

/// With characters of the clicked type highlighted, only they take the clicked word's style, also when the type is
/// translucent.
#[test]
fn a_click_on_a_word_styles_the_highlighted_characters_of_its_type() {
    let mut s = session();
    let other = rect(&mut s, 300.0);
    let id = mixed_type(&mut s, 10.0, true);
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 50})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, other.0]})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"id": id.0, "start": 0, "end": 1}));
    let other_before = node(&s, other);
    let undo = undo_len(&s);
    click_last_character(&mut s, id, Mods::default());
    let red = [run_style("T", "#ff0000", 200.0), run_style("y", "#0000ff", 0.0), run_style("pe", "#ff0000", 200.0)];
    assert_eq!(run_styles(&s, id), red);
    assert_eq!(node(&s, other), other_before);
    assert!(s.doc().unwrap().selection.contains(other));
    let after = s.doc().unwrap().doc.clone();
    click_last_character(&mut s, id, Mods::default());
    assert_eq!(s.doc().unwrap().doc, after);
    assert_eq!(undo_len(&s), undo + 1, "the same click again changes nothing");
}

/// The clicked paragraph's attributes go to the type's other paragraphs, which keep the numbers their lists start at.
#[test]
fn a_clicked_paragraph_keeps_the_list_starts_of_its_type() {
    use vectorcraft_doc::text::{Bullet, ParaList};

    let mut s = session();
    let id = id_of(s.execute("text.create", &json!({"x": 10, "y": 300, "text": "One\nTwo"})).unwrap());
    s.edit("Lists", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not type") };
        t.edit_paras(Some(0..1), |p| p.list = Some(ParaList { start: Some(5), ..ParaList::bulleted(Bullet::Dot) }));
        t.edit_paras(Some(1..2), |p| {
            p.list = Some(ParaList::bulleted(Bullet::Dot));
            p.justify = Justify::Right;
        });
        Ok(())
    })
    .unwrap();
    s.execute("appearance.copyFrom", &json!({"source": id.0, "at": 4, "ids": [id.0]})).unwrap();
    let NodeKind::Text(t) = node(&s, id).kind else { panic!("not type") };
    let paragraphs: Vec<_> = t.paragraph_styles().iter().map(|p| (p.justify, p.list.unwrap().start)).collect();
    assert_eq!(paragraphs, [(Justify::Right, Some(5)), (Justify::Right, None)]);
}

/// `at` picks the paint defaults too, and is refused past the text, for a source without text and with `reverse`.
#[test]
fn the_sampled_character_must_be_in_the_source() {
    let mut s = session();
    let id = mixed_type(&mut s, 10.0, false);
    let other = rect(&mut s, 300.0);
    let empty = id_of(s.execute("text.create", &json!({"x": 150, "y": 300, "text": ""})).unwrap());
    let missing = NodeId(u64::MAX);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": id.0, "at": 2})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": id.0, "at": 0, "defaultsOnly": true})).unwrap();
    let bad = |message: &str| format!("invalid parameters for `appearance.copyFrom`: {message}");
    let past_end = "`at` is past the end of the text of `source`";
    let null = "`at` must be a number, not null";
    for (params, expected, replay) in [
        (json!({"source": id.0, "at": 4}), bad(past_end), false),
        (json!({"source": id.0, "at": "2"}), bad("`at` must be a number, not \"2\""), false),
        (json!({"source": id.0, "at": -1}), bad("`at` must be a whole number"), false),
        (json!({"source": id.0, "at": 1.5}), bad("`at` must be a whole number"), false),
        (json!({"source": id.0, "at": null}), bad(null), false),
        (json!({"source": id.0, "at": null}), bad(null), true),
        (json!({"source": id.0, "at": 2, "reverse": true}), bad("`at` cannot be combined with `reverse`, which copies onto `source`"), false),
        (json!({"source": other.0, "at": 0}), bad("`at` needs type as `source`"), false),
        (json!({"source": empty.0, "at": 0}), bad(past_end), false),
        (json!({"source": missing.0, "at": 0}), EngineError::NoNode(missing).to_string(), false),
    ] {
        let (before, undo, defaults) = (s.doc().unwrap().doc.clone(), undo_len(&s), s.paint.clone());
        let result = if replay { s.replay("appearance.copyFrom", &params) } else { s.execute("appearance.copyFrom", &params) };
        assert_eq!(result.unwrap_err().to_string(), expected, "{params}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_len(&s), undo);
        assert_eq!(s.paint, defaults);
        s.execute("appearance.copyFrom", &json!({"source": other.0, "reverse": true})).unwrap();
        assert_eq!(fill_hex(&node(&s, other), None), "#ff0000");
    }
    let undo = undo_len(&s);
    s.execute("appearance.copyFrom", &json!({"source": id.0, "at": 2, "defaultsOnly": true})).unwrap();
    assert_eq!(s.paint.fill.color().unwrap().to_hex(), "#ff0000");
    assert_eq!(undo_len(&s), undo);
}

/// A color-only pick onto a path copies the sampled paint metadata and keeps the metadata of the other row.
#[test]
fn a_color_only_pick_copies_path_paint_metadata() {
    for fill in [true, false] {
        let mut s = session();
        let (src, dst) = source_and_target(&mut s);
        s.edit("Paint sources", |d, _| {
            for (id, fill, stroke) in [(src, Color::WHITE, Color::BLACK), (dst, Color::BLACK, Color::WHITE)] {
                let ap = &mut d.node_mut(id).unwrap().appearance;
                let f = ap.fill_mut().unwrap();
                f.plate_source = Some(Box::new(Paint::solid(fill)));
                f.source_inks = Some(Arc::new(vec![(fill, Some("Fill ink".into()))]));
                let k = ap.stroke_mut().unwrap();
                k.plate_source = Some(Box::new(Paint::solid(stroke)));
                k.source_inks = Some(Arc::new(vec![(stroke, Some("Stroke ink".into()))]));
            }
            Ok(())
        })
        .unwrap();
        let source = node(&s, src).appearance;
        let mut expected = node(&s, dst).appearance;
        if fill {
            let (t, f) = (expected.fill_mut().unwrap(), source.fill().unwrap());
            (t.paint, t.plate_source, t.source_inks) = (f.paint.clone(), f.plate_source.clone(), f.source_inks.clone());
        } else {
            let (t, k) = (expected.stroke_mut().unwrap(), source.stroke().unwrap());
            (t.paint, t.plate_source, t.source_inks) = (k.paint.clone(), k.plate_source.clone(), k.source_inks.clone());
        }
        s.execute("eyedropper.setOptions", &json!({"apply": false})).unwrap();
        let apply = if fill { json!({"appearance": {"fill": {"color": true}}}) } else { json!({"appearance": {"stroke": {"color": true}}}) };
        s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0], "apply": apply})).unwrap();
        assert_eq!(node(&s, dst).appearance, expected);
    }
}

/// The ink data of a run's fill and stroke stays with a paint that is not copied and comes with one that is.
#[test]
fn character_attributes_keep_the_target_paint_metadata() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[], &[]);
    let dst = type_with_rows(&mut s, 10.0, "#0000ff", &[], &[]);
    s.edit("Paint sources", |d, _| {
        for (id, fill, stroke, tracking) in [(src, Color::WHITE, Color::BLACK, 200.0), (dst, Color::BLACK, Color::WHITE, 0.0)] {
            let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not type") };
            let style = &mut t.runs[0].style;
            style.tracking = tracking;
            style.stroke = Paint::solid(stroke);
            style.stroke_width = 2.0;
            style.fill_plate_source = Some(Box::new(Paint::solid(fill)));
            style.stroke_plate_source = Some(Box::new(Paint::solid(stroke)));
            style.fill_source_inks = Some(Arc::new(vec![(fill, Some("Fill ink".into()))]));
            style.stroke_source_inks = Some(Arc::new(vec![(stroke, Some("Stroke ink".into()))]));
        }
        Ok(())
    })
    .unwrap();
    let mut expected = sampled_type(&s, dst).first_style();
    expected.tracking = 200.0;
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0], "apply": {"character": true, "appearance": false}})).unwrap();
    assert_eq!(sampled_type(&s, dst).first_style(), expected);

    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
    assert_eq!(sampled_type(&s, dst).first_style(), sampled_type(&s, src).first_style());
}

/// A glyph chosen for one character stays when type takes other attributes in the same face, and goes with the face or
/// when another glyph form comes with them.
#[test]
fn a_copied_style_keeps_the_glyph_chosen_for_a_character() {
    use vectorcraft_doc::GlyphChoice;
    use vectorcraft_doc::text::GlyphForm;

    let chosen = GlyphChoice { ch: 'T', gid: 7, font: "Any".into(), version: String::new() };
    for (same_face, form, kept) in [(true, GlyphForm::Default, true), (false, GlyphForm::Default, false), (true, GlyphForm::Traditional, false)] {
        let mut s = session();
        let [src, dst] = [300.0, 10.0].map(|x| type_with_rows(&mut s, x, "#000000", &[], &[]));
        s.edit("Glyph", |d, _| {
            for (id, glyph) in [(src, None), (dst, Some(chosen.clone()))] {
                let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not type") };
                let style = &mut t.runs[0].style;
                style.glyph_alternate = glyph;
                if id == src {
                    style.tracking = 50.0;
                    style.glyph_form = form;
                    style.font_family = if same_face { style.font_family.clone() } else { "Another Family".into() };
                }
            }
            Ok(())
        })
        .unwrap();
        s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
        let NodeKind::Text(t) = node(&s, dst).kind else { panic!("not type") };
        assert_eq!(t.first_style().tracking, 50.0);
        assert_eq!(t.first_style().glyph_alternate, kept.then(|| chosen.clone()));
    }
}

/// Shift+Alt-click appends the clicked character's fill and stroke as rows, and leaves the clicked type as it is.
#[test]
fn an_append_uses_the_clicked_character_and_keeps_the_source() {
    let mut s = session();
    let src = mixed_type(&mut s, 300.0, false);
    s.execute("text.setRangeStyle", &json!({"id": src.0, "start": 2, "end": 4, "stroke": "#00ff00", "strokeWidth": 2})).unwrap();
    let dst = type_with_rows(&mut s, 10.0, "#000000", &[], &[("#ffffff", None)]);
    let before = node(&s, src);
    s.execute("select.set", &json!({"ids": [src.0, dst.0]})).unwrap();
    click_last_character(&mut s, src, Mods { shift: true, alt: true, ..Default::default() });
    let target = node(&s, dst);
    assert_eq!(rows_around(&target), (vec![], vec!["#ffffff".into(), "#ff0000".into(), "#00ff00".into()]));
    assert_eq!(target.appearance.stroke_width(), 2.0);
    assert_eq!(run_styles(&s, dst), [run_style("Type", "#000000", 0.0)]);
    assert_eq!(node(&s, src), before);
}

/// Shift+Alt-click adds each row of type on its side of the other type's characters, the characters' fill on top of
/// them, and the active row stays the same row.
#[test]
fn an_appended_type_row_keeps_its_side_of_the_characters() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", Some(5.0))], &[("#00ff00", Some(1.0))]);
    let dst = type_with_rows(&mut s, 10.0, "#000000", &[("#777777", Some(9.0))], &[("#0000ff", None)]);
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0, "append": true})).unwrap();
    let n = node(&s, dst);
    let (below, above) = rows_around(&n);
    assert_eq!(below, ["#777777", "#ffffff"]);
    assert_eq!(above, ["#0000ff", "#ff0000", "#00ff00"]);
    assert_eq!(character_fill(&n), "#000000", "the characters keep their fill");
    assert_eq!(s.appearance_item(), Some(2), "the blue fill moved up over the added stroke");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), Some(1));
    // A row below the characters stays where it is.
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0, "append": true})).unwrap();
    assert_eq!(s.appearance_item(), Some(0));
}

/// Rows appended while a preview is open are dropped with it, and the active row goes back to the row it was, also when
/// another preview replaces the open one. A row chosen after the append stays the active one.
#[test]
fn canceling_a_preview_puts_back_the_row_an_append_moved() {
    for (previewed, replaced, chosen) in
        [(false, false, None), (true, false, None), (true, true, None), (true, false, Some(0)), (true, true, Some(0))]
    {
        let mut s = session();
        let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", Some(5.0))], &[]);
        let dst = type_with_rows(&mut s, 10.0, "#000000", &[("#777777", Some(9.0))], &[("#0000ff", None)]);
        s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        let before = node(&s, dst);
        s.begin_interaction("Move").unwrap();
        if previewed {
            s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        }
        let append = json!({"source": src.0, "append": true});
        s.execute("appearance.copyFrom", &append).unwrap();
        assert_eq!(s.appearance_item(), Some(2));
        s.execute("appearance.copyFrom", &append).unwrap();
        assert_eq!(s.appearance_item(), Some(3));
        if let Some(index) = chosen {
            s.execute("appearance.setActiveItem", &json!({"index": index})).unwrap();
        }
        let row = chosen.or(Some(1));
        if replaced {
            s.preview("object.move", &json!({"dx": 9, "dy": 0})).unwrap();
            assert_eq!(s.appearance_item(), row, "chosen: {chosen:?}");
        }
        s.cancel_interaction().unwrap();
        assert_eq!(node(&s, dst), before);
        assert_eq!(s.appearance_item(), row, "previewed: {previewed}, replaced: {replaced}, chosen: {chosen:?}");
    }
}

/// Canceling a scope that joined an undo group drops the rows appended in it. Rows appended in the open preview before
/// the scope stay, and the active row stays the same row, also when the scope canceled the preview. A row chosen in the
/// scope stays the active one.
#[test]
fn canceling_a_joined_scope_keeps_the_row_an_earlier_append_moved() {
    let cases = [
        (false, "append", 1),
        (true, "append", 2),
        (true, "cancel the preview", 2),
        (true, "cancel the preview, begin another", 2),
        (true, "choose a row", 0),
        (true, "choose a row", 1),
    ];
    for (earlier, step, row) in cases {
        let mut s = session();
        let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", Some(5.0))], &[]);
        let dst = type_with_rows(&mut s, 10.0, "#000000", &[("#777777", Some(9.0))], &[("#0000ff", None)]);
        let append = json!({"source": src.0, "append": true});
        s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        s.begin_undo_group();
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        s.begin_interaction("Move").unwrap();
        if earlier {
            s.execute("appearance.copyFrom", &append).unwrap();
        }
        let before = node(&s, dst);
        let scope = s.begin_undo_scope().unwrap();
        if step == "choose a row" {
            s.execute("appearance.setActiveItem", &json!({"index": row})).unwrap();
        }
        s.execute("appearance.copyFrom", &append).unwrap();
        assert_ne!(node(&s, dst), before, "earlier append: {earlier}, {step}");
        if step.starts_with("cancel the preview") {
            s.cancel_interaction().unwrap();
            assert_eq!(s.appearance_item(), Some(1));
        }
        if step.ends_with("begin another") {
            s.begin_interaction("Move").unwrap();
        }
        s.end_undo_scope(scope, true);
        assert_eq!(node(&s, dst), before, "earlier append: {earlier}, {step}");
        assert_eq!(s.appearance_item(), Some(row), "earlier append: {earlier}, {step}");
        s.end_undo_group(false);
    }
}

/// An append with only stroke color picked up leaves out the characters' fill and keeps the strokes' sides, and brings
/// the effect of type without rows.
#[test]
fn an_append_from_type_adds_only_the_picked_kinds_and_its_effects() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", Some(5.0))], &[]);
    let plain = type_with_rows(&mut s, 400.0, "#ff0000", &[], &[]);
    s.execute("effect.apply", &json!({"effect": "distort.roughen", "ids": [plain.0]})).unwrap();
    let dst = type_with_rows(&mut s, 10.0, "#000000", &[], &[]);
    let strokes = json!({"appearance": {"fill": false}});
    s.execute("appearance.copyFrom", &json!({"source": src.0, "append": true, "pickUp": strokes})).unwrap();
    assert_eq!(rows_around(&node(&s, dst)), (vec!["#ffffff".into()], vec![]));
    s.execute("appearance.copyFrom", &json!({"source": plain.0, "append": true, "pickUp": strokes})).unwrap();
    assert_eq!(node(&s, dst).appearance.effects.len(), 1);
}

/// A pick of some attributes from type, and a pick onto a path, take the rows as before: no Characters row goes to a path.
#[test]
fn a_path_takes_the_rows_of_type_without_a_characters_row() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", Some(5.0))], &[]);
    let dst = rect(&mut s, 10.0);
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
    let n = node(&s, dst);
    assert_eq!((fill_hex(&n, None), n.appearance.stroke_width()), ("#ff0000".into(), 5.0));
    assert_eq!(n.appearance.contents_index, None);
    // A group's Contents row does not go to a path either.
    let a = rect(&mut s, 400.0);
    let b = rect(&mut s, 470.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let group = id_of(s.execute("object.group", &json!({})).unwrap());
    let stack = node(&s, src).appearance.clone();
    s.edit("Rows", |d, _| {
        d.node_mut(group).unwrap().appearance = stack;
        Ok(())
    })
    .unwrap();
    s.execute("appearance.copyFrom", &json!({"source": group.0, "ids": [dst.0]})).unwrap();
    let n = node(&s, dst);
    assert_eq!((n.appearance.items.len(), n.appearance.contents_index), (1, None));
}

/// Placed gradients of type land at the same place relative to the type they are copied to.
#[test]
fn a_copied_type_row_places_its_gradient_on_the_new_type() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[("#ffffff", None)], &[]);
    let dst = type_with_rows(&mut s, 10.0, "#000000", &[], &[]);
    let start = |n: &Node| match &n.appearance.fill_at(Some(0)).unwrap().paint {
        Paint::Gradient(g) => g.geom.as_ref().unwrap().start - n.geometric_bounds().unwrap().origin(),
        _ => panic!("not a gradient"),
    };
    s.execute("paint.setFill", &json!({"ids": [src.0], "item": 0, "gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"ids": [src.0], "item": 0, "start": [305, 295], "end": [320, 295]})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
    let (from, to) = (start(&node(&s, src)), start(&node(&s, dst)));
    assert!((from - to).hypot() < 1e-6, "{from:?} and {to:?}");
}

/// Where the gradient on the first characters of type starts, as fractions of the width and height of the text's box.
fn character_gradient_start(n: &Node) -> (f64, f64) {
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let Paint::Gradient(g) = &t.runs[0].style.fill else { panic!("not a gradient") };
    let (start, b) = (g.geom.as_ref().unwrap().start, t.local_bounds());
    ((start.x - b.x0) / b.width(), (start.y - b.y0) / b.height())
}

/// A placed gradient on the characters lands on the box the type has with the copied size and alignment, for a whole copy
/// from type with and without rows, a copy of some attributes, one of the paragraph attributes only and one onto
/// highlighted characters.
#[test]
fn a_copied_character_gradient_is_placed_on_the_resized_type() {
    use vectorcraft_color::{Gradient, GradientGeom, GradientPaint};

    let rows = [("#0000ff", None), ("#ffffff", Some(5.0))];
    let cases = [
        ("whole", &rows[..0], json!({}), false, 72.0),
        ("with rows", &rows[..], json!({}), false, 72.0),
        ("fill only", &rows[..0], json!({"appearance": {"stroke": false}}), false, 72.0),
        ("paragraph", &rows[..0], json!({"character": false}), false, 12.0),
        ("highlighted", &rows[..0], json!({}), true, 72.0),
    ];
    for (case, rows, options, highlighted, size) in cases {
        let mut s = session();
        let src = type_with_rows(&mut s, 500.0, "#ff0000", rows, &[]);
        s.execute("text.setStyle", &json!({"size": 72, "justify": "right"})).unwrap();
        s.edit("Gradient", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(src).unwrap().kind else { panic!("not type") };
            let b = t.local_bounds();
            let at = |x: f64| Point::new(b.x0 + b.width() * x, b.y0 + b.height() * 0.5);
            let mut g = GradientPaint::new(Gradient::default());
            g.geom = Some(GradientGeom { start: at(0.25), end: at(0.75), aspect: 1.0, focal: None });
            t.runs[0].style.fill = Paint::Gradient(Box::new(g));
            Ok(())
        })
        .unwrap();
        let dst = type_with_rows(&mut s, 200.0, "#000000", &[], &[]);
        s.execute("text.setStyle", &json!({"size": 12, "justify": "left"})).unwrap();
        let mut pick = json!({"source": src.0, "pickUp": options});
        if highlighted {
            s.select_tool("type", ViewInfo::default()).unwrap();
            s.set_tool_option("textSelection", &json!({"id": dst.0, "start": 0, "end": 4}));
            s.select_tool("eyedropper", ViewInfo::default()).unwrap();
        } else {
            pick["ids"] = json!([dst.0]);
        }
        s.execute("appearance.copyFrom", &pick).unwrap();
        let NodeKind::Text(t) = &node(&s, dst).kind else { panic!("not type") };
        assert_eq!((t.first_style().size, t.para.justify), (size, Justify::Right), "{case}");
        let (x, y) = character_gradient_start(&node(&s, dst));
        assert!((x - 0.25).abs() < 1e-6 && (y - 0.5).abs() < 1e-6, "{case}: ({x}, {y})");
        let undo = undo_len(&s);
        s.execute("appearance.copyFrom", &pick).unwrap();
        assert_eq!(undo_len(&s), undo, "{case}: the same copy again changes nothing");
    }
}

/// Type without rows gives its object effects to other type, and none to a path, by a whole copy and by an append.
#[test]
fn type_without_rows_gives_its_effects_to_type_only() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[], &[]);
    s.execute("effect.apply", &json!({"effect": "distort.roughen", "ids": [src.0]})).unwrap();
    for append in [false, true] {
        let path = rect(&mut s, 10.0);
        let typed = type_with_rows(&mut s, 10.0, "#000000", &[], &[]);
        s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [path.0, typed.0], "append": append})).unwrap();
        assert!(node(&s, path).appearance.effects.is_empty(), "path, append {append}");
        assert_eq!(node(&s, typed).appearance.effects.len(), 1, "type, append {append}");
    }
}

/// Give object `id` an SVG filter whose user space starts at (290, 280) in the document.
fn add_svg_filter(s: &mut Session, id: NodeId) {
    use vectorcraft_doc::{Appearance, Effect};

    let filter = Effect { id: Appearance::SVG_FILTER.into(), params: json!({"origin": [290.0, 280.0]}), visible: true };
    s.edit("Filter", |d, _| {
        d.node_mut(id).unwrap().appearance.effects.push(filter);
        Ok(())
    })
    .unwrap();
}

/// Where the user space of the SVG filter on `n` starts, from the top left corner of its bounds.
fn svg_filter_start(n: &Node) -> craft_geom::Vec2 {
    let origin = &n.appearance.effects[0].params["origin"];
    Point::new(origin[0].as_f64().unwrap(), origin[1].as_f64().unwrap()) - n.geometric_bounds().unwrap().origin()
}

/// An SVG filter on a Live Paint group is measured from the group's corner, not from that of the face it is picked up with.
#[test]
fn the_svg_filter_of_a_live_paint_group_starts_at_the_same_place_on_the_new_object() {
    let mut s = session();
    // No face of the two crossing squares starts at the group's top left corner, (10, 10).
    let ids = [(10, 40), (40, 10)]
        .map(|(x, y)| id_of(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 50, "height": 50})).unwrap()))
        .map(|id| id.0);
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let group = id_of(s.execute("livePaint.make", &json!({})).unwrap());
    add_svg_filter(&mut s, group);
    let dst = rect(&mut s, 300.0);
    s.execute("appearance.copyFrom", &json!({"source": group.0, "ids": [dst.0]})).unwrap();
    let (from, to) = (svg_filter_start(&node(&s, group)), svg_filter_start(&node(&s, dst)));
    assert!((from - to).hypot() < 1e-6, "{from:?} and {to:?}");
}

/// An SVG filter's user space moves with the effect to the object it is copied to, by a whole copy, an append and a
/// transfer.
#[test]
fn a_copied_svg_filter_starts_at_the_same_place_on_the_new_object() {
    let mut s = session();
    let src = type_with_rows(&mut s, 300.0, "#ff0000", &[], &[]);
    add_svg_filter(&mut s, src);
    let start = svg_filter_start;
    let from = start(&node(&s, src));
    for (command, key, append) in
        [("appearance.copyFrom", "ids", false), ("appearance.copyFrom", "ids", true), ("appearance.transfer", "target", false)]
    {
        let dst = type_with_rows(&mut s, 10.0, "#000000", &[], &[]);
        let mut p = json!({"source": src.0});
        if key == "ids" {
            (p["ids"], p["append"]) = (json!([dst.0]), json!(append));
        } else {
            (p["target"], p["copy"]) = (json!(dst.0), json!(true));
        }
        s.execute(command, &p).unwrap();
        let to = start(&node(&s, dst));
        assert!((from - to).hypot() < 1e-6, "{command}, append {append}: {from:?} and {to:?}");
    }
}

/// A pick onto `ids` writes the topmost rows, whichever row is active. The command takes no `item`.
#[test]
fn a_pick_onto_ids_writes_the_top_fill_whichever_row_is_active() {
    let mut s = session();
    let src = rect(&mut s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let dst = rect(&mut s, 10.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap(); // [Fill, Stroke, Fill]
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("eyedropper.setOptions", &json!({"pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
    let before = node(&s, dst);
    let e = s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0], "item": 1})).unwrap_err().to_string();
    assert!(e.contains("unknown parameter `item`"), "{e}");
    assert_eq!(node(&s, dst), before);
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
    let n = node(&s, dst);
    assert_eq!((fill_hex(&n, Some(0)), fill_hex(&n, Some(2))), ("#00ff00".into(), "#ff0000".into()));
}

/// On a path with two fills, a pick of some attributes writes the active lower fill and keeps the top one; a whole
/// pick replaces the stack whichever row is active.
#[test]
fn a_pick_onto_a_path_writes_its_active_fill_row() {
    let mut s = session();
    let src = rect(&mut s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let dst = rect(&mut s, 10.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap(); // [Fill, Stroke, Fill]
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("eyedropper.setOptions", &json!({"pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let n = node(&s, dst);
    assert_eq!((fill_hex(&n, Some(0)), fill_hex(&n, Some(2))), ("#ff0000".into(), "#00ff00".into()));
    s.execute("eyedropper.setOptions", &json!({"pickUp": true})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    assert_eq!(node(&s, dst).appearance.items, node(&s, src).appearance.items);
}

/// On a path with strokes only, a pick that creates a fill at the bottom still writes the active stroke.
#[test]
fn a_pick_that_creates_a_fill_writes_the_active_stroke_row() {
    let mut s = session();
    let (src, dst) = source_and_target(&mut s);
    s.execute("appearance.addStroke", &json!({})).unwrap(); // [Fill, Stroke, Stroke]
    s.execute("appearance.setActiveItem", &json!({"index": 2})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    s.execute("appearance.removeItem", &json!({"index": 0})).unwrap(); // [Stroke black, Stroke green]
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("eyedropper.setOptions", &json!({"pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let n = node(&s, dst);
    let stroke_hex = |i: usize| n.appearance.stroke_at(Some(i)).unwrap().paint.color().unwrap().to_hex();
    assert_eq!(fill_hex(&n, Some(0)), "#ff0000");
    assert_eq!((stroke_hex(1), stroke_hex(2)), ("#0000ff".into(), "#00ff00".into()));
    // The active row moved up with its stroke, so the same pick again leaves the top stroke as it is.
    assert_eq!(s.appearance_item(), Some(1));
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let n = node(&s, dst);
    assert_eq!(n.appearance.stroke_at(Some(2)).unwrap().paint.color().unwrap().to_hex(), "#00ff00");
}

/// Shift-click samples the color into type's active object fill row and leaves its characters' fill.
#[test]
fn a_sampled_color_goes_to_the_active_fill_row_of_type() {
    let mut s = session();
    let (_, dst) = source_and_type_with_a_fill(&mut s);
    let row = s.appearance_item().unwrap();
    s.execute("appearance.addStroke", &json!({})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ffff00"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": row})).unwrap();
    let before = node(&s, dst);
    click(&mut s, 325.0, 35.0, Mods { shift: true, ..Default::default() });
    let n = node(&s, dst);
    assert_eq!(fill_hex(&n, Some(row)), "#ff0000");
    assert_eq!(character_fill(&n), "#000000");
    assert_eq!(n.appearance.stroke(), before.appearance.stroke());
}

/// Exercise both active-row kinds against stacks whose rows differ from the selection anchor.
fn check_focal_pick_kind(active_fill: bool, active_index: usize, layout: &[(bool, &str)], focal_index: usize) {
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};

    let mut s = session();
    let src = rect(&mut s, 300.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    let anchor = rect(&mut s, 10.0);
    let dst = rect(&mut s, 80.0);
    let row = |fill: bool, hex: &str| {
        let paint = Paint::solid(Color::from_hex(hex).unwrap());
        if fill { AppearanceItem::Fill(FillLayer::new(paint)) } else { AppearanceItem::Stroke(StrokeLayer::new(paint, 2.0)) }
    };
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(anchor).unwrap().appearance.items =
        vec![row(active_fill, "#00ff00"), row(!active_fill, "#000000"), row(active_fill, "#00ffff"), row(!active_fill, "#777777")];
    d.node_mut(dst).unwrap().appearance.items = layout.iter().map(|(fill, hex)| row(*fill == active_fill, hex)).collect();
    s.execute("select.set", &json!({"ids": [anchor.0, dst.0]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": active_index})).unwrap();
    let pick = json!({"source": src.0, "pickUp": {"appearance": {"stroke": {"weight": false}}}});
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);
    // A refused pick must leave all selected stacks and the active row intact.
    let mut invalid = pick.clone();
    invalid["source"] = json!(u64::MAX);
    assert!(s.execute("appearance.copyFrom", &invalid).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.appearance_item(), Some(active_index));
    assert_eq!(undo_len(&s), undo);

    let mut expected = (*node(&s, dst).appearance).clone();
    let source = node(&s, src);
    expected.set_fill_at(active_fill.then_some(focal_index), source.appearance.fill_paint());
    expected.set_stroke_at((!active_fill).then_some(focal_index), source.appearance.stroke_paint());
    s.execute("appearance.copyFrom", &pick).unwrap();
    assert_eq!(*node(&s, dst).appearance, expected, "active fill: {active_fill}, layout: {layout:?}");
    let mut anchor_expected = (*before.node(anchor).unwrap().appearance).clone();
    anchor_expected.set_fill_at(active_fill.then_some(active_index), source.appearance.fill_paint());
    anchor_expected.set_stroke_at((!active_fill).then_some(active_index), source.appearance.stroke_paint());
    assert_eq!(*node(&s, anchor).appearance, anchor_expected);
    assert_eq!(undo_len(&s), undo + 1);
}

#[test]
fn a_partial_pick_with_an_opposite_kind_at_the_mapped_row_uses_topmost_rows() {
    for fill in [true, false] {
        check_focal_pick_kind(fill, 0, &[(false, "#00ff00"), (true, "#ffff00"), (false, "#777777"), (true, "#ffffff")], 3);
    }
}

#[test]
fn a_partial_pick_keeps_a_same_kind_fallback_or_a_shifted_equal_row() {
    for fill in [true, false] {
        check_focal_pick_kind(fill, 0, &[(true, "#ffff00"), (false, "#00ff00"), (true, "#ffffff"), (false, "#777777")], 0);
        check_focal_pick_kind(fill, 0, &[(false, "#ffff00"), (true, "#00ff00"), (true, "#ffffff"), (false, "#777777")], 1);
    }
}

#[test]
fn a_partial_pick_with_a_missing_mapped_row_uses_topmost_rows() {
    for fill in [true, false] {
        check_focal_pick_kind(fill, 2, &[(true, "#ffff00"), (false, "#00ff00")], 0);
    }
}

/// Default picks honor an active object row on type, including refusal and repeated picks.
#[test]
fn a_default_pick_writes_the_active_type_row_and_preserves_characters() {
    let mut s = session();
    let (src, dst) = source_and_type_with_a_fill(&mut s);
    let row = s.appearance_item().unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let top = node(&s, dst).appearance.items.len() - 1;
    s.execute("appearance.setItem", &json!({"index": top, "color": "#00ff00"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": row})).unwrap();
    let before = node(&s, dst);
    let undo = undo_len(&s);
    assert!(s.execute("appearance.copyFrom", &json!({"source": u64::MAX})).is_err());
    assert_eq!(node(&s, dst), before);
    assert_eq!(s.appearance_item(), Some(row));
    assert_eq!(undo_len(&s), undo);
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    assert_eq!(fill_hex(&node(&s, dst), Some(row)), "#ff0000");
    assert_eq!(character_fill(&node(&s, dst)), character_fill(&before));
    assert_eq!(fill_hex(&node(&s, dst), Some(top)), "#00ff00");
    assert_eq!(node(&s, dst).appearance.contents_at(), before.appearance.contents_at());
    assert_eq!(s.appearance_item(), Some(row));
    assert_eq!(undo_len(&s), undo + 1);
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    assert_eq!(undo_len(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, dst), before);
    assert_eq!(s.appearance_item(), Some(row));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(fill_hex(&node(&s, dst), Some(row)), "#ff0000");
    assert_eq!(character_fill(&node(&s, dst)), character_fill(&before));
}

/// A fill insertion moves the active stroke in both history directions, and subsequent paint edits follow it.
#[test]
fn undo_and_redo_restore_the_active_stroke_after_a_pick_inserts_a_fill() {
    for (redo, preview) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut s = session();
        let (src, dst) = source_and_target(&mut s);
        s.execute("appearance.addStroke", &json!({})).unwrap();
        s.execute("appearance.setItem", &json!({"index": 2, "color": "#00ff00"})).unwrap();
        s.execute("appearance.removeItem", &json!({"index": 0})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        let pick = json!({"source": src.0, "pickUp": {"appearance": {"stroke": {"weight": false}}}});
        let before = node(&s, dst);
        let undo = undo_len(&s);
        assert!(s.execute("appearance.copyFrom", &json!({"source": u64::MAX})).is_err());
        assert_eq!(node(&s, dst), before);
        assert_eq!(s.appearance_item(), Some(0));
        assert_eq!(undo_len(&s), undo);
        if preview {
            s.begin_interaction("Eyedropper").unwrap();
            s.preview("appearance.copyFrom", &pick).unwrap();
            assert_eq!(s.appearance_item(), Some(1));
            assert!(s.preview("appearance.copyFrom", &json!({"source": u64::MAX})).is_err());
            assert_eq!(node(&s, dst), before);
            assert_eq!(s.appearance_item(), Some(0));
            s.preview("appearance.copyFrom", &pick).unwrap();
            s.cancel_interaction().unwrap();
            assert_eq!(node(&s, dst), before);
            assert_eq!(s.appearance_item(), Some(0));
            assert_eq!(undo_len(&s), undo);
            s.begin_interaction("Eyedropper").unwrap();
            s.preview("appearance.copyFrom", &pick).unwrap();
            s.commit_interaction().unwrap();
        } else {
            s.execute("appearance.copyFrom", &pick).unwrap();
        }
        let after = node(&s, dst);
        assert_eq!(s.appearance_item(), Some(1));
        s.execute("appearance.copyFrom", &pick).unwrap();
        assert_eq!(undo_len(&s), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, dst), before);
        assert_eq!(s.appearance_item(), Some(0));
        if redo {
            // Changing the panel row without editing must not change which row Redo restores.
            s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(node(&s, dst), after);
            assert_eq!(s.appearance_item(), Some(1));
        }
        let at = usize::from(redo);
        s.execute("paint.setStroke", &json!({"color": "#ffff00"})).unwrap();
        let n = node(&s, dst);
        assert_eq!(n.appearance.stroke_at(Some(at)).unwrap().paint.color().unwrap().to_hex(), "#ffff00");
        assert_eq!(n.appearance.stroke_at(Some(at + 1)).unwrap().paint.color().unwrap().to_hex(), "#00ff00");
    }
}

/// An active object stroke follows the same default-pick rule as an active fill.
#[test]
fn a_default_pick_writes_the_active_type_stroke_and_preserves_character_stroke() {
    let mut s = session();
    let (src, dst) = source_and_type_with_a_fill(&mut s);
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ffff00"})).unwrap();
    s.execute("appearance.addStroke", &json!({})).unwrap();
    let at = node(&s, dst).appearance.items.len() - 1;
    s.execute("appearance.setActiveItem", &json!({"index": at})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let n = node(&s, dst);
    assert!(n.appearance.stroke_at(Some(at)).unwrap().paint.is_none());
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    assert_eq!(t.runs[0].style.stroke.color().unwrap().to_hex(), "#ffff00");
    assert_eq!(character_fill(&n), "#000000");
    // Explicit targets keep the whole-stack rule, even while an object paint row is active.
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
    assert_eq!(character_fill(&node(&s, dst)), "none");
    assert_eq!(node(&s, dst).appearance.items, node(&s, src).appearance.items);
}

/// Removing the active row and restoring a stack with no active row use the same history state.
#[test]
fn appearance_history_restores_removed_rows_and_an_inactive_panel() {
    let mut s = session();
    let (_, dst) = source_and_type_with_a_fill(&mut s);
    let at = s.appearance_item().unwrap();
    let before = node(&s, dst);
    s.execute("appearance.removeItem", &json!({"index": at})).unwrap();
    assert_eq!(s.appearance_item(), None);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, dst), before);
    assert_eq!(s.appearance_item(), Some(at));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), None);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.begin_undo_group();
    s.execute("appearance.addFill", &json!({})).unwrap();
    s.execute("appearance.setItem", &json!({"index": at, "color": "#ffff00"})).unwrap();
    s.end_undo_group(false);
    s.execute("appearance.setActiveItem", &json!({"index": at})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), None);
    assert_eq!(node(&s, dst), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), Some(at));
    assert_eq!(fill_hex(&node(&s, dst), Some(at)), "#ffff00");
    s.execute("edit.clearHistory", &json!({})).unwrap();
    assert!(s.execute("edit.undo", &json!({})).is_err());
    assert!(s.execute("edit.redo", &json!({})).is_err());
    assert_eq!(s.appearance_item(), Some(at));
    assert_eq!(fill_hex(&node(&s, dst), Some(at)), "#ffff00");
}

/// An unchanged preview still records the row that a later edit in its group can move.
#[test]
fn appearance_history_keeps_the_row_before_a_grouped_preview_and_pick() {
    for cancel in [false, true] {
        let mut s = session();
        let (src, dst) = source_and_target(&mut s);
        s.execute("appearance.addStroke", &json!({})).unwrap();
        s.execute("appearance.setItem", &json!({"index": 2, "color": "#00ff00"})).unwrap();
        s.execute("appearance.removeItem", &json!({"index": 0})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        let before = node(&s, dst);
        let undo = undo_len(&s);
        s.begin_undo_group();
        s.begin_interaction("Move").unwrap();
        s.preview("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
        s.commit_interaction().unwrap();
        assert_eq!(s.appearance_item(), Some(0));
        s.execute("appearance.copyFrom", &json!({"source": src.0, "pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
        let after = node(&s, dst);
        assert_eq!(s.appearance_item(), Some(1));
        s.end_undo_group(cancel);
        if cancel {
            assert_eq!(node(&s, dst), before);
            assert_eq!(s.appearance_item(), Some(0));
            assert_eq!(undo_len(&s), undo);
        } else {
            assert_eq!(undo_len(&s), undo + 1);
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(node(&s, dst), before);
            assert_eq!(s.appearance_item(), Some(0));
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(node(&s, dst), after);
            assert_eq!(s.appearance_item(), Some(1));
        }
    }
}

fn row_history_fixture() -> (Session, NodeId, NodeId, Value) {
    let mut s = session();
    let (src, dst) = source_and_target(&mut s);
    s.execute("appearance.addStroke", &json!({})).unwrap();
    s.execute("appearance.setItem", &json!({"index": 2, "color": "#00ff00"})).unwrap();
    s.execute("appearance.removeItem", &json!({"index": 0})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    let pick = json!({"source": src.0, "pickUp": {"appearance": {"stroke": {"weight": false}}}});
    (s, src, dst, pick)
}

/// Commands that only clear the panel must not attach row restoration to an earlier paint edit.
#[test]
fn row_history_noop_commands_leave_the_previous_step_alone() {
    for command in ["appearance.reduceToBasic", "appearance.clear", "appearance.transfer"] {
        let mut s = session();
        let dst = rect(&mut s, 10.0);
        if command == "appearance.clear" {
            s.execute(command, &json!({})).unwrap();
        }
        let source = rect(&mut s, 200.0);
        s.execute("appearance.transfer", &json!({"source": dst.0, "target": source.0, "copy": true})).unwrap();
        s.execute("select.set", &json!({"ids": [dst.0]})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        s.execute("object.move", &json!({"dx": 2, "dy": 0})).unwrap();
        let before = node(&s, dst);
        let undo = undo_len(&s);
        if command == "appearance.transfer" {
            s.execute(command, &json!({"source": source.0, "target": dst.0, "copy": true})).unwrap();
        } else {
            s.execute(command, &json!({})).unwrap();
        }
        assert_eq!(node(&s, dst), before);
        assert_eq!(undo_len(&s), undo);
        assert_eq!(s.appearance_item(), None);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), None);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), None);
    }
}

/// Explicit whole copies invalidate replaced rows; partial copies and refusals keep them.
#[test]
fn row_history_explicit_type_stack_replacement_clears_and_restores_the_row() {
    let mut s = session();
    let (src, dst) = source_and_type_with_a_fill(&mut s);
    s.execute("select.set", &json!({"ids": [src.0]})).unwrap();
    s.execute("appearance.addStroke", &json!({})).unwrap();
    s.execute("appearance.addStroke", &json!({})).unwrap();
    s.execute("appearance.moveItem", &json!({"from": 1, "to": 0})).unwrap();
    s.execute("select.set", &json!({"ids": [dst.0]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    let before = node(&s, dst);
    assert!(s.execute("appearance.copyFrom", &json!({"source": u64::MAX, "ids": [dst.0]})).is_err());
    assert_eq!(s.appearance_item(), Some(0));
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0], "pickUp": {"appearance": {"stroke": {"weight": false}}}})).unwrap();
    assert_eq!(s.appearance_item(), Some(0));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
    assert_eq!(s.appearance_item(), None);
    let after = node(&s, dst);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), Some(0));
    assert_eq!(node(&s, dst), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), None);
    assert_eq!(node(&s, dst), after);
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    let undo = undo_len(&s);
    s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
    assert_eq!(s.appearance_item(), Some(0));
    assert_eq!(undo_len(&s), undo);
}

/// Undo and redo bring a restored row's paint well forward, while ordinary edits leave it alone.
#[test]
fn row_history_restoration_brings_the_matching_paint_well_forward() {
    let (mut s, _, _, pick) = row_history_fixture();
    s.execute("appearance.copyFrom", &pick).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    assert!(s.fill_active);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), Some(0));
    assert!(!s.fill_active);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), Some(0));
    assert!(s.fill_active);
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.fill_active);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(!s.fill_active);
    assert!(s.execute("appearance.setActiveItem", &json!({"index": 999})).is_err());
    assert!(!s.fill_active);
    let (mut s, _, _, pick) = row_history_fixture();
    s.begin_undo_group();
    s.execute("appearance.copyFrom", &pick).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.end_undo_group(true);
    assert_eq!(s.appearance_item(), Some(0));
    assert!(!s.fill_active);
}

/// Batch commits save both active and explicitly inactive baselines, including a grouped first edit.
#[test]
fn row_history_batch_commits_keep_the_initial_row() {
    for active in [false, true] {
        for grouped in [false, true] {
            let (mut s, _, dst, pick) = row_history_fixture();
            if !active {
                s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
            }
            let before = node(&s, dst);
            if grouped {
                s.begin_undo_group();
                s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
            }
            let undo = undo_len(&s);
            assert!(s.execute("command.batch", &json!({"commands": [{"command": "appearance.copyFrom", "params": {"source": u64::MAX}}]})).is_err());
            assert_eq!(undo_len(&s), undo);
            s.execute("command.batch", &json!({"commands": [{"command": "appearance.copyFrom", "params": pick}]})).unwrap();
            s.end_undo_group(false);
            s.execute("appearance.setActiveItem", &json!({"index": 2})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(node(&s, dst), before);
            assert_eq!(s.appearance_item(), active.then_some(0));
        }
    }
}

/// A panel reselection cancels automatic preview restoration, but cannot discard the undo baseline.
#[test]
fn row_history_preview_reselection_keeps_the_undo_baseline() {
    for cancel in [false, true] {
        let (mut s, _, dst, pick) = row_history_fixture();
        let before = node(&s, dst);
        s.begin_interaction("Eyedropper").unwrap();
        s.preview("appearance.copyFrom", &pick).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        if cancel {
            s.cancel_interaction().unwrap();
            assert_eq!(s.appearance_item(), Some(1));
        } else {
            s.commit_interaction().unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.appearance_item(), Some(0));
        }
        assert_eq!(node(&s, dst), before);
    }
}

/// Scope rollback uses its start row, even if the first edit captured a later panel selection.
#[test]
fn row_history_scope_uses_its_start_row() {
    for joined in [false, true] {
        let (mut s, _, dst, pick) = row_history_fixture();
        if joined {
            s.begin_undo_group();
        }
        let before = node(&s, dst);
        let scope = s.begin_undo_scope().unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        s.execute("appearance.copyFrom", &pick).unwrap();
        s.end_undo_scope(scope, true);
        assert_eq!(node(&s, dst), before);
        assert_eq!(s.appearance_item(), Some(0));
        s.end_undo_group(false);
    }
}

/// Canceling a joined scope restores the enclosing step's metadata, including an earlier remap.
#[test]
fn row_history_joined_scope_keeps_only_the_enclosing_edits() {
    for earlier_remap in [false, true] {
        let (mut s, _, dst, pick) = row_history_fixture();
        s.begin_undo_group();
        if earlier_remap {
            s.execute("appearance.copyFrom", &pick).unwrap();
        } else {
            s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
        }
        let before = node(&s, dst);
        let scope = s.begin_undo_scope().unwrap();
        s.execute("appearance.addFill", &json!({})).unwrap();
        s.end_undo_scope(scope, true);
        assert_eq!(node(&s, dst), before);
        s.end_undo_group(false);
        s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), Some(if earlier_remap { 0 } else { 1 }));
    }
}

/// Outside dialog commands edit the baseline's row; no-op and failed commands restore the shown preview.
#[test]
fn row_history_dialog_outside_commands_use_the_matching_document_row() {
    for mode in 0..4 {
        let (mut s, _, dst, pick) = row_history_fixture();
        s.begin_interaction("Eyedropper").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
        s.preview("appearance.copyFrom", &pick).unwrap();
        assert_eq!(s.appearance_item(), Some(1));
        match mode {
            0 => {
                s.execute("paint.setStroke", &json!({"color": "#ffff00"})).unwrap();
            }
            1 => {
                s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
            }
            2 => {
                assert!(s.execute("paint.setStroke", &json!({"color": "invalid"})).is_err());
            }
            _ => {
                s.execute("paint.toggleActive", &json!({"fill": true})).unwrap();
                assert!(s.fill_active);
            }
        }
        if mode > 0 {
            assert_eq!(s.appearance_item(), Some(1));
        }
        s.cancel_interaction().unwrap();
        if mode == 3 {
            assert!(s.fill_active);
        }
        let n = node(&s, dst);
        assert_eq!(n.appearance.items.len(), 2);
        assert_eq!(n.appearance.stroke_at(Some(1)).unwrap().paint.color().unwrap().to_hex(), "#00ff00");
        if mode == 0 {
            assert_eq!(n.appearance.stroke_at(Some(0)).unwrap().paint.color().unwrap().to_hex(), "#ffff00");
            assert_eq!(s.appearance_item(), Some(0));
        }
    }
}

/// Replacing an equal-length stack saves an inactive baseline; appends and other targets keep the row.
#[test]
fn row_history_replacements_record_inactive_rows_and_respect_other_targets() {
    for active in [false, true] {
        let mut s = session();
        let (src, dst) = source_and_type_with_a_fill(&mut s);
        s.execute("select.set", &json!({"ids": [src.0]})).unwrap();
        s.execute("appearance.removeItem", &json!({"index": 1})).unwrap();
        s.execute("select.set", &json!({"ids": [dst.0]})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": if active { json!(0) } else { Value::Null }})).unwrap();
        let original = node(&s, dst);
        s.execute("appearance.copyFrom", &json!({"source": dst.0, "ids": [src.0]})).unwrap();
        assert_eq!(s.appearance_item(), active.then_some(0));
        s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0], "append": true})).unwrap();
        assert_eq!(s.appearance_item(), active.then_some(0));
        s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), active.then_some(0));
        // Change the source paint so the explicit copy replaces a one-fill stack with a different one.
        s.execute("paint.setFill", &json!({"ids": [src.0], "color": "#ffff00"})).unwrap();
        s.execute("appearance.copyFrom", &json!({"source": src.0, "ids": [dst.0]})).unwrap();
        assert_eq!(s.appearance_item(), None);
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        s.execute("paint.toggleActive", &json!({"fill": false})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), active.then_some(0));
        assert_eq!(s.fill_active, active);
        assert_eq!(node(&s, dst), original);
    }
}

/// An earlier remap in a group does not turn a later ordinary or refused scope edit into a row edit.
#[test]
fn row_history_joined_scope_without_row_edits_keeps_panel_actions() {
    for failed in [false, true] {
        let (mut s, _, dst, pick) = row_history_fixture();
        s.begin_undo_group();
        s.execute("appearance.copyFrom", &pick).unwrap();
        let before = node(&s, dst);
        let scope = s.begin_undo_scope().unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 2})).unwrap();
        if failed {
            assert!(s.execute("appearance.copyFrom", &json!({"source": u64::MAX})).is_err());
        } else {
            s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
        }
        s.end_undo_scope(scope, true);
        assert_eq!(node(&s, dst), before);
        assert_eq!(s.appearance_item(), Some(2));
        s.end_undo_group(false);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), Some(0));
    }
}

/// Ordinary previews do not remap rows, so outside commands honor a later panel selection.
#[test]
fn row_history_outside_commands_keep_manual_rows_during_ordinary_previews() {
    for failed in [false, true] {
        let (mut s, _, dst, _) = row_history_fixture();
        s.begin_interaction("Move").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
        s.preview("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        if failed {
            assert!(s.execute("paint.setStroke", &json!({"color": "invalid"})).is_err());
        } else {
            s.execute("paint.setStroke", &json!({"color": "#ffff00"})).unwrap();
        }
        assert_eq!(s.appearance_item(), Some(1));
        s.cancel_interaction().unwrap();
        assert_eq!(s.appearance_item(), Some(1));
        let n = node(&s, dst);
        assert_eq!(n.appearance.stroke_at(Some(0)).unwrap().paint.color().unwrap().to_hex(), "#000000");
        assert_eq!(n.appearance.stroke_at(Some(1)).unwrap().paint.color().unwrap().to_hex(), if failed { "#00ff00" } else { "#ffff00" });
        let (mut s, _, _, _) = row_history_fixture();
        s.begin_interaction("Move").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
        s.preview("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
        if failed {
            assert!(s.execute("paint.toggleActive", &json!({"fill": "invalid"})).is_err());
        } else {
            s.execute("paint.toggleActive", &json!({"fill": true})).unwrap();
        }
        assert_eq!(s.fill_active, !failed);
        s.cancel_interaction().unwrap();
        assert_eq!(s.fill_active, !failed);
    }
}

/// A mixed-target edit records row history only when the selected object's own stack changed.
#[test]
fn row_history_unchanged_targets_keep_later_panel_choices() {
    for command in ["appearance.removeItem", "appearance.clear", "appearance.reduceToBasic"] {
        let mut s = session();
        let a = rect(&mut s, 10.0);
        if command == "appearance.clear" {
            s.execute(command, &json!({})).unwrap();
        }
        let b = rect(&mut s, 100.0);
        s.execute("appearance.addFill", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        let before = node(&s, a);
        let undo = undo_len(&s);
        let mut params = json!({"ids": [a.0, b.0]});
        if command == "appearance.removeItem" {
            params["index"] = json!(2);
        }
        s.execute(command, &params).unwrap();
        assert_eq!(node(&s, a), before);
        assert_eq!(undo_len(&s), undo + 1);
        s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), Some(1), "{command}: A had no stack edit to undo");
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), Some(1));
        assert!(s.execute(command, &json!({"ids": [a.0, b.0], "index": "invalid", "target": "invalid"})).is_err());
        assert_eq!(s.appearance_item(), Some(1));
    }
}

/// Mixed-target edits preserve an unchanged active row through history and scope cancellation.
#[test]
fn row_history_mixed_targets_preserve_the_unchanged_row() {
    for command in ["appearance.removeItem", "appearance.clear", "appearance.reduceToBasic"] {
        for cancel in [false, true] {
            let mut s = session();
            let a = rect(&mut s, 10.0);
            if command == "appearance.clear" {
                s.execute(command, &json!({})).unwrap();
            }
            let b = rect(&mut s, 100.0);
            s.execute("appearance.addFill", &json!({})).unwrap();
            s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
            let before_a = node(&s, a);
            let before_b = node(&s, b);
            let scope = cancel.then(|| s.begin_undo_scope().unwrap());
            let mut params = json!({"ids": [a.0, b.0]});
            if command == "appearance.removeItem" {
                params["index"] = json!(2);
            }
            s.execute(command, &params).unwrap();
            let after_b = node(&s, b);
            assert_eq!(node(&s, a), before_a);
            assert_ne!(after_b, before_b);
            assert_eq!(s.appearance_item(), Some(0), "{command}: unchanged A keeps its row");
            if let Some(scope) = scope {
                s.end_undo_scope(scope, true);
            } else {
                s.execute("edit.undo", &json!({})).unwrap();
            }
            assert_eq!(node(&s, a), before_a);
            assert_eq!(node(&s, b), before_b);
            assert_eq!(s.appearance_item(), Some(0));
            if !cancel {
                s.execute("edit.redo", &json!({})).unwrap();
                assert_eq!(node(&s, b), after_b);
                assert_eq!(s.appearance_item(), Some(0));
            }
        }
    }
}

/// Canceling a mixed Clear restores the other target without losing the unchanged row.
#[test]
fn row_history_mixed_clear_cancellation_keeps_the_unchanged_row() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    s.execute("appearance.clear", &json!({})).unwrap();
    let b = rect(&mut s, 100.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    let before = node(&s, b);
    let scope = s.begin_undo_scope().unwrap();
    s.execute("appearance.clear", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_ne!(node(&s, b), before);
    s.end_undo_scope(scope, true);
    assert_eq!(node(&s, b), before);
    assert_eq!(s.appearance_item(), Some(0));
}

/// Copies preserve the source's row; moves clear it and restore it with Undo.
#[test]
fn row_history_transfer_only_remaps_the_objects_it_writes() {
    for copy in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 10.0);
        s.execute("appearance.addFill", &json!({})).unwrap();
        let b = rect(&mut s, 100.0);
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        let before = node(&s, a);
        let params = json!({"source": a.0, "target": b.0, "copy": copy});
        let mut refused = params.clone();
        refused["target"] = json!(a.0);
        assert!(s.execute("appearance.transfer", &refused).is_err());
        assert_eq!(s.appearance_item(), Some(0));
        s.execute("appearance.transfer", &params).unwrap();
        assert_eq!(s.appearance_item(), copy.then_some(0));
        if copy {
            assert_eq!(node(&s, a), before);
            s.execute("appearance.setActiveItem", &json!({"index": 2})).unwrap();
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, a), before);
        assert_eq!(s.appearance_item(), Some(if copy { 2 } else { 0 }));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.appearance_item(), copy.then_some(2));
    }
}

/// Explicit inactive row snapshots take precedence over marks retained on a lower gradient row.
#[test]
fn row_history_gradient_marks_do_not_reactivate_an_explicitly_inactive_row() {
    for grouped in [false, true] {
        let mut s = session();
        let source = rect(&mut s, 300.0);
        s.execute("appearance.addFill", &json!({})).unwrap();
        s.execute("paint.editGradient", &json!({"item": 0})).unwrap();
        s.execute("appearance.setItem", &json!({"index": 2, "color": "#ff0000"})).unwrap();
        let target = rect(&mut s, 10.0);
        s.execute("appearance.addFill", &json!({})).unwrap();
        s.execute("paint.editGradient", &json!({"item": 0})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
        s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
        let before = node(&s, target);
        if grouped {
            s.begin_undo_group();
        }
        assert!(s.execute("appearance.copyFrom", &json!({"source": u64::MAX})).is_err());
        assert_eq!(s.appearance_item(), None);
        s.execute("appearance.copyFrom", &json!({"source": source.0})).unwrap();
        if grouped {
            s.end_undo_group(true);
        } else {
            s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
            s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
        }
        assert_eq!(node(&s, target), before);
        assert_eq!(s.appearance_item(), None);
        if !grouped {
            // Save an inactive redo snapshot with a still-stored mark on the lower row as well.
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(s.appearance_item(), None);
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.appearance_item(), None);
        }
        s.execute("paint.setFill", &json!({"color": "#ffff00"})).unwrap();
        assert_eq!(fill_hex(&node(&s, target), None), "#ffff00");
        assert_eq!(node(&s, target).appearance.fill_at(Some(0)), before.appearance.fill_at(Some(0)));
    }
}

/// Canceling a scope restores its start row once, so an inactive start keeps the current proxy.
#[test]
fn row_history_scope_cancellation_restores_only_its_start_row() {
    for joined in [false, true] {
        for start in [None, Some(0), Some(1)] {
            for changed in [false, true] {
                let mut s = session();
                let dst = rect(&mut s, 10.0);
                s.execute("appearance.setActiveItem", &json!({"index": json!(start)})).unwrap();
                if joined {
                    s.begin_undo_group();
                }
                let scope = s.begin_undo_scope().unwrap();
                s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
                let before = node(&s, dst);
                if changed {
                    s.execute("appearance.removeItem", &json!({"index": 0})).unwrap();
                } else {
                    assert!(s.execute("appearance.removeItem", &json!({"index": "invalid"})).is_err());
                }
                s.execute("paint.toggleActive", &json!({"fill": false})).unwrap();
                s.end_undo_scope(scope, true);
                assert_eq!(node(&s, dst), before);
                assert_eq!(s.appearance_item(), if changed { start } else { Some(0) });
                assert_eq!(s.fill_active, changed && start == Some(0), "joined={joined}, start={start:?}, changed={changed}");
                if joined {
                    s.end_undo_group(false);
                }
            }
        }
    }
}

/// A script's single step keeps row remaps, but ordinary and failed runs leave panel choices alone.
#[test]
fn row_history_scripts_restore_only_remapped_rows() {
    for mode in 0..5 {
        let (mut s, _, dst, pick) = row_history_fixture();
        if mode == 4 {
            s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
        }
        let before = node(&s, dst);
        let undo = undo_len(&s);
        let source = match mode {
            0 | 4 => format!("vc.run('appearance.copyFrom', {pick});"),
            1 => "vc.run('object.move', {dx: 1, dy: 0});".into(),
            2 => format!("vc.run('appearance.copyFrom', {pick}); throw new Error('stop');"),
            _ => format!("vc.run('appearance.copyFrom', {pick}); vc.run('edit.undo', {{}}); vc.run('object.move', {{dx: 1, dy: 0}});"),
        };
        let result = s.execute("script.run", &json!({"source": source}));
        if mode == 2 {
            assert!(result.is_err());
            assert_eq!(node(&s, dst), before);
            assert_eq!(s.appearance_item(), Some(0));
            assert_eq!(undo_len(&s), undo);
            continue;
        }
        result.unwrap();
        let after = node(&s, dst);
        assert_ne!(after, before);
        assert_eq!(undo_len(&s), undo + 1);
        assert_eq!(s.appearance_item(), (mode != 4).then_some(usize::from(mode == 0)));
        s.execute("appearance.setActiveItem", &json!({"index": 1})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, dst), before);
        assert_eq!(s.appearance_item(), (mode != 4).then_some(usize::from(mode != 0)));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(node(&s, dst), after);
        assert_eq!(s.appearance_item(), Some(1));
    }
}

/// An object-owned or disabled stroke leaves a zero-width character stroke alone; taking a
/// character stroke still makes it visible, and an invalid pick changes neither paint nor weight.
#[test]
fn a_pick_normalizes_only_the_character_stroke_it_applies() {
    for painted_source in [false, true] {
        for mode in 0..4 {
            let mut s = session();
            let (src, dst) = source_and_type_with_a_fill(&mut s);
            s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
            s.execute("text.setStyle", &json!({"ids": [dst.0], "stroke": "#ffff00", "strokeWidth": 0})).unwrap();
            if mode == 0 || mode == 3 {
                s.execute("appearance.addStroke", &json!({})).unwrap();
            }
            if painted_source {
                s.execute("paint.setStroke", &json!({"ids": [src.0], "color": "#00ff00"})).unwrap();
            }
            let before = node(&s, dst);
            let undo = undo_len(&s);
            let pick = json!({
                "source": if mode == 3 { u64::MAX } else { src.0 },
                "pickUp": {"appearance": {"stroke": if mode == 1 { json!(false) } else { json!({"weight": false}) }}}
            });
            let result = s.execute("appearance.copyFrom", &pick);
            if mode == 3 {
                assert!(result.is_err());
                assert_eq!(node(&s, dst), before);
                assert_eq!(undo_len(&s), undo);
            } else {
                result.unwrap();
            }
            let n = node(&s, dst);
            let NodeKind::Text(t) = &n.kind else { panic!("not type") };
            let NodeKind::Text(b) = &before.kind else { panic!("not type") };
            if mode == 2 && painted_source {
                assert_eq!(t.runs[0].style.stroke.color().unwrap().to_hex(), "#00ff00");
                assert!(t.runs[0].style.stroke_width > b.runs[0].style.stroke_width);
            } else if mode == 2 {
                assert!(t.runs[0].style.stroke.is_none());
            } else {
                assert_eq!(t.runs[0].style.stroke, b.runs[0].style.stroke);
                assert_eq!(t.runs[0].style.stroke_width, b.runs[0].style.stroke_width);
            }
        }
    }
}

/// Character formatting cannot bypass disabled stroke geometry or an object's ownership of it.
#[test]
fn a_pick_of_character_formatting_preserves_disabled_stroke_geometry() {
    for owned in [false, true] {
        let mut s = session();
        let src = id_of(s.execute("text.create", &json!({"x": 300, "y": 300, "text": "Source", "size": 30})).unwrap());
        s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
        s.execute("stroke.set", &json!({"cap": "round", "dash": [4, 2]})).unwrap();
        let dst = id_of(s.execute("text.create", &json!({"x": 10, "y": 300, "text": "Target", "size": 12})).unwrap());
        s.execute("stroke.set", &json!({"cap": "butt", "dash": []})).unwrap();
        if owned {
            s.execute("appearance.addStroke", &json!({})).unwrap();
        }
        let before = node(&s, dst);
        s.execute("appearance.copyFrom", &json!({"source": src.0, "apply": {"appearance": {"stroke": {"cap": false, "dash": false}}}})).unwrap();
        let n = node(&s, dst);
        let NodeKind::Text(t) = &n.kind else { panic!("not type") };
        let NodeKind::Text(b) = &before.kind else { panic!("not type") };
        assert_ne!(t.runs[0].style.size, b.runs[0].style.size, "character formatting was copied");
        assert_eq!(t.runs[0].style.stroke_cap, b.runs[0].style.stroke_cap);
        assert_eq!(t.runs[0].style.stroke_dash, b.runs[0].style.stroke_dash);
        if owned {
            assert_eq!(t.runs[0].style.stroke_layer(), b.runs[0].style.stroke_layer());
        }
    }
}

#[test]
fn review_scope_restores_preview_appearance_row() {
    for joined in [false, true] {
        for explicit in [false, true] {
            let mut s = session();
            let id = rect(&mut s, 10.0);
            s.execute("appearance.addFill", &json!({})).unwrap();
            let row = node(&s, id).appearance.items.iter().position(|item| item.is_fill()).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": row})).unwrap();
            let before = s.appearance_item();
            if joined {
                s.begin_undo_group();
            }
            let scope = s.begin_undo_scope().unwrap();
            s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            s.begin_interaction("Fill").unwrap();
            s.preview("appearance.addFill", &json!({})).unwrap();
            assert_ne!(s.appearance_item(), before, "the preview selects its newly inserted fill");
            if explicit {
                s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
            }
            s.end_undo_scope(scope, true);
            assert_eq!(s.appearance_item(), if explicit { Some(0) } else { before });
            s.cancel_interaction().unwrap();
            if joined {
                s.end_undo_group(false);
            }
        }
    }
}
