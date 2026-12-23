//! #1034: Character sizes and horizontal scales account for the object's affine transform.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind, TextObject};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn create(s: &mut Session, size: f64) -> NodeId {
    NodeId(s.execute("text.create", &json!({"x": 40, "y": 60, "text": "Axis label", "size": size})).unwrap()["id"].as_u64().unwrap())
}

fn text(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

fn em(t: &TextObject, run: usize) -> (f64, f64) {
    let st = &t.runs[run].style;
    let origin = t.xf * Point::ZERO;
    ((t.xf * Point::new(st.size * st.h_scale / 100.0, 0.0) - origin).hypot(), (t.xf * Point::new(0.0, st.size * st.v_scale / 100.0) - origin).hypot())
}

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
}

#[test]
fn scaled_font_size_setter_sets_document_points_and_undoes() {
    let mut s = session();
    let id = create(&mut s, 12.0);
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    s.execute("object.scale", &json!({"sx": 150})).unwrap();
    let before = text(&s, id);
    near(em(&before, 0).1, 36.0);
    s.execute("text.setStyle", &json!({"size": 10})).unwrap();
    let after = text(&s, id);
    near(em(&after, 0).1, 10.0);
    assert_eq!(after.xf, before.xf, "font editing preserves placement and rotation");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(text(&s, id), after);
}

#[test]
fn group_font_size_setter_handles_different_accumulated_scales() {
    let mut s = session();
    let a = create(&mut s, 12.0);
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    let b = create(&mut s, 18.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    near(em(&text(&s, a), 0).1, 48.0);
    near(em(&text(&s, b), 0).1, 36.0);
    s.execute("text.setStyle", &json!({"size": 10})).unwrap();
    near(em(&text(&s, a), 0).1, 10.0);
    near(em(&text(&s, b), 0).1, 10.0);
}

#[test]
fn scaled_range_size_and_keyboard_steps_use_document_points() {
    let mut s = session();
    let id = create(&mut s, 12.0);
    s.execute("object.transform", &json!({"matrix": [2, 0, 0, 2, 0, 0]})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": 4, "size": 10})).unwrap();
    near(em(&text(&s, id), 0).1, 10.0);
    near(em(&text(&s, id), 1).1, 24.0);
    s.prefs.type_size_increment = 2.0;
    s.execute("type.step", &json!({"attribute": "size", "id": id.0, "start": 0, "end": 4})).unwrap();
    near(em(&text(&s, id), 0).1, 12.0);
    near(em(&text(&s, id), 1).1, 24.0);
}

#[test]
fn horizontal_scale_reset_removes_object_stretch_including_groups() {
    for grouped in [false, true] {
        let mut s = session();
        let id = create(&mut s, 12.0);
        if grouped {
            s.execute("object.group", &json!({})).unwrap();
        }
        s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
        let before = text(&s, id);
        s.execute("text.setFormat", &json!({"hScale": 100, "vScale": 100})).unwrap();
        let after = text(&s, id);
        near(em(&after, 0).0, 12.0);
        near(em(&after, 0).1, 12.0);
        assert_eq!(after.xf, before.xf);
    }
}

#[test]
fn rotated_reflected_nonuniform_range_edits_preserve_the_affine() {
    let mut s = session();
    let id = create(&mut s, 12.0);
    // A quarter turn, reflected in the baseline axis: horizontal ×2, vertical ×3.
    s.execute("object.transform", &json!({"matrix": [0, -2, -3, 0, 0, 0]})).unwrap();
    let before = text(&s, id);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "size": 10, "hScale": 100, "vScale": 100})).unwrap();
    let after = text(&s, id);
    near(em(&after, 0).0, 10.0);
    near(em(&after, 0).1, 10.0);
    assert_eq!(after.xf, before.xf);
    // The native document representation retains both the compensation and the affine.
    let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    let reopened = vectorcraft_format::load(&bytes).unwrap();
    let NodeKind::Text(t) = &reopened.node(id).unwrap().kind else { panic!("not text") };
    near(em(t, 0).0, 10.0);
    near(em(t, 0).1, 10.0);
}

#[test]
fn effective_range_query_leaves_raw_runs_available_for_clipboard() {
    let mut s = session();
    let id = create(&mut s, 12.0);
    s.execute("object.scale", &json!({"sx": 300, "sy": 200})).unwrap();
    let query = |s: &mut Session, effective| -> Value {
        s.execute("text.getRange", &json!({"id": id.0, "effective": effective})).unwrap()["runs"][0]["style"].clone()
    };
    let effective = query(&mut s, true);
    assert_eq!(effective["size"], 24.0);
    assert_eq!(effective["h_scale"], 150.0);
    let raw = query(&mut s, false);
    assert_eq!(raw["size"], 12.0);
    assert_eq!(raw["h_scale"], 100.0);
}

