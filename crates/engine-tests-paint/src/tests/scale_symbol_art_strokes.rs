//! General › Scale Strokes in Symbol Instances (`scaleSymbolArtStrokes`). With it on and Scale
//! Strokes & Effects on, scaling a symbol instance scales the strokes in its symbol's art for that
//! instance. Off (the default), they keep their weight.

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// A 50 pt square with a 4 pt stroke made the symbol "Frame", and its instance, selected.
fn instance(s: &mut Session) -> NodeId {
    run(s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50}));
    run(s, "stroke.set", json!({"weight": 4}));
    id_of(&run(s, "symbol.new", json!({"name": "Frame"})))
}

/// The stroke weight of the path that Break Link makes of the selected instance.
fn broken_weight(s: &mut Session) -> f64 {
    let id = s.doc().unwrap().selection.objects[0];
    run(s, "symbol.breakLink", json!({}));
    let st = s.doc().unwrap();
    let mut weight = None;
    st.doc.layers[0].walk(&mut |n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            weight = Some(n.appearance.stroke_width());
        }
    });
    assert!(st.doc.node(id).is_none_or(|n| !matches!(n.kind, NodeKind::SymbolInstance { .. })), "the link is broken");
    weight.expect("a path")
}

#[test]
fn off_by_default_the_art_keeps_its_stroke_weight() {
    let mut s = session();
    assert!(!s.prefs.scale_symbol_art_strokes);
    let id = instance(&mut s);
    run(&mut s, "object.scale", json!({"sx": 200, "strokes": true}));
    assert_eq!(node(&s, id).art_stroke_scale(), 1.0);
    assert_eq!(broken_weight(&mut s), 4.0);
}

#[test]
fn with_the_preference_on_a_scale_scales_the_art_strokes_of_that_instance() {
    let mut s = session();
    run(&mut s, "prefs.set", json!({"key": "scaleSymbolArtStrokes", "value": true}));
    let id = instance(&mut s);
    let other = id_of(&run(&mut s, "symbol.place", json!({"name": "Frame", "x": 300, "y": 300})));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let before = node(&s, id).visual_bounds_with(&s.doc().unwrap().doc.symbol_boxes()).unwrap();
    run(&mut s, "object.scale", json!({"sx": 200, "strokes": true}));
    assert_eq!(node(&s, id).art_stroke_scale(), 2.0);
    assert_eq!(node(&s, other).art_stroke_scale(), 1.0, "other instances keep theirs");
    // The square is 100 pt wide now and its 8 pt stroke reaches 4 pt past each side.
    let after = node(&s, id).visual_bounds_with(&s.doc().unwrap().doc.symbol_boxes()).unwrap();
    assert!((before.width() - 54.0).abs() < 1e-6 && (after.width() - 108.0).abs() < 1e-6, "{before:?} {after:?}");
    // Strokes off leaves the scale as it is, and a scale with strokes that undoes it clears it.
    run(&mut s, "object.scale", json!({"sx": 200, "strokes": false}));
    assert_eq!(node(&s, id).art_stroke_scale(), 2.0);
    run(&mut s, "object.scale", json!({"sx": 50, "strokes": true}));
    assert_eq!(node(&s, id).extras().art_stroke_scale, None);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(node(&s, id).art_stroke_scale(), 2.0, "undo puts it back");
    assert_eq!(broken_weight(&mut s), 8.0, "Break Link keeps the weight the instance draws");
}

#[test]
fn an_older_scale_step_keeps_symbol_art_strokes_with_the_preference_on() {
    let mut s = session();
    run(&mut s, "prefs.set", json!({"key": "scaleSymbolArtStrokes", "value": true}));
    let id = instance(&mut s);
    let params = json!({"sx": 200, "strokes": true});
    s.replay("object.scale", &params).unwrap();
    assert_eq!(node(&s, id).art_stroke_scale(), 1.0);
    s.execute("object.scale", &params).unwrap();
    assert_eq!(node(&s, id).art_stroke_scale(), 2.0);
}

#[test]
fn the_param_chooses_for_one_command_and_the_journal_records_it() {
    let mut s = session();
    let id = instance(&mut s);
    run(&mut s, "object.scale", json!({"sx": 300, "strokes": true, "symbolArtStrokes": true}));
    assert_eq!(node(&s, id).art_stroke_scale(), 3.0);
    assert_eq!(s.journal.last().unwrap().1["symbolArtStrokes"], json!(true));
    run(&mut s, "object.transformEach", json!({"scaleH": 50, "scaleV": 50, "strokes": true, "symbolArtStrokes": true}));
    assert!((node(&s, id).art_stroke_scale() - 1.5).abs() < 1e-9);
    for bad in [json!("yes"), json!(1), json!(null)] {
        let doc = serde_json::to_value(&*s.doc().unwrap().doc).unwrap();
        assert!(s.execute("object.scale", &json!({"sx": 200, "strokes": true, "symbolArtStrokes": bad})).is_err(), "{bad}");
        assert!(s.execute("object.transformEach", &json!({"scaleH": 200, "strokes": true, "symbolArtStrokes": bad})).is_err(), "{bad}");
        assert_eq!(serde_json::to_value(&*s.doc().unwrap().doc).unwrap(), doc, "{bad} changes nothing");
    }
}

#[test]
fn set_bounds_with_preview_bounds_fits_the_strokes_that_scale() {
    for art_strokes in [false, true] {
        let mut s = session();
        run(&mut s, "prefs.set", json!({"values": {"usePreviewBounds": true, "scaleSymbolArtStrokes": art_strokes}}));
        let id = instance(&mut s);
        run(&mut s, "object.setBounds", json!({"width": 108, "height": 108, "strokes": true}));
        let d = &s.doc().unwrap().doc;
        let b = d.node(id).unwrap().visual_bounds_with(&d.symbol_boxes()).unwrap();
        assert!((b.width() - 108.0).abs() < 1e-6 && (b.height() - 108.0).abs() < 1e-6, "{art_strokes}: {b:?}");
        let k = d.node(id).unwrap().art_stroke_scale();
        assert_eq!(k > 1.0, art_strokes, "{k}");
    }
}

/// Two squares whose strokes reach 10 pt and 1 pt past them, made one symbol. Which of them sets the
/// right edge changes with the scales, so one margin for the whole instance cannot fit the size. An
/// instance inside a group, and a resize whose strokes keep their weight, are fitted too.
#[test]
fn set_bounds_with_preview_bounds_fits_each_object_of_art_with_scaled_strokes() {
    for (grouped, strokes) in [(false, true), (true, true), (false, false)] {
        let mut s = session();
        run(&mut s, "prefs.set", json!({"values": {"usePreviewBounds": true, "scaleSymbolArtStrokes": true}}));
        let wide = id_of(&run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 10, "height": 10})));
        run(&mut s, "stroke.set", json!({"weight": 20}));
        let thin = id_of(&run(&mut s, "shape.rectangle", json!({"x": 120, "y": 100, "width": 10, "height": 10})));
        run(&mut s, "stroke.set", json!({"weight": 2}));
        run(&mut s, "select.set", json!({"ids": [wide.0, thin.0]}));
        let id = id_of(&run(&mut s, "symbol.new", json!({"name": "Pair"})));
        run(&mut s, "object.scale", json!({"sx": 200, "strokes": true}));
        assert_eq!(node(&s, id).art_stroke_scale(), 2.0);
        if grouped {
            let other = id_of(&run(&mut s, "shape.rectangle", json!({"x": 110, "y": 105, "width": 1, "height": 1})));
            run(&mut s, "select.set", json!({"ids": [id.0, other.0]}));
            run(&mut s, "object.group", json!({}));
        }
        run(&mut s, "object.setBounds", json!({"width": 45, "height": 120, "strokes": strokes}));
        let st = s.doc().unwrap();
        let root = st.doc.node(st.selection.objects[0]).unwrap();
        let b = root.visual_bounds_with(&st.doc.symbol_boxes()).unwrap();
        assert!((b.width() - 45.0).abs() < 1e-6 && (b.height() - 120.0).abs() < 1e-6, "{grouped} {strokes}: {b:?}");
    }
}