/// `text.getRange {effective: true}` gives the strokes, dashes, paint placement and inline raise of
/// scaled type at the size they are drawn at, as it gives the size, and `text.setRangeStyle` takes
/// the stroke back unchanged.
#[test]
fn effective_range_query_reports_strokes_and_paints_as_drawn() {
    use craft_geom::Affine;
    use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Dash, InlineArt, TextRun};

    let gradient = |kind| GradientPaint::new(Gradient::new(kind, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
    let tile = Affine::translate((3.0, 5.0)) * Affine::rotate(0.4);
    let dash = Dash { pattern: vec![4.0, 2.0], offset: 1.0, align_corners: false };
    for (sx, sy) in [(200.0, 200.0), (300.0, 100.0)] {
        let mut s = session();
        let id = create(&mut s, 12.0);
        s.execute("object.scale", &json!({"ids": [id.0], "sx": sx, "sy": sy})).unwrap();
        let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        let style = &mut t.runs[0].style;
        let mut placed = gradient(GradientKind::Linear);
        placed.geom = Some(GradientGeom { start: Point::new(2.0, -8.0), end: Point::new(30.0, -8.0), aspect: 1.0, focal: None });
        (style.fill, style.stroke) = (Paint::Pattern { pattern: "Dots".into(), xf: tile }, Paint::Gradient(Box::new(placed)));
        (style.stroke_width, style.stroke_dash) = (2.0, Some(dash.clone()));
        let mut inline_style = style.clone();
        let mut contour = gradient(GradientKind::Contour);
        contour.contour = Some(ContourGradient { distance: 5.0, direction: ContourDirection::Outward });
        inline_style.fill = Paint::Gradient(Box::new(contour));
        t.runs.push(TextRun::inline(InlineArt { baseline_shift: 1.5, ..InlineArt::new("Star") }, inline_style));
        let stored = text(&s, id).runs;
        let query = |s: &mut Session, params: Value| -> Vec<TextRun> {
            serde_json::from_value(s.execute("text.getRange", &params).unwrap()["runs"].clone()).unwrap()
        };

        let (across, down) = (sx / 100.0, sy / 100.0);
        let mean = f64::sqrt(across * down);
        for params in [json!({"id": id.0, "effective": true}), json!({"id": id.0, "effective": true, "story": true})] {
            let runs = query(&mut s, params);
            assert_eq!(runs.len(), 2);
            for run in &runs {
                near(run.style.size, 12.0 * down);
                near(run.style.stroke_width, 2.0 * mean);
                let shown = run.style.stroke_dash.as_ref().unwrap();
                near(shown.pattern[0], 4.0 * mean);
                near(shown.pattern[1], 2.0 * mean);
                near(shown.offset, mean);
                let Paint::Gradient(g) = &run.style.stroke else { panic!("expected a gradient") };
                let geom = g.geom.as_ref().unwrap();
                near(geom.start.distance(Point::new(2.0 * across, -8.0 * down)), 0.0);
                near(geom.end.distance(Point::new(30.0 * across, -8.0 * down)), 0.0);
            }
            let Paint::Pattern { xf, .. } = &runs[0].style.fill else { panic!("expected a pattern") };
            for (a, b) in xf.as_coeffs().into_iter().zip((Affine::scale_non_uniform(across, down) * tile).as_coeffs()) {
                near(a, b);
            }
            let Paint::Gradient(g) = &runs[1].style.fill else { panic!("expected a gradient") };
            near(g.contour().unwrap().distance, 5.0 * mean);
            near(runs[1].inline.as_ref().unwrap().baseline_shift, 1.5 * down);
        }
        assert_eq!(query(&mut s, json!({"id": id.0})), stored, "without `effective` the runs are as stored");

        let shown = query(&mut s, json!({"id": id.0, "effective": true})).remove(0).style;
        let shown_dash = shown.stroke_dash.unwrap();
        let options = json!({"weight": shown.stroke_width, "dash": shown_dash.pattern, "dashOffset": shown_dash.offset});
        s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeOptions": options})).unwrap();
        for run in &text(&s, id).runs {
            near(run.style.stroke_width, 2.0);
            let kept = run.style.stroke_dash.as_ref().unwrap();
            near(kept.pattern[0], 4.0);
            near(kept.pattern[1], 2.0);
            near(kept.offset, 1.0);
        }
    }
}

/// A stroke read with `effective` and given back is no undo step, also when the scale and its inverse
/// don't give the stored lengths back exactly. A length too large for a number as drawn is an error.
#[test]
fn an_effective_stroke_given_back_is_no_undo_step() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Dash;

    let mut s = session();
    let id = create(&mut s, 12.0);
    s.execute("object.scale", &json!({"ids": [id.0], "sx": 150, "sy": 150})).unwrap();
    let set_dash = |s: &mut Session, length: f64| {
        let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        let style = &mut t.runs[0].style;
        (style.stroke, style.stroke_width) = (Paint::solid(Color::BLACK), 0.1);
        style.stroke_dash = Some(Dash { pattern: vec![length, 0.3], offset: 0.1, align_corners: false });
    };
    set_dash(&mut s, 0.1);
    // Options alone leave the lengths as they are.
    s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeOptions": {"cap": "round"}})).unwrap();
    let stored = text(&s, id).runs;
    assert_eq!(stored[0].style.stroke_width, 0.1);

    let shown = s.execute("text.getRange", &json!({"id": id.0, "effective": true})).unwrap()["runs"][0]["style"].clone();
    let dash = &shown["stroke_dash"];
    let options = json!({"weight": shown["stroke_width"], "dash": dash["pattern"], "dashOffset": dash["offset"]});
    near(shown["stroke_width"].as_f64().unwrap(), 0.15);
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeOptions": options})).unwrap();
    assert_eq!(text(&s, id).runs, stored);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "the stroke it already has is no undo step");

    set_dash(&mut s, f64::MAX);
    assert!(s.execute("text.getRange", &json!({"id": id.0})).is_ok());
    for story in [false, true] {
        assert!(s.execute("text.getRange", &json!({"id": id.0, "effective": true, "story": story})).is_err(), "story: {story}");
    }
}

/// 12 pt type at 110%: the size read with `effective` and given back is no undo step.
#[test]
fn an_effective_size_given_back_is_no_undo_step() {
    use craft_geom::Affine;

    let mut s = session();
    let id = create(&mut s, 12.0);
    let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
    t.xf = Affine::scale(1.1);
    let stored = text(&s, id).runs;
    let shown = s.execute("text.getRange", &json!({"id": id.0, "effective": true})).unwrap()["runs"][0]["style"]["size"].clone();
    near(shown.as_f64().unwrap(), 13.2);
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "size": shown})).unwrap();
    assert_eq!(text(&s, id).runs, stored);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