/// The first scale of an instance whose art nests the two squares in a symbol of their own, and a
/// resize without strokes when the nested instance already scales them.
#[test]
fn set_bounds_with_preview_bounds_fits_the_objects_of_nested_instances() {
    for scaled in [false, true] {
        let mut s = session();
        run(&mut s, "prefs.set", json!({"values": {"usePreviewBounds": true, "scaleSymbolArtStrokes": true}}));
        let wide = id_of(&run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 10, "height": 10})));
        run(&mut s, "stroke.set", json!({"weight": 20}));
        let thin = id_of(&run(&mut s, "shape.rectangle", json!({"x": 120, "y": 100, "width": 10, "height": 10})));
        run(&mut s, "stroke.set", json!({"weight": 2}));
        run(&mut s, "select.set", json!({"ids": [wide.0, thin.0]}));
        let inner = id_of(&run(&mut s, "symbol.new", json!({"name": "Pair"})));
        let mut size = [22.5, 60.0];
        if scaled {
            run(&mut s, "object.scale", json!({"sx": 200, "strokes": true}));
            size = [45.0, 120.0];
        }
        let dot = id_of(&run(&mut s, "shape.rectangle", json!({"x": 110, "y": 105, "width": 1, "height": 1})));
        run(&mut s, "select.set", json!({"ids": [inner.0, dot.0]}));
        let id = id_of(&run(&mut s, "symbol.new", json!({"name": "Outer"})));
        assert_eq!(node(&s, id).art_stroke_scale(), 1.0);
        run(&mut s, "object.setBounds", json!({"width": size[0], "height": size[1], "strokes": !scaled}));
        let d = &s.doc().unwrap().doc;
        let b = d.node(id).unwrap().visual_bounds_with(&d.symbol_boxes().with_exact_geometry()).unwrap();
        assert!((b.width() - size[0]).abs() < 1e-6 && (b.height() - size[1]).abs() < 1e-6, "{scaled}: {b:?}");
    }
}

/// A size equal to the one the instance has scales nothing, but its entry keeps the choice for a
/// replay on an instance of another size.
#[test]
fn a_set_bounds_that_keeps_the_size_records_the_choice_for_a_replay() {
    let mut s = session();
    run(&mut s, "prefs.set", json!({"values": {"scaleStrokes": true, "scaleSymbolArtStrokes": true}}));
    let id = instance(&mut s);
    run(&mut s, "object.setBounds", json!({"x": 130, "width": 50, "height": 50}));
    assert_eq!(node(&s, id).art_stroke_scale(), 1.0);
    let (cmd, q) = s.journal.last().unwrap().clone();
    assert_eq!((&q["strokes"], &q["symbolArtStrokes"]), (&json!(true), &json!(true)), "{q}");
    run(&mut s, "object.scale", json!({"sx": 50, "strokes": false}));
    run(&mut s, "prefs.set", json!({"values": {"scaleStrokes": false, "scaleSymbolArtStrokes": false}}));
    s.replay(&cmd, &q).unwrap();
    assert!((node(&s, id).art_stroke_scale() - 2.0).abs() < 1e-9);
    // A move names no size, so its entry records no choice.
    run(&mut s, "object.setBounds", json!({"x": 140}));
    assert!(s.journal.last().unwrap().1.get("strokes").is_none());
}

#[test]
fn transform_again_repeats_the_art_stroke_scale() {
    let mut s = session();
    let id = instance(&mut s);
    run(&mut s, "object.scale", json!({"sx": 200, "strokes": true, "symbolArtStrokes": true}));
    run(&mut s, "object.transformAgain", json!({}));
    assert_eq!(node(&s, id).art_stroke_scale(), 4.0, "the preference is off, as the first scale was told");
}