/// One weight given to type at 150% and to a path shows as one weight, also when the type keeps its
/// stored 0.1 pt, which is drawn at 0.15000000000000002 pt.
#[test]
fn a_weight_given_to_scaled_type_and_a_path_is_not_mixed() {
    use craft_geom::Affine;
    use vectorcraft_color::{Color, Paint};

    let mut s = session();
    let id = create(&mut s, 12.0);
    let path = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
    t.xf = Affine::scale(1.5);
    (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::BLACK), 0.1);
    s.execute("select.set", &json!({"ids": [id.0, path]})).unwrap();
    assert!(s.stroke_mixed().weight, "the path has another weight before the edit");
    s.execute("stroke.set", &json!({"weight": 0.15})).unwrap();
    assert_eq!(text(&s, id).runs[0].style.stroke_width, 0.1);
    assert!(!s.stroke_mixed().weight);
}

/// An edit of 1 pt of a dash offset of 1e15 pt is made, on type at 100% and at 150%: it moves the
/// dashes by its remainder. The offset read with `effective` and given back is no undo step.
#[test]
fn a_large_dash_offset_takes_an_edit_of_one_point() {
    use craft_geom::Affine;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Dash;

    for scale in [1.0, 1.5] {
        let mut s = session();
        let id = create(&mut s, 12.0);
        let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        t.xf = Affine::scale(scale);
        let style = &mut t.runs[0].style;
        style.stroke = Paint::solid(Color::BLACK);
        style.stroke_dash = Some(Dash { pattern: vec![4.0, 2.0], offset: 1e15, align_corners: false });
        s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeOptions": {"cap": "round"}})).unwrap();
        let stored = text(&s, id).runs;

        let shown = s.execute("text.getRange", &json!({"id": id.0, "effective": true})).unwrap()["runs"][0]["style"]["stroke_dash"]["offset"].clone();
        let shown = shown.as_f64().unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeOptions": {"dashOffset": shown}})).unwrap();
        assert_eq!(text(&s, id).runs, stored, "scale {scale}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "scale {scale}: the offset it already has");

        s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeOptions": {"dashOffset": shown + 1.0}})).unwrap();
        let offset = text(&s, id).runs[0].style.stroke_dash.as_ref().unwrap().offset;
        assert_eq!(offset, (shown + 1.0) / scale, "scale {scale}: 1 pt more");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "scale {scale}: the edit is one step");
    }
}

/// `text.setRangeStyle` and `stroke.set` take stroke lengths at the scale `effective` reports them
/// at, also on type so small that the determinant of its transform is 0 as a number. A weight or
/// dash length too large in the type's own units is an error.
#[test]
fn a_stroke_on_very_small_type_is_read_and_set_at_one_scale() {
    use craft_geom::Affine;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Dash;

    for scale in [1e-13, 1e-306] {
        let mut s = session();
        let id = create(&mut s, 12.0);
        let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        t.xf = Affine::scale(scale);
        let style = &mut t.runs[0].style;
        (style.stroke, style.stroke_width) = (Paint::solid(Color::BLACK), 10.0);
        style.stroke_dash = Some(Dash { pattern: vec![4.0, 2.0], offset: 1.0, align_corners: false });
        s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeOptions": {"cap": "round"}})).unwrap();
        let stored = text(&s, id).runs;
        assert_eq!(stored[0].style.stroke_width, 10.0, "scale {scale}: a cap alone keeps the weight");

        let shown = s.execute("text.getRange", &json!({"id": id.0, "effective": true})).unwrap()["runs"][0]["style"].clone();
        assert_eq!(shown["stroke_width"], json!(10.0 * scale));
        let dash = &shown["stroke_dash"];
        let options = json!({"weight": shown["stroke_width"], "dash": dash["pattern"], "dashOffset": dash["offset"]});
        let steps = s.doc().unwrap().history.undo.len();
        s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeOptions": options})).unwrap();
        assert_eq!(text(&s, id).runs, stored, "scale {scale}: text.setRangeStyle");
        let mut p = options;
        p["ids"] = json!([id.0]);
        s.execute("stroke.set", &p).unwrap();
        assert_eq!(text(&s, id).runs, stored, "scale {scale}: stroke.set");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "scale {scale}: the stroke it already has is no undo step");
    }

    for scale in [1e-13, 1e-306] {
        let mut s = session();
        let id = create(&mut s, 12.0);
        let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        t.xf = Affine::scale(scale);
        let before = text(&s, id);
        for (command, p) in [
            ("text.setRangeStyle", json!({"id": id.0, "strokeOptions": {"weight": 1000}})),
            ("text.setStyle", json!({"ids": [id.0], "strokeWidth": 1000})),
            ("stroke.set", json!({"ids": [id.0], "weight": 1000})),
            ("stroke.set", json!({"ids": [id.0], "dash": [3, 1]})),
        ] {
            let error = s.execute(command, &p).unwrap_err();
            assert!(error.to_string().contains("cannot be represented"), "scale {scale}: {command} {p}: {error}");
            assert_eq!(text(&s, id), before, "scale {scale}: {command} {p}");
        }
    }
}