/// A saved Transform Again step without the switch keeps the art strokes' weight, even after a
/// transform that scaled them. One recorded now replays with the choice it ran with.
#[test]
fn an_older_transform_again_step_keeps_symbol_art_strokes() {
    for (cmd, p) in [
        ("object.scale", json!({"sx": 200, "strokes": true, "symbolArtStrokes": true})),
        ("object.transformEach", json!({"scaleH": 200, "scaleV": 200, "strokes": true, "symbolArtStrokes": true})),
    ] {
        let mut s = session();
        let id = instance(&mut s);
        run(&mut s, cmd, p);
        assert_eq!(node(&s, id).art_stroke_scale(), 2.0, "{cmd}");
        run(&mut s, "object.transformAgain", json!({}));
        assert_eq!(node(&s, id).art_stroke_scale(), 4.0, "{cmd}");
        let (again, recorded) = s.journal.last().unwrap().clone();
        assert_eq!(recorded["symbolArtStrokes"], json!(true), "{cmd}");
        run(&mut s, "edit.undo", json!({}));
        s.replay(&again, &recorded).unwrap();
        assert_eq!(node(&s, id).art_stroke_scale(), 4.0, "{cmd}: a step recorded now");
        run(&mut s, "edit.undo", json!({}));
        s.replay(&again, &json!({"strokes": true})).unwrap();
        assert_eq!(node(&s, id).art_stroke_scale(), 2.0, "{cmd}: a step recorded before the switch");
    }
}