/// With `story`, each frame's runs take that frame's own scale, and one frame with a collapsed
/// transform makes the query an error.
#[test]
fn effective_story_query_uses_the_scale_of_each_frame() {
    use craft_geom::Affine;

    let mut s = session();
    let words = "The quick brown fox jumps over the lazy dog. ".repeat(6);
    let p = json!({"x": 10, "y": 10, "text": words, "size": 12, "area": {"width": 150, "height": 60}});
    let a = NodeId(s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap());
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 300})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let b = NodeId(b);
    let set = |s: &mut Session, id: NodeId, scale: f64| {
        let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        t.xf = Affine::scale(scale);
        for run in &mut t.runs {
            run.style.stroke_width = 2.0;
        }
        t.runs.len()
    };
    let (first, second) = (set(&mut s, a, 1.0), set(&mut s, b, 3.0));
    assert!(!text(&s, a).plain_text().is_empty() && !text(&s, b).plain_text().is_empty(), "the story runs through both frames");
    let query = json!({"id": a.0, "effective": true, "story": true});
    let runs = s.execute("text.getRange", &query).unwrap()["runs"].clone();
    let shown: Vec<_> =
        runs.as_array().unwrap().iter().map(|r| (r["style"]["size"].as_f64().unwrap(), r["style"]["stroke_width"].as_f64().unwrap())).collect();
    assert_eq!(shown, [vec![(12.0, 2.0); first], vec![(36.0, 6.0); second]].concat());

    set(&mut s, b, 0.0);
    assert!(s.execute("text.getRange", &query).is_err());
    assert!(s.execute("text.getRange", &json!({"id": b.0, "effective": true})).is_err());
}

#[test]
fn scaled_point_units_and_small_sizes_are_converted_before_local_storage() {
    let mut s = session();
    let id = create(&mut s, 12.0);
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    s.execute("text.setStyle", &json!({"size": 0.1, "leading": 14})).unwrap();
    let t = text(&s, id);
    near(em(&t, 0).1, 0.1);
    near(t.runs[0].style.leading.unwrap() * 2.0, 14.0);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "size": 12, "baselineShift": 4, "leading": 16})).unwrap();
    let t = text(&s, id);
    near(t.runs[0].style.baseline_shift * 2.0, 4.0);
    near(t.runs[0].style.leading.unwrap() * 2.0, 16.0);
}

#[test]
fn singular_text_size_edit_returns_an_error_and_rolls_back_the_group() {
    let mut s = session();
    let a = create(&mut s, 12.0);
    let b = create(&mut s, 18.0);
    s.execute("object.transform", &json!({"matrix": [0, 0, 0, 0, 0, 0]})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let history = s.doc().unwrap().history.undo.len();
    assert!(s.execute("text.setStyle", &json!({"size": 10})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
    assert!(s.execute("text.setRangeStyle", &json!({"id": b.0, "size": 10})).is_err());
    assert!(s.execute("text.setFormat", &json!({"id": b.0, "hScale": 100})).is_err());
    // Non-dimensional edits remain possible, including on imported collapsed text.
    s.execute("text.setStyle", &json!({"fill": "#123456"})).unwrap();
}

#[test]
fn sheared_text_keeps_its_affine_and_accepts_exact_em_dimensions() {
    let mut s = session();
    let id = create(&mut s, 12.0);
    s.execute("object.transform", &json!({"matrix": [2, 0, 1, 2, 0, 0]})).unwrap();
    let before = text(&s, id);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "size": 10, "hScale": 100})).unwrap();
    let after = text(&s, id);
    near(em(&after, 0).0, 10.0);
    near(em(&after, 0).1, 10.0);
    assert_eq!(after.xf, before.xf);
}

#[test]
fn area_frame_resize_reflows_at_same_size_and_object_scaling_reports_scaled_size() {
    let mut s = session();
    let id = NodeId(
        s.execute("text.create", &json!({"x": 40, "y": 60, "text": "Area label", "size": 12, "area": {"width": 120, "height": 80}})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("object.transform", &json!({"matrix": [2, 0, 0, 2, 0, 0], "typeAreas": true})).unwrap();
    near(em(&text(&s, id), 0).1, 12.0);
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    near(em(&text(&s, id), 0).1, 24.0);
    s.execute("text.setStyle", &json!({"size": 10})).unwrap();
    near(em(&text(&s, id), 0).1, 10.0);
}

#[test]
fn point_based_keyboard_increments_and_format_fields_follow_document_units() {
    let mut s = session();
    let id = create(&mut s, 12.0);
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    s.execute("text.setStyle", &json!({"leading": 14})).unwrap();
    s.execute("text.setFormat", &json!({"baselineShift": 4})).unwrap();
    s.prefs.type_size_increment = 2.0;
    s.prefs.baseline_shift_increment = 3.0;
    s.execute("type.step", &json!({"attribute": "leading"})).unwrap();
    s.execute("type.step", &json!({"attribute": "baselineShift"})).unwrap();
    let t = text(&s, id);
    near(t.runs[0].style.leading.unwrap() * 2.0, 16.0);
    near(t.runs[0].style.baseline_shift * 2.0, 7.0);
}

#[test]
fn tiny_finite_transform_rejects_unsafe_compensation_without_history_changes() {
    let mut s = session();
    let id = create(&mut s, 12.0);
    s.execute("object.transform", &json!({"matrix": [1e-306, 0, 0, 1e-306, 0, 0]})).unwrap();
    let before = text(&s, id);
    let history = s.doc().unwrap().history.undo.len();
    let error = s.execute("text.setStyle", &json!({"size": 160})).unwrap_err();
    assert!(matches!(error, EngineError::BadParams { .. }), "reject before attempting unsafe layout: {error}");
    assert_eq!(text(&s, id), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), history);
}

/// A file whose type holds a size or scale of 0 or less or a negative leading opens with the
/// default size and scale and Auto leading, and a size, leading, baseline shift or scale past
/// `MAX_COORD` opens with `MAX_COORD`, in the layers, in symbols and in character styles. A
/// leading of 0, a size below 0.1 pt and scales below 1% stay as saved.
#[test]
fn a_file_with_type_sizes_out_of_range_opens_with_them_in_range() {
    let mut s = session();
    let p = json!({"x": 40, "y": 60, "size": 20, "text": "Line one\nLine two\nLine three"});
    let id = NodeId(s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap());
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 9, "end": 18, "size": 30})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 18, "end": 28, "size": 40})).unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
    let [zero, huge, kept] = t.runs.as_mut_slice() else { panic!("not three runs") };
    let (z, h, k) = (&mut zero.style, &mut huge.style, &mut kept.style);
    (z.size, z.h_scale, z.v_scale, z.baseline_shift, z.leading) = (0.0, -100.0, 0.0, -f64::MAX, Some(-50.0));
    (h.size, h.h_scale, h.v_scale, h.baseline_shift, h.leading) = (f64::MAX, f64::MAX, f64::MAX, f64::MAX, Some(f64::MAX));
    (k.size, k.h_scale, k.v_scale, k.baseline_shift, k.leading) = (0.001, 0.5, 0.5, 5000.0, Some(0.0));
    let art = d.node(id).unwrap().clone();
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Lines".into(), art: Arc::new(art) });
    let attrs = json!({"size": 0, "h_scale": 1e9, "v_scale": -1, "baseline_shift": -1e9, "leading": -1});
    d.char_styles.push(vectorcraft_doc::TextStyleDef { name: "Broken".into(), attrs: attrs.as_object().unwrap().clone() });
    let attrs = json!({"size": 40, "leading": null});
    d.char_styles.push(vectorcraft_doc::TextStyleDef { name: "Auto".into(), attrs: attrs.as_object().unwrap().clone() });
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&d));
    s.execute("document.open", &json!({"name": "sizes.vectorcraft", "dataBase64": data})).unwrap();
    let dims = |t: &TextObject| {
        t.runs.iter().map(|r| (r.style.size, r.style.h_scale, r.style.v_scale, r.style.baseline_shift, r.style.leading)).collect::<Vec<_>>()
    };
    let max = vectorcraft_doc::MAX_COORD;
    let want = vec![(12.0, 100.0, 100.0, -max, None), (max, max, max, max, Some(max)), (0.001, 0.5, 0.5, 5000.0, Some(0.0))];
    assert_eq!(dims(&text(&s, id)), want);
    let doc = &s.doc().unwrap().doc;
    let NodeKind::Text(art) = &doc.symbols[0].art.kind else { panic!("not text") };
    assert_eq!(dims(art), want);
    let fixed = json!({"size": 12.0, "h_scale": max, "v_scale": 100.0, "baseline_shift": -max, "leading": null});
    assert_eq!(doc.char_styles[0].attrs, *fixed.as_object().unwrap());
    assert_eq!(doc.char_styles[1].attrs, *json!({"size": 40, "leading": null}).as_object().unwrap());
    // With the sizes kept as saved, the type's bounds were infinite.
    let b = doc.bounds_of(&[id], false).unwrap();
    assert!(b.width().is_finite() && b.height().is_finite(), "{b:?}");
}

/// A file whose character styles hold a Tate-chu-yoko Up/Down or Left/Right offset past
/// `MAX_COORD` either way opens with the nearer end, and text that takes the style gets it. An
/// offset within range stays as saved.
#[test]
fn a_file_with_tate_chu_yoko_offsets_out_of_range_in_a_character_style_opens_with_them_in_range() {
    let mut s = session();
    let id = NodeId(s.execute("text.create", &json!({"x": 40, "y": 60, "size": 20, "text": "12"})).unwrap()["id"].as_u64().unwrap());
    let mut d = (*s.doc().unwrap().doc).clone();
    let attrs = json!({"tateChuYoko": true, "tcyUpDown": 1e12, "tcyLeftRight": -1e12});
    d.char_styles.push(vectorcraft_doc::TextStyleDef { name: "Far".into(), attrs: attrs.as_object().unwrap().clone() });
    let attrs = json!({"tcyUpDown": 5000, "tcyLeftRight": -3.5});
    d.char_styles.push(vectorcraft_doc::TextStyleDef { name: "Near".into(), attrs: attrs.as_object().unwrap().clone() });
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&d));
    s.execute("document.open", &json!({"name": "tcy.vectorcraft", "dataBase64": data})).unwrap();
    let max = vectorcraft_doc::MAX_COORD;
    let doc = &s.doc().unwrap().doc;
    let fixed = json!({"tateChuYoko": true, "tcyUpDown": max, "tcyLeftRight": -max});
    assert_eq!(doc.char_styles[0].attrs, *fixed.as_object().unwrap());
    assert_eq!(doc.char_styles[1].attrs, *json!({"tcyUpDown": 5000, "tcyLeftRight": -3.5}).as_object().unwrap());
    s.execute("charStyle.apply", &json!({"name": "Far", "id": id.0})).unwrap();
    let t = text(&s, id);
    assert_eq!(t.runs.iter().map(|r| (r.style.tcy_up_down, r.style.tcy_left_right)).collect::<Vec<_>>(), [(max, -max)]);
}