#[test]
fn an_arrange_resize_replays_with_the_choice_it_ran_with() {
    let mut s = session();
    run(&mut s, "prefs.set", json!({"values": {"scaleStrokes": true, "scaleSymbolArtStrokes": true}}));
    let id = instance(&mut s);
    run(&mut s, "addon.arrange.size", json!({"width": 108, "height": 108}));
    let scaled = node(&s, id).art_stroke_scale();
    assert!(scaled > 1.0, "{scaled}");
    let (cmd, q) = s.journal.last().unwrap().clone();
    assert_eq!(q["symbolArtStrokes"], json!(true));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "prefs.set", json!({"key": "scaleSymbolArtStrokes", "value": false}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    s.replay(&cmd, &q).unwrap();
    assert_eq!(node(&s, id).art_stroke_scale(), scaled);
}

#[test]
fn arrange_size_rejects_a_non_boolean_art_stroke_switch_without_editing() {
    let mut s = session();
    instance(&mut s);
    let doc = serde_json::to_value(&*s.doc().unwrap().doc).unwrap();
    let err = s.execute("addon.arrange.size", &json!({"width": 108, "scaleStrokes": true, "symbolArtStrokes": "false"})).unwrap_err();
    assert!(err.to_string().contains("`symbolArtStrokes` must be true or false"), "{err}");
    assert_eq!(serde_json::to_value(&*s.doc().unwrap().doc).unwrap(), doc);
}

#[test]
fn a_native_file_and_an_svg_export_keep_the_scaled_strokes() {
    let mut s = session();
    run(&mut s, "prefs.set", json!({"key": "scaleSymbolArtStrokes", "value": true}));
    let id = instance(&mut s);
    run(&mut s, "object.scale", json!({"sx": 200, "strokes": true}));
    let data = run(&mut s, "document.save", json!({}))["dataBase64"].as_str().unwrap().to_string();
    run(&mut s, "document.open", json!({"name": "frame.vectorcraft", "dataBase64": data}));
    assert_eq!(node(&s, id).art_stroke_scale(), 2.0);
    // The SVG draws the instance as its art with the doubled stroke, as Break Link makes it.
    let linked = vectorcraft_svg::export(&s.doc().unwrap().doc, &Default::default());
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    broken_weight(&mut s);
    let broken = vectorcraft_svg::export(&s.doc().unwrap().doc, &Default::default());
    let widths = |svg: &str| {
        svg.match_indices("stroke-width=\"").map(|(i, m)| svg[i + m.len()..].split('"').next().unwrap_or("").to_string()).collect::<Vec<_>>()
    };
    assert_eq!(widths(&linked), widths(&broken), "{linked}\n{broken}");
}

/// A character stroke stretches with the text in its symbol, even when Scale Strokes is off.
/// A click on that stroke beyond the glyph's box selects the instance in Preview.
#[test]
fn a_stretched_symbol_character_stroke_past_its_box_is_selectable() {
    use craft_geom::Point;
    use vectorcraft_doc::hit::{HitOptions, hit_test};

    let mut s = session();
    let text = id_of(&run(&mut s, "text.create", json!({"x": 0, "y": 0, "text": "I", "size": 12})));
    run(&mut s, "text.setStyle", json!({"ids": [text.0], "stroke": "#000000", "strokeWidth": 4, "fill": "#000000"}));
    run(&mut s, "select.set", json!({"ids": [text.0]}));
    run(&mut s, "type.createOutlines", json!({}));
    let glyph = run(&mut s, "document.inspect", json!({}))["selectionBounds"].clone();
    let mid_y = glyph["y"].as_f64().unwrap() + glyph["height"].as_f64().unwrap() / 2.0;
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.set", json!({"ids": [text.0]}));
    let id = id_of(&run(&mut s, "symbol.new", json!({"name": "Stroked type"})));
    let bounds = node(&s, id).geometric_bounds_with(&s.doc().unwrap().doc.symbol_boxes()).unwrap();
    run(
        &mut s,
        "object.transform",
        json!({"ids": [id.0], "matrix": [10, 0, 0, 10, 100.0 - 10.0 * bounds.x1, 50.0 - 10.0 * mid_y], "strokes": false}),
    );
    let doc = &s.doc().unwrap().doc;
    let opt = HitOptions { tol: 0.25, ..HitOptions::default() };
    let at = |x, options| hit_test(doc, Point::new(x, 50.0), options).map(|hit| hit.leaf);
    assert_eq!(at(95.0, opt), Some(id), "in the instance's box");
    assert_eq!(at(105.0, opt), Some(id), "on the visible character stroke past the box");
    assert_eq!(at(130.0, opt), None, "past the stroke");
    assert_eq!(at(105.0, HitOptions { outline: true, ..opt }), None, "Outline view");

    // A nonuniformly placed character stroke becomes a filled outline. Path Only
    // selection still treats the interior of that outline as a stroke.
    run(&mut s, "object.transform", json!({"ids": [id.0], "matrix": [1, 0, 0, 0.6, 0, 20], "strokes": false}));
    let doc = &s.doc().unwrap().doc;
    let only = HitOptions { path_only: true, ..opt };
    assert_eq!(hit_test(doc, Point::new(105.0, 50.0), only).map(|hit| hit.leaf), Some(id), "nonuniform stroke with Path Only");
    assert_eq!(hit_test(doc, Point::new(130.0, 50.0), only).map(|hit| hit.leaf), None, "outside nonuniform stroke");
}

#[test]
fn set_bounds_with_preview_bounds_fits_a_symbol_with_stroked_text() {
    let mut s = session();
    run(&mut s, "prefs.set", json!({"values": {"usePreviewBounds": true, "scaleSymbolArtStrokes": true}}));
    let text = id_of(&run(&mut s, "text.create", json!({"x": 65, "y": 110, "text": "Stroke", "size": 48})));
    run(&mut s, "select.set", json!({"ids": [text.0]}));
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
    run(&mut s, "stroke.set", json!({"weight": 10}));
    let id = id_of(&run(&mut s, "symbol.new", json!({"name": "Type"})));
    run(&mut s, "object.setBounds", json!({"width": 120, "height": 95, "strokes": true}));
    let d = &s.doc().unwrap().doc;
    let bounds = d.node(id).unwrap().visual_bounds_with(&d.symbol_boxes()).unwrap();
    assert!((bounds.width() - 120.0).abs() < 1e-6 && (bounds.height() - 95.0).abs() < 1e-6, "{bounds:?}");
}