/// SVG import keeps type sizes outside the Character panel's 0.1 to 1296 pt, and it gives a line
/// aligned differently from the one before it an indent, here past the Paragraph panel's 1296 pt.
/// A native file of the result opens with the same type.
#[test]
fn imported_type_with_sizes_outside_the_panels_range_opens_unchanged() {
    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="3000">
        <text x="10" y="2000" font-size="2000">Big</text>
        <text x="10" y="2400" font-size="0.05">tiny</text>
        <text x="200" y="2600" font-size="12" text-anchor="middle"><tspan x="200" y="2600">One</tspan><tspan x="2900" y="2614.4" text-anchor="start">Two</tspan></text>
    </svg>"#;
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "sizes.svg", "dataBase64": vectorcraft_format::base64_encode(SVG.as_bytes())})).unwrap();
    let texts = |s: &Session| {
        let mut out = vec![];
        s.doc().unwrap().doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                out.push((**t).clone());
            }
        });
        out
    };
    let imported = texts(&s);
    let sizes: Vec<f64> = imported.iter().flat_map(|t| t.runs.iter().map(|r| r.style.size)).collect();
    assert!(sizes.iter().any(|v| *v > 1296.0) && sizes.iter().any(|v| *v < 0.1), "{sizes:?}");
    assert!(imported.iter().flat_map(|t| t.para_styles()).any(|p| p.left_indent > 1296.0), "an indent past the panel's");
    let saved = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap()["dataBase64"].clone();
    s.execute("document.open", &json!({"name": "sizes.vectorcraft", "dataBase64": saved})).unwrap();
    assert_eq!(texts(&s), imported);
}

#[test]
fn scale_text_attributes_bakes_group_scale_and_undoes() {
    let mut s = session();
    let id = create(&mut s, 12.0);
    s.execute("object.group", &json!({})).unwrap();
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    near(em(&text(&s, id), 0).1, 24.0);
    assert_eq!(text(&s, id).runs[0].style.size, 12.0);
    s.execute("type.scaleTextAttributes", &json!({})).unwrap();
    near(em(&text(&s, id), 0).1, 24.0);
    near(text(&s, id).runs[0].style.size, 24.0);
    assert!(text(&s, id).style_scale().is_none_or(|sc| (sc.points - 1.0).abs() <= 1e-9 && (sc.horizontal - 1.0).abs() <= 1e-9));
    s.execute("text.setStyle", &json!({"size": 10})).unwrap();
    near(em(&text(&s, id), 0).1, 10.0);
    s.execute("edit.undo", &json!({})).unwrap();
    near(em(&text(&s, id), 0).1, 24.0);
    near(text(&s, id).runs[0].style.size, 24.0);
    s.execute("edit.undo", &json!({})).unwrap();
    near(text(&s, id).runs[0].style.size, 12.0);
}

#[test]
fn scale_text_attributes_reports_contour_refusals() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let mut s = session();
    let fill = create(&mut s, 12.0);
    let stroke = create(&mut s, 12.0);
    let plain = create(&mut s, 12.0);
    let contour = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Contour,
        vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
    ))));
    for id in [fill, stroke] {
        let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        let style = &mut t.runs[0].style;
        if id == fill {
            style.fill = contour.clone();
        } else {
            style.stroke = contour.clone();
            style.stroke_width = 2.0;
        }
    }
    s.execute("object.scale", &json!({"ids": [fill.0, stroke.0, plain.0], "sx": 200, "sy": 300})).unwrap();
    let before = [text(&s, fill), text(&s, stroke)];
    let error = s.execute("type.scaleTextAttributes", &json!({"ids": [fill.0, stroke.0]})).unwrap_err().to_string();
    assert!(error.contains("character contour"), "{error}");

    let result = s.execute("type.scaleTextAttributes", &json!({"ids": [fill.0, stroke.0, plain.0]})).unwrap();
    assert_eq!(result["changed"], 1);
    assert!(result["warning"].as_str().unwrap().contains("character contour"));
    assert_eq!(result["skipped"][0]["id"], fill.0);
    assert_eq!(result["skipped"][1]["id"], stroke.0);
    assert!(result["skipped"].as_array().unwrap().iter().all(|entry| entry["reason"].as_str().unwrap().contains("character contour")));
    assert_eq!([text(&s, fill), text(&s, stroke)], before);
    assert!(text(&s, plain).runs[0].style.size > 12.0);
}

/// A radial gradient fitted to unevenly scaled type is drawn as an ellipse, and Scale Text
/// Attributes keeps that ellipse.
#[test]
fn scale_text_attributes_keeps_a_fitted_radial_gradient_as_drawn() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let mut s = session();
    let id = create(&mut s, 12.0);
    let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    t.runs[0].style.fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Radial, stops))));
    s.execute("object.scale", &json!({"ids": [id.0], "sx": 300, "sy": 100})).unwrap();
    let drawn = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().proxy_gradient(false, None).unwrap().1;
    let (before, ellipse) = (text(&s, id), drawn(&s));
    near(ellipse.aspect, 1.0 / 3.0);
    s.execute("type.scaleTextAttributes", &json!({"ids": [id.0]})).unwrap();
    let after = drawn(&s);
    assert!(after.start.distance(ellipse.start) < 1e-8 && after.end.distance(ellipse.end) < 1e-8, "{after:?} != {ellipse:?}");
    near(after.aspect, ellipse.aspect);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id), before);

    // Type without measured bounds is measured first: its estimated box is another one.
    assert!((before.estimate_bounds().center().x - before.cached_bounds.unwrap().center().x).abs() > 1e-3);
    let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
    t.cached_bounds = None;
    s.execute("type.scaleTextAttributes", &json!({"ids": [id.0]})).unwrap();
    let after = drawn(&s);
    assert!(after.start.distance(ellipse.start) < 1e-8 && after.end.distance(ellipse.end) < 1e-8, "{after:?} != {ellipse:?}");
    near(after.aspect, ellipse.aspect);
}

/// Scale Text Attributes leaves a fitted gradient fitted on type that draws nothing, also when the
/// type was not measured before the command: text typed into it later is fitted anew.
#[test]
fn scale_text_attributes_leaves_a_gradient_fitted_on_blank_type() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let radial = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Radial, stops))));
    let mut s = session();
    for blank in ["", "   "] {
        let id = create(&mut s, 12.0);
        s.execute("object.scale", &json!({"ids": [id.0], "sx": 300, "sy": 100})).unwrap();
        let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        t.runs[0].text = blank.into();
        t.runs[0].style.fill = radial.clone();
        (t.cached_bounds, t.cached_ink) = (None, None);
        let size = t.runs[0].style.h_scale;
        s.execute("type.scaleTextAttributes", &json!({"ids": [id.0]})).unwrap();
        let style = text(&s, id).runs[0].style.clone();
        near(style.h_scale, 3.0 * size);
        assert_eq!(style.fill, radial, "{blank:?}");
    }
}

/// Scaling type without its strokes keeps the character stroke's weight on the page, and Scale Text
/// Attributes then keeps that weight and the size of the pattern tiles on the characters.
#[test]
fn scale_text_attributes_keeps_character_strokes_and_pattern_tiles() {
    use vectorcraft_color::{Color, Paint};

    for (sx, sy) in [(200, 200), (300, 100)] {
        let mut s = session();
        let id = create(&mut s, 12.0);
        let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        let style = &mut t.runs[0].style;
        style.fill = vectorcraft_doc::pattern::pattern_paint("Dots");
        style.stroke = Paint::solid(Color::BLACK);
        style.stroke_width = 2.0;
        s.execute("object.scale", &json!({"ids": [id.0], "sx": sx, "sy": sy, "strokes": false})).unwrap();
        let tiles = |t: &TextObject| match &t.runs[0].style.fill {
            Paint::Pattern { xf, .. } => (t.xf * *xf).as_coeffs(),
            p => panic!("not a pattern: {p:?}"),
        };
        let before = text(&s, id);
        s.execute("type.scaleTextAttributes", &json!({"ids": [id.0]})).unwrap();
        let after = text(&s, id);
        near(after.runs[0].style.stroke_width, 2.0);
        for (a, b) in tiles(&after).into_iter().zip(tiles(&before)) {
            near(a, b);
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text(&s, id), before);
    }
}

/// A Type tool Copy from scaled type holds point type whose pattern tiles and strokes have the size
/// they are drawn at, with a contour distance that draws.
#[test]
fn copied_type_keeps_the_drawn_size_of_paints_and_strokes_as_art() {
    use crate::cmd::clipboard::Clipboard;
    use vectorcraft_color::{Color, ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    for (sx, sy) in [(200, 200), (300, 100)] {
        let mut s = session();
        let id = create(&mut s, 12.0);
        let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut node.kind else { panic!("expected text") };
        let style = &mut t.runs[0].style;
        style.fill = vectorcraft_doc::pattern::pattern_paint("Dots");
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let mut contour = GradientPaint::new(Gradient::new(GradientKind::Contour, stops));
        contour.contour = Some(ContourGradient { distance: ContourGradient::MAX_DISTANCE, direction: ContourDirection::Inward });
        style.stroke = Paint::Gradient(Box::new(contour));
        style.stroke_width = 2.0;
        s.execute("object.scale", &json!({"ids": [id.0], "sx": sx, "sy": sy, "strokes": false})).unwrap();
        let clip = Clipboard::of_type(s.doc().unwrap(), id, None).unwrap();
        let NodeKind::Text(copied) = &clip.nodes[0].kind else { panic!("expected text") };
        let tiles = |t: &TextObject| match &t.runs[0].style.fill {
            Paint::Pattern { xf, .. } => (t.xf * *xf).as_coeffs(),
            p => panic!("not a pattern: {p:?}"),
        };
        for (a, b) in tiles(copied).into_iter().zip(tiles(&text(&s, id))).take(4) {
            near(a, b);
        }
        near(copied.runs[0].style.stroke_width, 2.0);
        let Paint::Gradient(g) = &copied.runs[0].style.stroke else { panic!("expected a gradient") };
        assert!(g.contour().unwrap().valid());
    }
}

/// Scale Text Attributes bakes a horizontal stretch into the Horizontal Scale: tracked type stays
/// where the stretch drew it, as tracking is measured in the em the Horizontal Scale draws
/// (`vectorcraft_text::spacing_scale`). It used to lose the stretch's share of the tracking.
#[test]
fn scale_text_attributes_keeps_tracked_type_where_it_was() {
    let mut s = session();
    let id = create(&mut s, 20.0);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "tracking": 300})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    let pens = |s: &Session| {
        let t = text(s, id);
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        lay.glyphs.iter().map(|g| t.xf * (g.xf * Point::ZERO)).collect::<Vec<_>>()
    };
    let before = pens(&s);
    s.execute("type.scaleTextAttributes", &json!({})).unwrap();
    near(text(&s, id).runs[0].style.h_scale, 200.0);
    let after = pens(&s);
    assert_eq!(before.len(), after.len());
    for (b, a) in before.iter().zip(&after) {
        assert!((*a - *b).hypot() < 1e-6, "{before:?} {after:?}");
    }
}

/// What Scale Text Attributes must leave as it was: the document-space bounds of an area's frame
/// or a path type's path, each line's text, whether the text overflows, and where each glyph
/// starts on the page.
struct Placed {
    outline: Option<craft_geom::Rect>,
    lines: Vec<(usize, usize)>,
    overflow: bool,
    pens: Vec<Point>,
}

fn placed(s: &Session, id: NodeId) -> Placed {
    let t = text(s, id);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let outline = match &t.kind {
        vectorcraft_doc::TextKind::Area { frame } => Some(frame),
        vectorcraft_doc::TextKind::OnPath { path, .. } => Some(path),
        vectorcraft_doc::TextKind::Point => None,
    };
    Placed {
        outline: outline.and_then(|p| p.transformed(t.xf).bounds()),
        lines: lay.lines.iter().map(|l| (l.start, l.end)).collect(),
        overflow: lay.overflow,
        pens: lay.glyphs.iter().map(|g| t.xf * (g.xf * Point::ZERO)).collect(),
    }
}

fn same_place(before: &Placed, after: &Placed) {
    let (Some(b), Some(a)) = (before.outline, after.outline) else { panic!("no frame or path: {:?} {:?}", before.outline, after.outline) };
    for (x, y) in [(b.x0, a.x0), (b.y0, a.y0), (b.x1, a.x1), (b.y1, a.y1)] {
        assert!((x - y).abs() < 1e-6, "frame {b:?} became {a:?}");
    }
    assert_eq!(after.lines, before.lines, "line breaks");
    assert_eq!(after.overflow, before.overflow, "overflow");
    assert_eq!(before.pens.len(), after.pens.len());
    for (b, a) in before.pens.iter().zip(&after.pens) {
        assert!((*a - *b).hypot() < 1e-6, "{:?} {:?}", before.pens, after.pens);
    }
}

/// #8297: Scale Text Attributes on scaled area type keeps the frame the scale gave it, so the
/// lines break where they did and no text becomes overset. It used to leave the frame at its
/// unscaled size, which then held two lines of the larger type and hid the rest.
#[test]
fn scale_text_attributes_keeps_an_area_frame_and_its_lines() {
    for (sx, sy, size) in [(200, 200, 24.0), (200, 100, 12.0), (50, 50, 6.0)] {
        let mut s = session();
        let id = NodeId(
            s.execute(
                "text.create",
                &json!({"x": 40, "y": 60, "size": 12, "area": {"width": 120, "height": 80}, "text": "Bright river stones mark a gentle path past old trees."}),
            )
            .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        s.execute("object.scale", &json!({"sx": sx, "sy": sy, "origin": [0, 0]})).unwrap();
        let before = placed(&s, id);
        assert!(before.lines.len() >= 3 && !before.overflow, "{sx}x{sy}: {:?}", before.lines);
        s.execute("type.scaleTextAttributes", &json!({})).unwrap();
        near(text(&s, id).runs[0].style.size, size);
        same_place(&before, &placed(&s, id));
        if (sx, sy) == (200, 200) {
            let f = before.outline.unwrap();
            assert_eq!((f.x0.round(), f.y0.round(), f.x1.round(), f.y1.round()), (80.0, 120.0, 320.0, 280.0));
        }
        s.execute("edit.undo", &json!({})).unwrap();
        near(text(&s, id).runs[0].style.size, 12.0);
        same_place(&before, &placed(&s, id));
        s.execute("edit.redo", &json!({})).unwrap();
        same_place(&before, &placed(&s, id));
    }
}

/// Type on a path keeps its path: it used to shrink with the scale removed, so the type ran past
/// its end.
#[test]
fn scale_text_attributes_keeps_a_path_types_path() {
    let mut s = session();
    let pid = s.execute("path.create", &json!({ "d": "M100 300 L300 300" })).unwrap()["id"].as_u64().unwrap();
    let id = NodeId(
        s.execute("text.createInPath", &json!({"path": pid, "mode": "onPath", "text": "Along the way", "size": 12, "at": [100, 300]})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "origin": [0, 0]})).unwrap();
    let before = placed(&s, id);
    assert!(!before.overflow);
    s.execute("type.scaleTextAttributes", &json!({})).unwrap();
    near(text(&s, id).runs[0].style.size, 24.0);
    same_place(&before, &placed(&s, id));
}

/// A non-uniform scale on type on a path: only the uniform part is baked and the stretch stays in
/// the transform, so the brackets, which sit at fractions of the path's length, stay where they
/// were. Baking the stretch into the path would move them: on this path, scaled 3 × 2, the length
/// grows from 200 to 500 and not in proportion, so the same fraction lands elsewhere.
#[test]
fn scale_text_attributes_keeps_path_type_on_a_stretched_path_where_it_was() {
    let mut s = session();
    let pid = s.execute("path.create", &json!({ "d": "M0 0 L100 0 L100 100" })).unwrap()["id"].as_u64().unwrap();
    let id = NodeId(
        s.execute("text.createInPath", &json!({"path": pid, "mode": "onPath", "text": "Corner", "size": 12, "at": [60, 0]})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.scale", &json!({"sx": 300, "sy": 200, "origin": [0, 0]})).unwrap();
    let before = placed(&s, id);
    let brackets = |s: &Session| match text(s, id).kind {
        vectorcraft_doc::TextKind::OnPath { start, end, .. } => (start, end),
        k => panic!("not path type: {k:?}"),
    };
    let before_brackets = brackets(&s);
    s.execute("type.scaleTextAttributes", &json!({})).unwrap();
    near(text(&s, id).runs[0].style.size, 24.0);
    near(text(&s, id).runs[0].style.h_scale, 100.0);
    let left = text(&s, id).style_scale().unwrap();
    near(left.points, 1.0);
    near(left.horizontal, 1.5);
    assert_eq!(brackets(&s), before_brackets);
    same_place(&before, &placed(&s, id));
    // Only the stretch is left: there is nothing more to bake.
    assert!(s.execute("type.scaleTextAttributes", &json!({})).is_err());
}
