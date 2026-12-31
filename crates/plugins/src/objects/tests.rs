use super::*;
use craft_geom::SubPath;

fn square(x: f64) -> PathData {
    PathData::single(SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 10.0, 0.0), Point::new(x + 10.0, 10.0), Point::new(x, 10.0)], true))
}

/// A document with paths A, B and C (bottom to top) on its layer, plus a locked path and a guide.
fn doc() -> (Document, Vec<NodeId>, NodeId) {
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let mut ids = vec![];
    for (i, name) in ["A", "B", "C"].into_iter().enumerate() {
        let mut n = Node::path(d.alloc_id(), square(i as f64 * 20.0), Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 1.0));
        n.name = Some(name.into());
        ids.push(d.insert(Some(layer), usize::MAX, n).unwrap());
    }
    let mut locked = Node::path(d.alloc_id(), square(80.0), Appearance::default());
    locked.locked = true;
    d.insert(Some(layer), usize::MAX, locked).unwrap();
    let guide = Node::new(d.alloc_id(), NodeKind::Path { path: square(90.0), rule: FillRule::NonZero, live: None, clipping: false, guide: true });
    d.insert(Some(layer), usize::MAX, guide).unwrap();
    (d, ids, layer)
}

fn names(d: &Document, layer: NodeId) -> Vec<String> {
    d.children(Some(layer)).unwrap().iter().map(|n| n.name.clone().unwrap_or_else(|| "?".into())).collect()
}

/// Admits every effect record as it is (the host's checks are the engine's).
fn keep(_: &Document, fx: &[Effect], _: &Node) -> std::result::Result<Vec<Effect>, String> {
    Ok(fx.to_vec())
}

fn decode_json(v: Value) -> Result<Vec<OutObject>> {
    decode(v.to_string().as_bytes())
}

#[test]
fn targets_are_selected_paths_in_paint_order() {
    let (mut d, ids, layer) = doc();
    assert_eq!(filter_targets(&d, &[ids[2], ids[0]]), [ids[0], ids[2]]);
    // A selected layer gives its paths, without the locked one and the guide.
    assert_eq!(filter_targets(&d, &[layer]), ids);
    d.node_mut(ids[1]).unwrap().visible = false;
    assert_eq!(filter_targets(&d, &[layer]), [ids[0], ids[2]]);
}

/// Objects as plug-ins are given them (type, name, fill rule, fills, strokes, bounds); handed back
/// unchanged, they change nothing, swatch links included.
#[test]
fn objects_round_trip_through_the_json_model() {
    let (mut d, ids, _) = doc();
    let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
    g.gradient.stops[0].swatch = Some("White".into());
    d.node_mut(ids[0]).unwrap().appearance.set_stroke(Paint::Gradient(Box::new(g)));
    let input: Value = serde_json::from_slice(&encode_input(&d, &ids)).unwrap();
    let a = &input["objects"][0];
    assert_eq!((a["type"].as_str(), a["name"].as_str(), a["fillRule"].as_str()), (Some("path"), Some("A"), Some("nonzero")));
    assert_eq!(a["fills"][0]["color"], json!({"model": "rgb", "r": 1.0, "g": 0.0, "b": 0.0}));
    assert_eq!(a["strokes"][0]["paint"]["type"], "gradient");
    assert_eq!(a["bounds"], json!([0.0, 0.0, 10.0, 10.0]));
    // Echoed back unchanged, nothing changes (swatch links included).
    let before = d.clone();
    let out = decode(&serde_json::to_vec(&input).unwrap()).unwrap();
    assert_eq!(apply_output(&mut d, &ids, out, None, &keep).unwrap(), ids);
    assert_eq!(d, before);
}

/// A mirrored conic gradient handed back keeps its negative aspect (its sweep stays mirrored),
/// kept within the range the commands keep every aspect to; a radial's is kept positive.
#[test]
fn a_mirrored_conic_keeps_its_sign_through_a_plug_in() {
    let (d, ids, _) = doc();
    let a = ids[0].0;
    let fill = |kind: &str, aspect: f64| {
        let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
        g.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(10.0, 0.0), aspect, focal: None });
        let mut p = serde_json::to_value(Paint::Gradient(Box::new(g))).unwrap();
        p["gradient"]["kind"] = json!(kind);
        p
    };
    let (least, most) = vectorcraft_color::GradientGeom::ASPECT_RANGE.into_inner();
    for (kind, aspect, want) in [
        ("Conic", -0.5, -0.5),
        ("Conic", -500.0, -most),
        ("Conic", 0.5, 0.5),
        ("Radial", -0.5, least),
        ("Radial", 0.007, 0.007),
        ("Radial", 250.0, 250.0),
    ] {
        let mut d = d.clone();
        let out = decode_json(json!({"objects": [{"id": a, "fills": [fill(kind, aspect)]}]})).unwrap();
        apply_output(&mut d, &ids, out, None, &keep).unwrap();
        let Paint::Gradient(g) = d.node(ids[0]).unwrap().appearance.fill_paint() else { panic!("a gradient fill") };
        assert_eq!(g.geom.unwrap().aspect, want, "{kind} {aspect}");
    }
}

/// A contour gradient `distance` points deep.
fn contour_paint(distance: f64) -> Paint {
    let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
    g.gradient.kind = GradientKind::Contour;
    g.contour = Some(vectorcraft_color::ContourGradient { distance, ..Default::default() });
    Paint::Gradient(Box::new(g))
}

/// A document can hold an aspect and a contour distance no command sets. A filter that hands them
/// back changes neither, also when it recolors the gradient or gives it to a new object.
#[test]
fn gradient_settings_out_of_range_stay_as_the_input_has_them() {
    let (mut d, ids, _) = doc();
    let mut flat = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
    flat.gradient.kind = GradientKind::Radial;
    flat.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(10.0, 0.0), aspect: 0.0001, focal: None });
    d.node_mut(ids[0]).unwrap().appearance.set_fill(Paint::Gradient(Box::new(flat)));
    d.node_mut(ids[1]).unwrap().appearance.set_stroke(contour_paint(0.0));
    let before = d.clone();
    let input: Value = serde_json::from_slice(&encode_input(&d, &ids)).unwrap();
    apply_output(&mut d, &ids, decode_json(input.clone()).unwrap(), None, &keep).unwrap();
    assert_eq!(d, before);

    let mut out = input;
    let blue = json!({"model": "rgb", "r": 0.0, "g": 0.0, "b": 1.0});
    out["objects"][0]["fills"][0]["gradient"]["stops"][0]["color"] = blue.clone();
    out["objects"][1]["strokes"][0]["paint"]["gradient"]["stops"][0]["color"] = blue;
    let copy = json!({"path": square(50.0), "fills": out["objects"][0]["fills"], "strokes": out["objects"][1]["strokes"]});
    out["objects"].as_array_mut().unwrap().push(copy);
    let made = apply_output(&mut d, &ids, decode_json(out).unwrap(), None, &keep).unwrap();
    for (fill, stroke) in [(made[0], made[1]), (made[3], made[3])] {
        let Paint::Gradient(fill) = d.node(fill).unwrap().appearance.fill_paint() else { panic!("a gradient fill") };
        let Paint::Gradient(stroke) = d.node(stroke).unwrap().appearance.stroke_paint() else { panic!("a gradient stroke") };
        for g in [&fill, &stroke] {
            assert_eq!(g.gradient.stops[0].color, Color::rgb(0.0, 0.0, 1.0));
        }
        assert_eq!((fill.geom.unwrap().aspect, stroke.contour.unwrap().distance), (0.0001, 0.0));
    }
}

/// A contour distance that draws nothing, or is past the most a contour may have, refuses the
/// output and is named, on an object of the input and on a new one; a distance in range is taken.
#[test]
fn a_contour_distance_out_of_range_refuses_the_output() {
    let (d, ids, _) = doc();
    let apply = |distance: f64, id: Option<u64>| {
        let mut o = json!({"path": square(0.0), "strokes": [{"paint": contour_paint(distance)}]});
        if let Some(id) = id {
            o["id"] = json!(id);
        }
        let mut d = d.clone();
        let out = decode_json(json!({ "objects": [o] })).unwrap();
        let made = apply_output(&mut d, &ids, out, None, &keep)?;
        Ok::<_, Error>(d.node(made[0]).unwrap().appearance.stroke_paint())
    };
    for id in [Some(ids[0].0), None] {
        for distance in [0.0, -3.0, 2.0 * vectorcraft_color::ContourGradient::MAX_DISTANCE] {
            let e = apply(distance, id).unwrap_err().to_string();
            assert!(e.contains("objects[0].strokes[0].paint.contour.distance:"), "{distance}: {e}");
        }
        assert_eq!(apply(6.0, id).unwrap(), contour_paint(6.0));
    }
}

/// Type whose characters have a contour distance no command sets keeps it when a filter changes
/// their size; a distance the type does not have refuses the output.
#[test]
fn characters_keep_the_contour_distance_they_have() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let mut d = Document::new(100.0, 100.0);
    let style = CharStyle { fill: contour_paint(0.0), ..CharStyle::default() };
    let t = TextObject::point(Point::new(0.0, 0.0), "Hi", style.clone());
    let node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let id = d.insert(Some(d.layers[0].id), usize::MAX, node).unwrap();
    let (bytes, read_only) = encode_input_with(&d, &[id], &[InputKind::Type], 1 << 20).unwrap();
    let mut write = |style: CharStyle| {
        let out = json!({"objects": [{"id": id.0, "text": {"runs": [{"text": "Hi", "style": style}]}}]});
        write_out(&mut d, &[id], &bytes, &read_only, &[InputKind::Type], &out)?;
        let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("type") };
        Ok::<_, Error>(t.runs[0].style.clone())
    };
    let big = CharStyle { size: 24.0, ..style.clone() };
    assert_eq!(write(big.clone()).unwrap(), big);
    let e = write(CharStyle { fill: contour_paint(-2.0), ..style }).unwrap_err().to_string();
    assert!(e.contains("text.runs[0].style.fill.contour.distance:"), "{e}");
}

/// A focal point handed back on a conic or diamond gradient, which have none, is dropped; a
/// radial's is kept.
#[test]
fn only_a_radial_keeps_a_focal_point_through_a_plug_in() {
    let (d, ids, _) = doc();
    let a = ids[0].0;
    let focal = Point::new(3.0, 1.0);
    for (kind, want) in [("Conic", None), ("Diamond", None), ("Radial", Some(focal))] {
        let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
        g.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(0.0, 0.0), end: Point::new(10.0, 0.0), aspect: 1.0, focal: Some(focal) });
        let mut p = serde_json::to_value(Paint::Gradient(Box::new(g))).unwrap();
        p["gradient"]["kind"] = json!(kind);
        let mut d = d.clone();
        let out = decode_json(json!({"objects": [{"id": a, "fills": [p]}]})).unwrap();
        apply_output(&mut d, &ids, out, None, &keep).unwrap();
        let Paint::Gradient(g) = d.node(ids[0]).unwrap().appearance.fill_paint() else { panic!("a gradient fill") };
        assert_eq!(g.geom.unwrap().focal, want, "{kind}");
    }
}

/// A gradient stop's process plates handed back out of range are read clamped to 0..1, each in its
/// place, in a fill and in a stroke (a JSON number too large for `f32` is infinite); plates in range
/// and a stop without plates are kept.
#[test]
fn gradient_stop_plates_are_clamped_through_a_plug_in() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let (_, ids, _) = doc();
    let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(0.5, Color::gray(0.5)), GradientStop::new(1.0, Color::BLACK)];
    let mut p = serde_json::to_value(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))).unwrap();
    for (i, plates) in [(0, json!([-0.5, 1.5, -1e300, 1e300])), (1, json!([0.25, 2.0, 0.75, -3.0]))] {
        p["gradient"]["stops"][i]["plates"] = plates;
        p["gradient"]["stops"][i]["swatch"] = json!("Spot");
    }
    let out = json!({"objects": [{"id": ids[0].0, "fills": [p.clone()], "strokes": [{"paint": p}]}]});
    let out = decode_json(out).unwrap();
    let fill = &out[0].fills.as_ref().unwrap()[0];
    let stroke = &out[0].strokes.as_ref().unwrap()[0].paint;
    for (what, paint) in [("fill", fill), ("stroke", stroke)] {
        let Paint::Gradient(g) = paint else { panic!("a gradient {what}") };
        let plates: Vec<_> = g.gradient.stops.iter().map(|s| s.plates).collect();
        assert_eq!(plates, [Some([0.0, 1.0, 0.0, 1.0]), Some([0.25, 1.0, 0.75, 0.0]), None], "{what}");
    }
}

/// A gradient linked to a gradient swatch, whose first stop is linked to a spot swatch at a tint
/// with process plates.
fn spot_gradient(color: Color) -> Paint {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let mut spot = GradientStop::new(0.0, color);
    spot.midpoint = 0.3;
    spot.opacity = 0.75;
    spot.set_color(color, Some(("Spot".into(), 0.4)));
    spot.plates = Some([0.1, 0.2, 0.3, 0.4]);
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![spot, GradientStop::new(1.0, Color::BLACK)]));
    g.swatch = Some("Blend".into());
    Paint::Gradient(Box::new(g))
}

/// A changed gradient handed back loses each stop's spot link, tint and process plates, in a fill
/// and in a stroke, and keeps the stop's color, offset, opacity and midpoint; a new stop handed back
/// with plates and no link has none.
#[test]
fn changed_gradient_fill_and_stroke_drop_spot_plates() {
    let (mut d, ids, _) = doc();
    let a = ids[0];
    let was = Color::cmyk(0.0, 0.5, 1.0, 0.0);
    d.node_mut(a).unwrap().appearance.set_fill(spot_gradient(was));
    d.node_mut(a).unwrap().appearance.set_stroke(spot_gradient(was));
    let now = Color::cmyk(0.0, 0.25, 0.5, 0.0);
    let mut p = serde_json::to_value(spot_gradient(now)).unwrap();
    p["gradient"]["stops"][1]["plates"] = json!([0.5, 0.5, 0.5, 0.5]);
    let out = json!({"objects": [{"id": a.0, "fills": [p.clone()], "strokes": [{"paint": p}]}]});
    apply_output(&mut d, &[a], decode_json(out).unwrap(), None, &keep).unwrap();
    let ap = &d.node(a).unwrap().appearance;
    for (what, paint) in [("fill", ap.fill_paint()), ("stroke", ap.stroke_paint())] {
        let Paint::Gradient(g) = paint else { panic!("a gradient {what}") };
        assert_eq!(g.swatch, None, "{what}");
        let stops: Vec<_> = g.gradient.stops.iter().map(|s| (s.offset, s.color, s.opacity, s.midpoint, s.swatch.clone(), s.tint, s.plates)).collect();
        assert_eq!(stops, [(0.0, now, 0.75, 0.3, None, 1.0, None), (1.0, Color::BLACK, 1.0, 0.5, None, 1.0, None)], "{what}");
    }
}

/// A gradient handed back as it was keeps its stops' spot links, tints and process plates.
#[test]
fn unchanged_gradient_paint_keeps_spot_plates() {
    let (mut d, ids, _) = doc();
    let a = ids[0];
    d.node_mut(a).unwrap().appearance.set_fill(spot_gradient(Color::cmyk(0.0, 0.5, 1.0, 0.0)));
    d.node_mut(a).unwrap().appearance.set_stroke(spot_gradient(Color::cmyk(0.0, 0.5, 1.0, 0.0)));
    let input: Value = serde_json::from_slice(&encode_input(&d, &[a])).unwrap();
    let before = d.clone();
    apply_output(&mut d, &[a], decode(&serde_json::to_vec(&input).unwrap()).unwrap(), None, &keep).unwrap();
    assert_eq!(d, before);
}

/// A plate that is not a number is 0; infinities go to the nearest end of 0..1.
#[test]
fn plates_that_are_not_finite_are_in_range() {
    assert_eq!([f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5].map(plate), [0.0, 1.0, 0.0, 0.5]);
}

/// A path handed back as it was stays the live shape it was (a rectangle keeps its corner
/// widgets); a path that changed is a plain path.
#[test]
fn an_unchanged_path_stays_a_live_shape() {
    let (mut d, ids, _) = doc();
    let a = ids[0];
    let live = vectorcraft_doc::LiveShape::Rectangle {
        w: 10.0,
        h: 10.0,
        radii: [0.0; 4],
        radii_relative: false,
        kinds: Default::default(),
        xf: craft_geom::Affine::IDENTITY,
    };
    if let Some(NodeKind::Path { live: l, .. }) = d.node_mut(a).map(|n| &mut n.kind) {
        *l = Some(Box::new(live));
    }
    let input: Value = serde_json::from_slice(&encode_input(&d, &[a])).unwrap();
    let before = d.clone();
    apply_output(&mut d, &[a], decode(&serde_json::to_vec(&input).unwrap()).unwrap(), None, &keep).unwrap();
    assert_eq!(d, before, "still a live rectangle");
    apply_output(&mut d, &[a], decode_json(json!({"objects": [{"id": a.0, "path": square(1.0)}]})).unwrap(), None, &keep).unwrap();
    assert!(matches!(&d.node(a).unwrap().kind, NodeKind::Path { live: None, .. }), "moved: a plain path");
}

/// An output updates the input objects it lists, deletes the ones it leaves out, and adds new
/// objects where it lists them.
#[test]
fn outputs_update_add_and_delete_in_place() {
    let (mut d, ids, layer) = doc();
    let [a, b, c] = [ids[0].0, ids[1].0, ids[2].0];
    let new = |name: &str| json!({"name": name, "path": square(5.0), "fills": [{"type": "solid", "color": {"model": "gray", "k": 0.5}}]});
    // A recoloured, B dropped, C kept; new objects around them.
    let out = json!({"objects": [new("n1"), {"id": a, "fills": [null, {"type": "solid", "color": {"model": "rgb", "r": 5, "g": 0, "b": 0}}]}, new("n2"), {"id": c}, new("n3")]});
    let sel = apply_output(&mut d, &ids, decode_json(out).unwrap(), None, &keep).unwrap();
    assert_eq!(names(&d, layer), ["n1", "A", "n2", "C", "n3", "?", "?"]);
    assert_eq!(sel.len(), 5);
    assert!(d.node(NodeId(b)).is_none());
    let na = d.node(NodeId(a)).unwrap();
    let fills = paints(&na.appearance, true);
    assert_eq!(fills, [&Paint::None, &Paint::solid(Color::rgb(1.0, 0.0, 0.0))], "a second fill was added; colours are clamped");
    let n1 = d.node(sel[0]).unwrap();
    assert_eq!(n1.appearance.fill_paint(), Paint::solid(Color::gray(0.5)));
    assert!(n1.appearance.stroke().is_none());
}

/// New objects take the place of the input objects they replace, or go on top of the given
/// container when there were none.
#[test]
fn new_objects_take_the_place_of_replaced_inputs_or_go_on_top() {
    let (mut d, ids, layer) = doc();
    let out = json!({"objects": [{"name": "X", "path": square(0.0)}]});
    apply_output(&mut d, &ids[1..], decode_json(out.clone()).unwrap(), None, &keep).unwrap();
    assert_eq!(names(&d, layer), ["A", "X", "?", "?"], "B and C replaced by X at B's place");
    // No inputs (a generator): on top of the given container.
    let (mut d, _, layer) = doc();
    apply_output(&mut d, &[], decode_json(out).unwrap(), Some(layer), &keep).unwrap();
    assert_eq!(names(&d, layer).last().map(String::as_str), Some("X"));
}

/// An output turns a path into a compound path and back and sets its fill rule, strokes (weights
/// clamped), opacity and name.
#[test]
fn geometry_type_and_strokes_change() {
    let (mut d, ids, _) = doc();
    let a = ids[0];
    let two = PathData::new(square(0.0).subpaths.into_iter().chain(square(2.0).subpaths).collect());
    let blue = json!({"type": "solid", "color": {"model": "rgb", "r": 0, "g": 0, "b": 1}});
    let out = json!({"objects": [{"id": a.0, "type": "compound", "path": two, "fillRule": "evenodd", "strokes": [{"paint": blue, "width": 4000}], "opacity": 0.5, "name": ""}]});
    apply_output(&mut d, &[a], decode_json(out).unwrap(), None, &keep).unwrap();
    let n = d.node(a).unwrap();
    let NodeKind::Compound { children, rule } = &n.kind else { panic!("not a compound: {:?}", n.kind) };
    assert_eq!((children.len(), *rule), (2, FillRule::EvenOdd));
    assert_eq!(n.appearance.stroke().unwrap().width, MAX_STROKE_WIDTH);
    assert_eq!((n.opacity, n.name.as_deref()), (0.5, None));
    assert_eq!(geometry(n).unwrap().0, two);
    // And back to a single path; strokes removed.
    let out = json!({"objects": [{"id": a.0, "type": "path", "strokes": []}]});
    apply_output(&mut d, &[a], decode_json(out).unwrap(), None, &keep).unwrap();
    let n = d.node(a).unwrap();
    assert!(matches!(&n.kind, NodeKind::Path { path, .. } if *path == two));
    assert!(n.appearance.stroke().is_none());
}

/// A compound path made a guide is left out of a later filter's inputs, as guide paths are; a
/// plain compound path is still one of them.
#[test]
fn compound_guides_are_not_filter_targets() {
    let (mut d, _, layer) = doc();
    let two = PathData::new(square(0.0).subpaths.into_iter().chain(square(2.0).subpaths).collect());
    let out = json!({"objects": [{"type": "compound", "path": two.clone(), "guide": true}, {"type": "compound", "path": two}]});
    let made = apply_output(&mut d, &[], decode_json(out).unwrap(), Some(layer), &keep).unwrap();
    let targets = filter_targets(&d, &[layer]);
    assert!(!targets.contains(&made[0]), "the compound guide");
    assert!(targets.contains(&made[1]), "the plain compound path");
}

/// New objects put on top of a layer go below its ruler guides, which stay on top; a ruler guide
/// is never a filter target.
#[test]
fn new_objects_go_below_a_layers_ruler_guides() {
    let (mut d, _, layer) = doc();
    let guide = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 5.0, angle: 0.0, artboard: None });
    let gid = d.insert(Some(layer), usize::MAX, guide).unwrap();
    assert!(!filter_targets(&d, &[layer]).contains(&gid));
    let out = json!({"objects": [{"name": "N", "type": "path", "path": square(0.0)}]});
    let made = apply_output(&mut d, &[], decode_json(out).unwrap(), Some(layer), &keep).unwrap();
    let ids: Vec<NodeId> = d.children(Some(layer)).unwrap().iter().map(|n| n.id).collect();
    assert_eq!(ids.last(), Some(&gid));
    assert_eq!(ids.get(ids.len() - 2), made.first());
}

/// `guide` and `locked` make objects guides (a compound path's members too) and lock them, or undo
/// both; locked objects and guides are not [`selectable`]. Other values are refused.
#[test]
fn objects_become_guides_and_lock() {
    let (mut d, ids, layer) = doc();
    let two = PathData::new(square(0.0).subpaths.into_iter().chain(square(2.0).subpaths).collect());
    let out = json!({"objects": [
        {"id": ids[0].0, "guide": true},
        {"id": ids[1].0, "locked": true},
        {"name": "G", "type": "compound", "path": two, "guide": true, "locked": true}]});
    let made = apply_output(&mut d, &ids[..2], decode_json(out).unwrap(), Some(layer), &keep).unwrap();
    let a = d.node(ids[0]).unwrap();
    assert!(matches!(a.kind, NodeKind::Path { guide: true, .. }) && !a.locked && !selectable(a));
    let b = d.node(ids[1]).unwrap();
    assert!(b.locked && matches!(b.kind, NodeKind::Path { guide: false, .. }) && !selectable(b));
    let g = d.node(made[2]).unwrap();
    let NodeKind::Compound { children, .. } = &g.kind else { panic!("not a compound: {:?}", g.kind) };
    assert!(g.locked && children.iter().all(|c| matches!(c.kind, NodeKind::Path { guide: true, .. })));
    // And back: a plain, unlocked, selectable path.
    let out = json!({"objects": [{"id": ids[0].0, "guide": false, "locked": false}]});
    apply_output(&mut d, &ids[..1], decode_json(out).unwrap(), None, &keep).unwrap();
    assert!(selectable(d.node(ids[0]).unwrap()));
    for bad in [json!({"guide": 1}), json!({"locked": "yes"})] {
        assert!(decode_json(json!({"objects": [bad]})).is_err(), "{bad}");
    }
}

/// A paint handed back as it was keeps its swatch link and any other is unlinked; a pattern paint
/// must name a pattern the document has.
#[test]
fn changed_paints_lose_swatch_links_and_patterns_must_exist() {
    let (mut d, ids, _) = doc();
    let a = ids[0];
    d.node_mut(a).unwrap().appearance.set_fill(Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Red".into()), tint: 0.5 });
    let linked = json!({"type": "solid", "color": {"model": "rgb", "r": 1.0, "g": 0.0, "b": 0.0}, "swatch": "Red", "tint": 0.5});
    apply_output(&mut d, &[a], decode_json(json!({"objects": [{"id": a.0, "fills": [linked]}]})).unwrap(), None, &keep).unwrap();
    assert!(matches!(d.node(a).unwrap().appearance.fill_paint(), Paint::Solid { swatch: Some(_), .. }), "unchanged: kept");
    let other = json!({"type": "solid", "color": {"model": "rgb", "r": 0.0, "g": 1.0, "b": 0.0}, "swatch": "Red", "tint": 0.5});
    apply_output(&mut d, &[a], decode_json(json!({"objects": [{"id": a.0, "fills": [other]}]})).unwrap(), None, &keep).unwrap();
    assert_eq!(d.node(a).unwrap().appearance.fill_paint(), Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    let pattern = json!({"objects": [{"id": a.0, "fills": [{"type": "pattern", "pattern": "Dots"}]}]});
    assert!(apply_output(&mut d, &[a], decode_json(pattern.clone()).unwrap(), None, &keep).is_err());
    d.patterns.push(serde_json::from_value(json!({"name": "Dots", "tile": {"x0": 0, "y0": 0, "x1": 10, "y1": 10}, "art": []})).unwrap());
    assert!(apply_output(&mut d, &[a], decode_json(pattern).unwrap(), None, &keep).is_ok());
}

/// Output the host can't read as objects is refused, whatever is wrong with it.
#[test]
fn bad_outputs_are_refused() {
    let (d, ids, _) = doc();
    let a = ids[0].0;
    let far = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(1e9, 0.0)], false));
    for bad in [
        json!([]),
        json!({"objects": 3}),
        json!({"objects": [7]}),
        json!({"objects": [{"id": 999}]}),
        json!({"objects": [{"id": a}, {"id": a}]}),
        json!({"objects": [{"name": "no path"}]}),
        json!({"objects": [{"id": a, "path": far}]}),
        json!({"objects": [{"id": a, "path": {"subpaths": []}}]}),
        json!({"objects": [{"id": a, "type": "text"}]}),
        json!({"objects": [{"id": a, "fillRule": "odd"}]}),
        json!({"objects": [{"id": a, "fills": [{"type": "gradient", "gradient": {"kind": "Linear", "stops": []}}]}]}),
        json!({"objects": [{"id": a, "fills": [{"type": "solid"}]}]}),
        json!({"objects": [{"id": a, "strokes": [3]}]}),
        json!({"objects": [{"id": a, "opacity": "full"}]}),
        json!({"error": "nothing to do"}),
    ] {
        let mut d = d.clone();
        let r = decode_json(bad.clone()).and_then(|out| apply_output(&mut d, &ids, out, None, &keep));
        assert!(r.is_err(), "{bad}");
    }
    assert!(decode(b"\xff\xfe").is_err());
}

/// Strokes come with their join, cap and miter limit and objects with their effect records; both go
/// back the same way, the records only as the host admits them.
#[test]
fn stroke_styles_and_effect_records_round_trip() {
    let (mut d, ids, _) = doc();
    let a = ids[0];
    let roughen = Effect { id: "distort.roughen".into(), params: json!({"size": 5.0}), visible: true };
    d.node_mut(a).unwrap().appearance.effects.push(roughen.clone());
    let input: Value = serde_json::from_slice(&encode_input(&d, &[a])).unwrap();
    let (stroke, effects) = (&input["objects"][0]["strokes"][0], &input["objects"][0]["effects"]);
    assert_eq!((&stroke["join"], &stroke["cap"], &stroke["miterLimit"]), (&json!("miter"), &json!("butt"), &json!(10.0)));
    assert_eq!(*effects, json!([{"id": "distort.roughen", "params": {"size": 5.0}, "visible": true}]));
    // Handed back unchanged, nothing changes; the host sees the records and what the object had,
    // with the document the output is applied to.
    let layer = d.layers[0].id;
    let seen = std::cell::RefCell::new(vec![]);
    let admit = |doc: &Document, fx: &[Effect], n: &Node| -> std::result::Result<Vec<Effect>, String> {
        assert_eq!(doc.layers[0].id, layer);
        seen.borrow_mut().push((fx.to_vec(), n.appearance.effects.clone()));
        Ok(fx.to_vec())
    };
    let before = d.clone();
    apply_output(&mut d, &[a], decode(&serde_json::to_vec(&input).unwrap()).unwrap(), None, &admit).unwrap();
    assert_eq!(d, before);
    assert_eq!(*seen.borrow(), [(vec![roughen.clone()], vec![roughen.clone()])]);
    // A round join, a square cap, a miter limit past the range; the effects replaced.
    let out = json!({"objects": [{"id": a.0, "strokes": [{"paint": null, "join": "round", "cap": "square", "miterLimit": 900}],
        "effects": [{"id": "x.y", "params": {"k": 1}, "visible": false}, {"id": "z"}]}]});
    apply_output(&mut d, &[a], decode_json(out).unwrap(), None, &admit).unwrap();
    let n = d.node(a).unwrap();
    let st = n.appearance.stroke().unwrap();
    assert_eq!((st.join, st.cap, st.miter_limit, st.width), (LineJoin::Round, LineCap::Square, *MITER_LIMIT.end(), 1.0), "the weight kept");
    let z = Effect { id: "z".into(), params: Value::Null, visible: true };
    assert_eq!(n.appearance.effects, [Effect { id: "x.y".into(), params: json!({"k": 1}), visible: false }, z]);
    // A new object's stroke takes what it is given; the rest is a new stroke's default.
    let out = json!({"objects": [{"path": square(0.0), "strokes": [{"paint": null, "cap": "round"}]}]});
    let new = apply_output(&mut d, &[], decode_json(out).unwrap(), Some(layer), &admit).unwrap();
    let st = d.node(new[0]).unwrap().appearance.stroke().unwrap().clone();
    assert_eq!((st.cap, st.join, st.width, st.miter_limit), (LineCap::Round, LineJoin::Miter, 1.0, 10.0));
    // What the host refuses changes nothing.
    let before = d.clone();
    let refuse = |_: &Document, _: &[Effect], _: &Node| -> std::result::Result<Vec<Effect>, String> { Err("not an effect".into()) };
    let out = json!({"objects": [{"id": a.0, "effects": [{"id": "x.y"}]}]});
    let e = apply_output(&mut d, &[a], decode_json(out).unwrap(), None, &refuse).unwrap_err();
    assert_eq!((e.to_string().contains("objects[0].effects: not an effect"), &d), (true, &before), "{e}");
}

/// Stroke styles and effect records in a form the host doesn't read are refused.
#[test]
fn bad_stroke_styles_and_effect_records_are_refused() {
    let a = doc().1[0].0;
    for bad in [json!({"join": "pointy"}), json!({"cap": 3}), json!({"miterLimit": "x"}), json!({"width": "wide"})] {
        let mut stroke = json!({"paint": null});
        stroke.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert!(decode_json(json!({"objects": [{"id": a, "strokes": [stroke]}]})).is_err(), "{bad}");
    }
    let long = "x".repeat(MAX_EFFECT_ID + 1);
    for bad in [
        json!(3),
        json!([3]),
        json!([{}]),
        json!([{"id": ""}]),
        json!([{"id": 5}]),
        json!([{"id": long}]),
        json!([{"id": "a\nb"}]),
        json!([{"id": "a", "params": [1]}]),
        json!([{"id": "a", "visible": "yes"}]),
    ] {
        assert!(decode_json(json!({"objects": [{"id": a, "effects": bad}]})).is_err(), "{bad}");
    }
}

/// A `w` × `h` PNG whose pixels vary with their column, half transparent.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            data.extend_from_slice(&[(x * 100) as u8, (y * 7) as u8, 30, 128]);
        }
    }
    let img = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, data).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// An image object `w` × `h` pixels showing blob `key`, linked to `link`.
fn image_node(d: &mut Document, key: &str, (w, h): (u32, u32), link: Option<&str>) -> Node {
    let im = vectorcraft_doc::ImageObject {
        key: key.into(),
        width: w,
        height: h,
        xf: Affine::new([2.0, 0.0, 0.0, 2.0, 40.0, 60.0]),
        link: link.map(vectorcraft_doc::LinkInfo::new),
        placement: Default::default(),
        pixels: None,
    };
    Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))
}

/// [`doc`] with, above its paths: point type "T" in two paragraphs, an embedded 2 × 1 image "E", a
/// linked image "L", an instance "S" of symbol "Star" and an instance "G" of a symbol the document
/// doesn't have. Returns those five too.
fn mixed() -> (Document, Vec<NodeId>, NodeId, [NodeId; 5]) {
    use vectorcraft_doc::{CharStyle, ParaStyle, Symbol, TextObject};
    let (mut d, ids, layer) = doc();
    let mut t = TextObject::point(Point::new(5.0, 50.0), "Hi\nthere", CharStyle::default());
    t.set_paragraph_styles(vec![ParaStyle::default(), ParaStyle { space_before: 6.0, ..Default::default() }]);
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.images.insert("e".into(), ImageBlob::png(png(2, 1)));
    d.images.insert("l".into(), ImageBlob::png(png(4, 4)));
    let embedded = image_node(&mut d, "e", (2, 1), None);
    let linked = image_node(&mut d, "l", (4, 4), Some("C:/private/photo.png"));
    let art = Arc::new(Node::path(d.alloc_id(), square(0.0), Appearance::default()));
    d.symbols.push(Symbol { name: "Star".into(), art, dynamic: false });
    let star = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Star".into(), xf: Affine::translate((100.0, 0.0)) });
    let ghost = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Gone".into(), xf: Affine::IDENTITY });
    let mut extra = [NodeId(0); 5];
    for (slot, (mut n, name)) in extra.iter_mut().zip([text, embedded, linked, star, ghost].into_iter().zip(["T", "E", "L", "S", "G"])) {
        n.name = Some(name.into());
        *slot = d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    (d, ids, layer, extra)
}

/// A filter that doesn't list `inputs` is given what it was before: the selected paths alone, in
/// the same bytes. One that lists kinds is given those objects too, in paint order, under the same
/// rules (hidden and locked ones left out, selected ones or ones in a selected layer).
#[test]
fn scoped_filter_skips_compounds_with_protected_members() {
    let (mut doc, _, layer, _) = mixed();
    let visible = Node::path(doc.alloc_id(), square(0.0), Appearance::default());
    let mut locked = Node::path(doc.alloc_id(), square(10.0), Appearance::default());
    locked.locked = true;
    let kind = NodeKind::Compound { children: vec![Arc::new(visible), Arc::new(locked)], rule: FillRule::NonZero };
    let compound = Node::new(doc.alloc_id(), kind);
    let id = doc.insert(Some(layer), usize::MAX, compound).unwrap();
    assert!(filter_targets_within(&doc, &[id], &InputKind::ALL).is_empty());
    assert_eq!(filter_targets(&doc, &[id]), [id]);
}

#[test]
fn legacy_filter_input_bytes_are_unchanged() {
    let (mut d, ids, layer, [text, embedded, linked, star, ghost]) = mixed();
    assert_eq!(filter_targets(&d, &[layer]), ids);
    assert_eq!(filter_targets_with(&d, &[layer], &[]), ids);
    let every: Vec<NodeId> = ids.iter().copied().chain([text, embedded, linked, star, ghost]).collect();
    let (bytes, read_only) = encode_input_with(&d, &every, &[], usize::MAX).unwrap();
    assert_eq!(bytes, encode_input(&d, &ids), "the other objects are left out");
    assert!(read_only.is_empty());
    let all = filter_targets_with(&d, &[layer], &InputKind::ALL);
    assert_eq!(all, every);
    let images: Vec<NodeId> = ids.iter().copied().chain([embedded, linked]).collect();
    assert_eq!(filter_targets_with(&d, &[layer], &[InputKind::Image]), images);
    assert_eq!(filter_targets_with(&d, &[star, ids[0]], &InputKind::ALL), [ids[0], star], "selected directly");
    d.node_mut(text).unwrap().visible = false;
    d.node_mut(star).unwrap().locked = true;
    assert_eq!(filter_targets_with(&d, &[layer], &InputKind::ALL), [&ids[..], &[embedded, linked, ghost]].concat());
    let (bytes, read_only) = encode_input_with(&d, &all, &[InputKind::SymbolInstance], usize::MAX).unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    let types: Vec<&str> = v["objects"].as_array().unwrap().iter().map(|o| o["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["path", "path", "path", "symbolInstance", "symbolInstance"]);
    assert_eq!(read_only.len(), 2);
}

/// Type comes with its runs and their character attributes, one paragraph style per paragraph, its
/// kind and transform; type past [`MAX_INPUT_TEXT`] or [`MAX_INPUT_RUNS`] comes without text.
#[test]
fn declared_type_input_has_bounded_runs_and_paragraph_styles() {
    use vectorcraft_doc::{CharStyle, ParaStyle, TextRun};
    let (mut d, _, _, [text, ..]) = mixed();
    let o = encode_read_only(&d, d.node(text).unwrap()).unwrap();
    assert_eq!((&o["type"], &o["name"], &o["truncated"]), (&json!("type"), &json!("T"), &json!(false)));
    assert_eq!(o["transform"], json!([1.0, 0.0, 0.0, 1.0, 5.0, 50.0]));
    assert_eq!((&o["text"]["kind"], &o["text"]["vertical"]), (&json!("point"), &json!(false)));
    assert_eq!(o["text"]["runs"], json!([{"text": "Hi\nthere", "style": serde_json::to_value(CharStyle::default()).unwrap()}]));
    let spaced = ParaStyle { space_before: 6.0, ..Default::default() };
    assert_eq!(o["text"]["paragraphs"], json!([serde_json::to_value(ParaStyle::default()).unwrap(), serde_json::to_value(spaced).unwrap()]));
    assert!(o.get("path").is_none() && o.get("fills").is_none(), "not made into outlines");
    let set_runs = |d: &mut Document, runs: Vec<TextRun>| {
        if let NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind {
            t.runs = runs;
            t.paras.clear();
        }
    };
    let run = |s: String| TextRun::new(s, CharStyle::default());
    for (runs, truncated) in [
        (vec![run("x".repeat(MAX_INPUT_TEXT))], false),
        (vec![run("x".repeat(MAX_INPUT_TEXT - 1)), run("é".into())], true),
        (vec![run("\n".repeat(MAX_INPUT_RUNS - 1))], false),
        (vec![run("\n".repeat(MAX_INPUT_RUNS))], true),
        ((0..MAX_INPUT_RUNS).map(|_| run("a".into())).collect(), false),
        ((0..=MAX_INPUT_RUNS).map(|_| run("a".into())).collect(), true),
    ] {
        let n = runs.len();
        set_runs(&mut d, runs);
        let o = encode_read_only(&d, d.node(text).unwrap()).unwrap();
        assert_eq!(o["truncated"], json!(truncated), "{n} runs");
        let given = o["text"]["runs"].as_array().unwrap().len();
        assert_eq!((given, o["text"]["paragraphs"].as_array().unwrap().is_empty()), (if truncated { 0 } else { n }, truncated), "{n} runs");
    }
}

/// The pixels of an image in an embedded RGB profile are the colors it shows, in sRGB.
#[test]
fn an_image_with_a_profile_gives_its_pixels_in_srgb() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image};
    use vectorcraft_color::cms;
    let (mut d, _, _, [_, embedded, ..]) = mixed();
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let numbers = [200u8, 40, 90, 128].repeat(2);
    let img = Image::from_u8(2, 1, ChannelLayout::Rgba, numbers.clone()).unwrap().with_icc(Some(icc));
    let shown = vectorcraft_doc::source_icc::shown_rgba8(&img);
    assert_ne!(shown, numbers);
    d.images.insert("e".into(), ImageBlob::png(craft_image_codecs::encode(&img, Format::Png, &EncodeOptions::default()).unwrap()));
    let e = encode_read_only(&d, d.node(embedded).unwrap()).unwrap();
    assert_eq!(craft_vectorcraft_format::base64::decode(e["pixelsBase64"].as_str().unwrap()).unwrap(), shown);
}

/// An embedded image comes with its pixels when they are small; a linked image never does, and
/// nothing of its file's path is given. The color mode is read from the image.
#[test]
fn declared_embedded_and_linked_images_have_distinct_metadata_and_pixel_omission() {
    let (mut d, _, layer, [_, embedded, linked, ..]) = mixed();
    let e = encode_read_only(&d, d.node(embedded).unwrap()).unwrap();
    assert_eq!((&e["type"], &e["pixelSize"], &e["colorMode"]), (&json!("image"), &json!([2, 1]), &json!("rgb")));
    assert_eq!((&e["linked"], &e["pixelsOmitted"], &e["transform"]), (&json!(false), &json!(false), &json!([2.0, 0.0, 0.0, 2.0, 40.0, 60.0])));
    let pixels = craft_vectorcraft_format::base64::decode(e["pixelsBase64"].as_str().unwrap()).unwrap();
    assert_eq!(pixels, [0, 0, 30, 128, 100, 0, 30, 128], "straight RGBA, row by row");
    let l = encode_read_only(&d, d.node(linked).unwrap()).unwrap();
    assert_eq!((&l["linked"], &l["pixelsOmitted"], &l["pixelSize"]), (&json!(true), &json!(true), &json!([4, 4])));
    assert!(l.get("pixelsBase64").is_none());
    assert!(!l.to_string().contains("private"), "the link's path isn't given: {l}");
    // Past the limit (443 × 443 fits it; 444 × 443 doesn't), and pixels of another size, are omitted.
    for ((w, h), omitted) in [((443, 443), false), ((444, 443), true)] {
        d.images.insert("big".into(), ImageBlob::png(png(w, h)));
        let n = image_node(&mut d, "big", (w, h), None);
        let id = d.insert(Some(layer), usize::MAX, n).unwrap();
        let o = encode_read_only(&d, d.node(id).unwrap()).unwrap();
        assert_eq!((&o["pixelsOmitted"], o.get("pixelsBase64").is_some()), (&json!(omitted), !omitted), "{w} × {h}");
    }
    let n = image_node(&mut d, "e", (3, 1), None);
    let id = d.insert(Some(layer), usize::MAX, n).unwrap();
    assert_eq!(encode_read_only(&d, d.node(id).unwrap()).unwrap()["pixelsOmitted"], json!(true), "not the size it says");
    // A size whose pixel count overflows is omitted too.
    let n = image_node(&mut d, "e", (u32::MAX, u32::MAX), None);
    let id = d.insert(Some(layer), usize::MAX, n).unwrap();
    assert_eq!(encode_read_only(&d, d.node(id).unwrap()).unwrap()["pixelsOmitted"], json!(true), "too large to count");
    // Gray pixels, and data that isn't an image.
    let gray = craft_image_codecs::encode(
        &craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, vec![90; 4]).unwrap(),
        craft_image_codecs::Format::Png,
        &craft_image_codecs::EncodeOptions::default(),
    )
    .unwrap();
    for (blob, mode) in [(ImageBlob::png(gray), "gray"), (ImageBlob::png(b"not an image".to_vec()), "unknown")] {
        d.images.insert("x".into(), blob);
        let n = image_node(&mut d, "x", (2, 2), None);
        let id = d.insert(Some(layer), usize::MAX, n).unwrap();
        assert_eq!(encode_read_only(&d, d.node(id).unwrap()).unwrap()["colorMode"], json!(mode));
    }
}

/// A distorted image comes with its corners, and with the transform that matches it at its middle
/// rather than the one it had before the distort.
#[test]
fn a_distorted_image_comes_with_its_corners() {
    let (mut d, _, _, [_, embedded, linked, ..]) = mixed();
    let q = [(40.0, 60.0), (42.0, 60.0), (44.0, 62.0), (40.0, 62.0)].map(|(x, y)| Point::new(x, y));
    d.node_mut(embedded).unwrap().set_image_corners(q).unwrap();
    let e = encode_read_only(&d, d.node(embedded).unwrap()).unwrap();
    assert_eq!(e["corners"], json!([[40.0, 60.0], [42.0, 60.0], [44.0, 62.0], [40.0, 62.0]]));
    assert_ne!(e["transform"], json!([2.0, 0.0, 0.0, 2.0, 40.0, 60.0]));
    // The transform is the affine map nearest the corners, the one that matches them at the middle.
    let near = vectorcraft_doc::image_quad::nearest_affine(d.node(embedded).unwrap()).unwrap().as_coeffs();
    let got: Vec<f64> = e["transform"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert!(got.len() == 6 && got.iter().zip(near).all(|(a, b)| (a - b).abs() < 1e-9), "{got:?} against {near:?}");
    let plain = encode_read_only(&d, d.node(linked).unwrap()).unwrap();
    assert!(plain.get("corners").is_none());
}

/// A CMYK image's pixels are its inks as the working CMYK profile shows them on the canvas: black
/// ink alone is the profile's black, not RGB black.
#[test]
fn cmyk_image_pixels_go_through_the_working_cmyk_profile() {
    use vectorcraft_color::cms::{self, lab};
    let (mut d, _, layer, _) = mixed();
    let inks = vectorcraft_doc::cmyk::Inks::new(2, 1, vec![0, 0, 0, 255, 0, 0, 0, 0]).unwrap();
    d.images.insert("k".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
    let n = image_node(&mut d, "k", (2, 1), None);
    let id = d.insert(Some(layer), usize::MAX, n).unwrap();
    let o = encode_read_only(&d, d.node(id).unwrap()).unwrap();
    assert_eq!((&o["colorMode"], &o["pixelsOmitted"]), (&json!("cmyk"), &json!(false)));
    let pixels = craft_vectorcraft_format::base64::decode(o["pixelsBase64"].as_str().unwrap()).unwrap();
    let shown = |c: [f32; 4]| lab::xyz_to_srgb(lab::lab_to_xyz(cms::active().cmyk_display_lab(c))).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let ([r, g, b], [r2, g2, b2]) = (shown([0.0, 0.0, 0.0, 1.0]), shown([0.0; 4]));
    assert_eq!(pixels, [r, g, b, 255, r2, g2, b2, 255]);
    assert_ne!(&pixels[..3], &[0, 0, 0], "not converted without the profile");
}

/// The pixels of a CMYK image that shows through the profile it embeds go through that profile, as
/// on the canvas. In a CMYK document, and with a profile that can't convert, they go through the
/// working one.
#[test]
fn cmyk_image_pixels_go_through_the_profile_the_image_shows_through() {
    use vectorcraft_color::cms;
    let inks = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![0, 255, 0, 0]).unwrap();
    let fogra = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap().to_vec();
    // A CMYK profile header with nothing a transform can be read from.
    let mut broken = vec![0u8; 400];
    for (at, bytes) in [(0, &400u32.to_be_bytes()), (12, b"prtr"), (16, b"CMYK"), (20, b"Lab "), (36, b"acsp")] {
        broken[at..at + 4].copy_from_slice(bytes);
    }
    let pixels = |icc: &[u8], own: bool, mode: ColorMode| {
        let (mut d, _, layer, _) = mixed();
        d.color_mode = mode;
        d.images.insert("k".into(), ImageBlob::cmyk_tiff_with_icc(&inks, Some(icc)).unwrap());
        let mut n = image_node(&mut d, "k", (1, 1), None);
        n.extras_mut().embedded_profile = own;
        let id = d.insert(Some(layer), usize::MAX, n).unwrap();
        let o = encode_read_only(&d, d.node(id).unwrap()).unwrap();
        craft_vectorcraft_format::base64::decode(o["pixelsBase64"].as_str().unwrap()).unwrap()
    };
    let working = pixels(&fogra, false, ColorMode::Rgb);
    let own = pixels(&fogra, true, ColorMode::Rgb);
    let want = cms::active().with_cmyk_icc(&fogra).unwrap().cmyk_to_srgb([0.0, 1.0, 0.0, 0.0], false);
    for (got, want) in own.iter().zip(want) {
        assert!(got.abs_diff((want.clamp(0.0, 1.0) * 255.0).round() as u8) <= 3, "{own:?} against {want:?}");
    }
    assert!(own.iter().zip(&working).any(|(a, b)| a.abs_diff(*b) > 10), "the profiles differ: {own:?} and {working:?}");
    assert_eq!(pixels(&fogra, true, ColorMode::Cmyk), working, "in a CMYK document");
    assert_eq!(pixels(&broken, true, ColorMode::Rgb), working, "with a profile that can't convert");
}

/// Images that take turns between profiles share one table for each; other color settings get their
/// own, and the table used longest ago goes when there are too many.
#[test]
fn images_that_embed_different_profiles_reuse_their_tables() {
    use vectorcraft_color::cms::{self, ColorSettings};
    let settings = || Arc::new(Cms::new(&ColorSettings::default()).unwrap());
    let active = settings();
    let profile = |name| Some(cms::icc_bytes(name).unwrap().to_vec());
    let (a, b) = (profile(cms::FOGRA51_CMYK), profile(cms::FOGRA52_CMYK));
    let mut kept = vec![];
    let first = [None, a.clone(), b.clone()].map(|icc| display_table(&mut kept, &active, icc));
    assert!(!Arc::ptr_eq(&first[0], &first[1]) && !Arc::ptr_eq(&first[1], &first[2]), "a table for each profile");
    for _ in 0..2 {
        for (icc, table) in [None, a.clone(), b.clone()].into_iter().zip(&first) {
            assert!(Arc::ptr_eq(&display_table(&mut kept, &active, icc), table), "built again");
        }
    }
    assert_eq!(kept.len(), 3);

    let other = display_table(&mut kept, &settings(), a.clone());
    assert!(!Arc::ptr_eq(&other, &first[1]), "other settings, another table");
    // Profiles that can't convert, each with bytes of its own, fill the rest of the tables.
    for bytes in 1..KEPT_TABLES {
        display_table(&mut kept, &active, Some(vec![0; bytes]));
        assert!(Arc::ptr_eq(&display_table(&mut kept, &active, b.clone()), &first[2]), "in use, so kept");
    }
    assert_eq!(kept.len(), KEPT_TABLES);
    assert!(!Arc::ptr_eq(&display_table(&mut kept, &active, a), &first[1]), "used longest ago, so gone");
}

/// One input takes images with [`MAX_INPUT_PROFILES`] embedded profiles, here ones that can't convert,
/// which count as the others do. One with
/// another profile comes with `pixelsOmitted`, not decoded; images with the profiles used before it,
/// and one that shows through the working profile, still have their pixels.
#[test]
fn an_input_converts_through_a_limited_number_of_embedded_profiles() {
    let (mut d, _, layer, _) = mixed();
    let inks = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![0, 255, 0, 0]).unwrap();
    let mut place = |n: usize, own: bool| {
        // A CMYK profile header of its own for each `n`.
        let mut icc = vec![0u8; 400];
        for (at, bytes) in [(0, &400u32.to_be_bytes()), (12, b"prtr"), (16, b"CMYK"), (20, b"Lab "), (36, b"acsp")] {
            icc[at..at + 4].copy_from_slice(bytes);
        }
        icc[399] = n as u8;
        let key = format!("k{n}");
        d.images.insert(key.clone(), ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap());
        let mut image = image_node(&mut d, &key, (1, 1), None);
        image.extras_mut().embedded_profile = own;
        d.insert(Some(layer), usize::MAX, image).unwrap()
    };
    let mut ids: Vec<NodeId> = (0..=MAX_INPUT_PROFILES).map(|n| place(n, true)).collect();
    ids.extend([place(0, true), place(MAX_INPUT_PROFILES, false)]);
    DECODES.with(|n| n.set(0));
    let (bytes, _) = encode_input_with(&d, &ids, &[InputKind::Image], usize::MAX).unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    let omitted: Vec<bool> = v["objects"].as_array().unwrap().iter().map(|o| o["pixelsOmitted"] == json!(true)).collect();
    assert_eq!(omitted, [vec![false; MAX_INPUT_PROFILES], vec![true, false, false]].concat());
    assert_eq!(DECODES.with(|n| n.get()), MAX_INPUT_PROFILES + 2, "the one past the limit isn't decoded");
}

/// The image object for `key` in `d`'s layer, `size` pixels.
fn placed(d: &mut Document, layer: NodeId, key: &str, size: (u32, u32)) -> NodeId {
    let n = image_node(d, key, size, None);
    d.insert(Some(layer), usize::MAX, n).unwrap()
}

/// An image with an EXIF orientation is given with its pixels as stored, as the canvas draws it,
/// also one that a quarter turn would give another size.
#[test]
fn an_image_with_an_orientation_is_given_as_stored() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image};
    let rgb: Vec<u8> = (0..16 * 8).flat_map(|i| if i % 16 < 8 { [0; 3] } else { [255; 3] }).collect();
    let jpeg = craft_image_codecs::encode(&Image::from_u8(16, 8, ChannelLayout::Rgb, rgb).unwrap(), Format::Jpeg, &EncodeOptions::default()).unwrap();
    for orientation in [2u8, 6] {
        // An APP1 segment with a little-endian EXIF block of one entry, Orientation.
        let exif = [b"Exif\0\0II".as_slice(), &[0x2a, 0, 8, 0, 0, 0, 1, 0], &[0x12, 1, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0], &[0; 4]].concat();
        let file = [&jpeg[..2], &[0xff, 0xe1, 0, exif.len() as u8 + 2], &exif, &jpeg[2..]].concat();
        let blob = ImageBlob::new("image/jpeg", file);
        assert!(vectorcraft_doc::cmyk::exif_orientation(&blob.bytes).is_some());
        let pixels = rgba_pixels(&blob, (16, 8), None, usize::MAX, &mut 0).unwrap_or_else(|| panic!("orientation {orientation}: pixels"));
        assert_eq!(pixels.len(), 16 * 8 * 4);
        assert!(pixels[0] < 60 && pixels[15 * 4] > 200, "orientation {orientation}: dark on the left");
    }
}

/// The largest pixels one image may have fill exactly [`MAX_INPUT_PIXELS`] characters of base64
/// (512 × 384); one pixel more doesn't fit.
#[test]
fn an_image_at_the_limit_is_given_and_one_pixel_more_is_omitted() {
    let (mut d, _, layer, _) = mixed();
    for ((w, h), omitted) in [((512, 384), false), ((1, 196_609), true)] {
        d.images.insert("limit".into(), ImageBlob::png(png(w, h)));
        let id = placed(&mut d, layer, "limit", (w, h));
        let o = encode_read_only(&d, d.node(id).unwrap()).unwrap();
        assert_eq!(o["pixelsOmitted"], json!(omitted), "{w} × {h}");
        assert_eq!(o.get("pixelsBase64").and_then(Value::as_str).map(str::len), (!omitted).then_some(MAX_INPUT_PIXELS), "{w} × {h}");
    }
}

/// Sixteen images at the per-image limit fill [`MAX_INPUT_PIXELS_TOTAL`] exactly and are all given;
/// the next one in paint order, even a small one, comes with `pixelsOmitted`.
#[test]
fn images_fill_the_pixel_total_and_the_next_is_omitted() {
    let (mut d, _, layer, [_, embedded, ..]) = mixed();
    d.images.insert("limit".into(), ImageBlob::png(png(512, 384)));
    let mut ids: Vec<NodeId> = (0..16).map(|_| placed(&mut d, layer, "limit", (512, 384))).collect();
    ids.push(embedded);
    let (bytes, _) = encode_input_with(&d, &ids, &[InputKind::Image], usize::MAX).unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    let objects = v["objects"].as_array().unwrap();
    assert_eq!(objects.len(), 17);
    let given: usize = objects.iter().filter_map(|o| o.get("pixelsBase64")?.as_str()).map(str::len).sum();
    assert_eq!(given, MAX_INPUT_PIXELS_TOTAL);
    let omitted: Vec<bool> = objects.iter().map(|o| o["pixelsOmitted"] == json!(true)).collect();
    assert_eq!(omitted, [vec![false; 16], vec![true]].concat());
}

/// Type whose runs and paragraphs together fill [`MAX_INPUT_TEXT_TOTAL`] exactly is all given, and
/// type after it in paint order comes with `truncated`. With one byte more, the last type that
/// doesn't fit comes with `truncated` and what it leaves still goes to the type after it.
#[test]
fn type_fills_the_text_total_and_what_follows_is_truncated() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let (mut d, _, layer, _) = mixed();
    let place = |d: &mut Document, len: usize| {
        let t = TextObject::point(Point::new(0.0, 0.0), &"x".repeat(len), CharStyle::default());
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        d.insert(Some(layer), usize::MAX, n).unwrap()
    };
    let one = place(&mut d, 1);
    let o = encode_read_only(&d, d.node(one).unwrap()).unwrap();
    // Everything but the text itself, with the commas between runs and paragraphs and without
    // their brackets.
    let overhead: usize = ["runs", "paragraphs"].iter().map(|k| o["text"][k].to_string().len() - 2).sum::<usize>() - 1;
    let full = overhead + MAX_INPUT_TEXT;
    let count = MAX_INPUT_TEXT_TOTAL / full;
    let rest = MAX_INPUT_TEXT_TOTAL - count * full - overhead;
    assert!((1..=MAX_INPUT_TEXT).contains(&rest));
    for (filler, truncated) in [(rest, [false, true]), (rest + 1, [true, false])] {
        let mut ids: Vec<NodeId> = (0..count).map(|_| place(&mut d, MAX_INPUT_TEXT)).collect();
        ids.push(place(&mut d, filler));
        ids.push(one);
        let (bytes, _) = encode_input_with(&d, &ids, &[InputKind::Type], usize::MAX).unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        let objects = v["objects"].as_array().unwrap();
        assert_eq!(objects.len(), count + 2);
        assert!(objects[..count].iter().all(|o| o["truncated"] == json!(false)), "filler {filler}");
        assert_eq!([&objects[count]["truncated"], &objects[count + 1]["truncated"]], truncated.map(|t| json!(t)).each_ref(), "filler {filler}");
    }
}

/// A CMYK TIFF `w` × `h` pixels of no ink.
fn cmyk_blob(w: u32, h: u32) -> ImageBlob {
    let inks = vectorcraft_doc::cmyk::Inks::new(w, h, vec![0; (w * h * 4) as usize]).unwrap();
    ImageBlob::cmyk_tiff(&inks).unwrap()
}

/// `blob`, a little-endian TIFF, with its strip offset past the end of the file: its header still
/// reads and its pixels don't.
fn without_strips(blob: &ImageBlob) -> ImageBlob {
    let mut bytes = blob.bytes.to_vec();
    assert_eq!(&bytes[..2], b"II");
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let ifd = word(&bytes, 4);
    let count = usize::from(u16::from_le_bytes([bytes[ifd], bytes[ifd + 1]]));
    let entry = (0..count).map(|i| ifd + 2 + i * 12).find(|&e| bytes[e..e + 2] == 273u16.to_le_bytes()).unwrap();
    let past = (bytes.len() as u32 + 4096).to_le_bytes();
    bytes[entry + 8..entry + 12].copy_from_slice(&past);
    ImageBlob::png(bytes)
}

/// An image that can't be given isn't decoded: past the per-image limit, past what is left of the
/// total, once the total is used up, when its header disagrees with its object, and when it is
/// linked, a CMYK image as much as any other. One that fits is decoded once.
#[test]
fn an_image_that_cannot_be_given_is_not_decoded() {
    let (mut d, _, layer, [_, embedded, linked, ..]) = mixed();
    d.images.insert("big".into(), ImageBlob::png(png(1, 196_609)));
    d.images.insert("k".into(), cmyk_blob(2, 1));
    let big = placed(&mut d, layer, "big", (1, 196_609));
    let wrong = placed(&mut d, layer, "e", (3, 1));
    let cmyk = placed(&mut d, layer, "k", (2, 1));
    let cmyk_wrong = placed(&mut d, layer, "k", (3, 1));
    let within = |pixels: usize| Allowance { pixels, ..Allowance::FULL };
    for (id, left, omitted, decodes, what) in [
        (big, Allowance::FULL, true, 0, "past the per-image limit"),
        (embedded, within(11), true, 0, "past what is left of the total"),
        (embedded, within(0), true, 0, "the total used up"),
        (wrong, Allowance::FULL, true, 0, "another size than its object"),
        (linked, Allowance::FULL, true, 0, "linked"),
        (embedded, within(12), false, 1, "fits"),
        (cmyk, within(11), true, 0, "CMYK past what is left of the total"),
        (cmyk_wrong, Allowance::FULL, true, 0, "CMYK of another size than its object"),
        (cmyk, within(12), false, 1, "CMYK that fits"),
    ] {
        DECODES.with(|n| n.set(0));
        let (bytes, _) = encode_input_within(&d, &[id], &[InputKind::Image], None, left).unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["objects"][0]["pixelsOmitted"], json!(omitted), "{what}");
        assert_eq!(DECODES.with(|n| n.get()), decodes, "{what}");
    }
}

/// An image that reaches the decoder and fails takes its size from the total, a broken CMYK image
/// as much as a broken PNG: the next image doesn't fit what the broken one left.
#[test]
fn an_image_that_fails_to_decode_takes_from_the_total() {
    let (mut d, _, layer, [_, embedded, ..]) = mixed();
    let mut png_data = png(2, 1);
    let idat = png_data.windows(4).position(|w| w == b"IDAT").unwrap();
    png_data[idat + 6] ^= 0xFF;
    for (what, blob, expect_cmyk) in [("PNG", ImageBlob::png(png_data), false), ("CMYK", without_strips(&cmyk_blob(2, 1)), true)] {
        assert_eq!(blob.is_cmyk(), expect_cmyk, "{what}");
        d.images.insert("broken".into(), blob);
        let bad = placed(&mut d, layer, "broken", (2, 1));
        let omitted = |pixels: usize| {
            DECODES.with(|n| n.set(0));
            let left = Allowance { pixels, ..Allowance::FULL };
            let (bytes, _) = encode_input_within(&d, &[bad, embedded], &[InputKind::Image], None, left).unwrap();
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            (v["objects"][0]["pixelsOmitted"].clone(), v["objects"][1]["pixelsOmitted"].clone(), DECODES.with(|n| n.get()))
        };
        assert_eq!(omitted(12), (json!(true), json!(true), 1), "{what}: one decode fits 12 characters");
        assert_eq!(omitted(24), (json!(true), json!(false), 2), "{what}: the next image fits what is left");
    }
}

/// Runs in one paragraph keep their own leading: each run comes with its character attributes, and
/// the paragraph is one paragraph style.
#[test]
fn runs_in_one_paragraph_keep_their_own_leading() {
    use vectorcraft_doc::{CharStyle, TextObject, TextRun};
    let (mut d, _, layer, _) = mixed();
    let mut t = TextObject::point(Point::new(0.0, 0.0), "", CharStyle::default());
    let leading = CharStyle { leading: Some(14.0), ..CharStyle::default() };
    t.runs = vec![TextRun::new("a".to_string(), leading), TextRun::new("b".to_string(), CharStyle::default())];
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let id = d.insert(Some(layer), usize::MAX, n).unwrap();
    let o = encode_read_only(&d, d.node(id).unwrap()).unwrap();
    assert_eq!(o["text"]["runs"][0]["style"]["leading"], json!(14.0));
    assert_eq!((&o["text"]["runs"][1]["text"], &o["text"]["runs"][1]["style"]["leading"]), (&json!("b"), &Value::Null));
    assert_eq!(o["text"]["paragraphs"].as_array().unwrap().len(), 1);
}

/// The selection of `ids` with `anchors` and `segments` picked on some of them.
fn picking(ids: &[NodeId], anchors: &[(NodeId, &[(usize, usize)])], segments: &[(NodeId, &[(usize, usize)])]) -> Selection {
    let mut s = Selection::default();
    s.set(ids.iter().copied());
    s.anchors.extend(anchors.iter().map(|(id, a)| (*id, a.iter().copied().collect())));
    s.segments.extend(segments.iter().map(|(id, a)| (*id, a.iter().copied().collect())));
    s
}

/// Each object of the input given for `ids` with `selection`: its `selected`.
fn given_picks(d: &Document, ids: &[NodeId], selection: &Selection) -> Vec<Option<Value>> {
    let (bytes, _) = encode_input_picked(d, ids, &[], Some(selection), usize::MAX).unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    v["objects"].as_array().unwrap().iter().map(|o| o.get("selected").cloned()).collect()
}

/// An object with picked anchors or segments says which, by their numbers in its path; one selected
/// whole has no `selected`. The ends of a picked segment, which the selection holds with it, are not
/// given as picked anchors.
#[test]
fn an_input_says_which_anchors_and_segments_are_picked() {
    let (d, ids, _) = doc();
    // B: an anchor. C: the closing segment, whose ends are anchors 3 and 0, and anchor 1.
    let s = picking(&ids, &[(ids[1], &[(0, 2)]), (ids[2], &[(0, 0), (0, 1), (0, 3)])], &[(ids[2], &[(0, 3)])]);
    assert_eq!(
        given_picks(&d, &ids, &s),
        [None, Some(json!({"anchors": [[0, 2]], "segments": []})), Some(json!({"anchors": [[0, 1]], "segments": [[0, 3]]}))]
    );
    assert_eq!(encode_picked(d.node(ids[1]).unwrap(), Some(&s)).unwrap()["selected"], json!({"anchors": [[0, 2]], "segments": []}));
}

/// Picks the path doesn't have, as after an edit from outside, are left out: with none left the
/// object has no `selected`. An open path has no segment after its last anchor.
#[test]
fn picks_a_path_does_not_have_are_left_out() {
    let (mut d, ids, layer) = doc();
    let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(10.0, 50.0), Point::new(20.0, 50.0)], false));
    let n = Node::path(d.alloc_id(), line, Appearance::default());
    let open = d.insert(Some(layer), usize::MAX, n).unwrap();
    let s = picking(&[ids[0], ids[1], open], &[(ids[0], &[(0, 4), (1, 0)]), (ids[1], &[(0, 1), (7, 7)]), (open, &[(0, 0)])], &[(open, &[(0, 2)])]);
    assert_eq!(
        given_picks(&d, &[ids[0], ids[1], open], &s),
        [None, Some(json!({"anchors": [[0, 1]], "segments": []})), Some(json!({"anchors": [[0, 0]], "segments": []}))]
    );
}

/// The picks on a compound path's members are numbered as the subpaths of its one `path`, the
/// members' in order.
#[test]
fn picks_on_a_compound_member_are_numbered_in_the_compound_path() {
    let (mut d, _, layer) = doc();
    let two = PathData::new(square(0.0).subpaths.iter().chain(square(20.0).subpaths.iter()).cloned().collect());
    let first = Node::path(d.alloc_id(), two, Appearance::default());
    let second = Node::path(d.alloc_id(), square(40.0), Appearance::default());
    let (first_id, second_id) = (first.id, second.id);
    let compound = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(first), Arc::new(second)], rule: FillRule::EvenOdd });
    let id = d.insert(Some(layer), usize::MAX, compound).unwrap();
    let s = picking(&[id], &[(first_id, &[(1, 3)]), (second_id, &[(0, 1), (0, 2)])], &[(second_id, &[(0, 1)])]);
    assert_eq!(given_picks(&d, &[id], &s), [Some(json!({"anchors": [[1, 3]], "segments": [[2, 1]]}))]);
    // The numbers find the anchors in the path the object comes with.
    let o = encode(d.node(id).unwrap()).unwrap();
    assert_eq!(o["path"]["subpaths"][2]["anchors"][1]["p"], json!([50.0, 0.0]));
}

/// An object handed back with its `selected` changes nothing, and picks a plug-in makes up are
/// not read.
#[test]
fn picks_handed_back_change_nothing() {
    let (mut d, ids, _) = doc();
    let s = picking(&ids, &[(ids[0], &[(0, 1)])], &[]);
    let (bytes, _) = encode_input_picked(&d, &ids, &[], Some(&s), usize::MAX).unwrap();
    let before = d.clone();
    for made_up in [None, Some(json!({"anchors": [[9, 9]]})), Some(json!("all"))] {
        let mut v: Value = serde_json::from_slice(&bytes).unwrap();
        if let Some(m) = made_up {
            v["objects"][0]["selected"] = m;
        }
        let out = decode_json(v).unwrap();
        apply_output(&mut d, &ids, out, None, &keep).unwrap();
        assert!(d.layers == before.layers);
    }
}

/// The picks count toward the most bytes an input may be. An input that fits only without them has
/// none and says so, also when they are on an object before the one that has no room; one that
/// doesn't fit at all fails the run.
#[test]
fn picks_past_the_input_limit_are_omitted() {
    let (d, ids, _) = doc();
    let s = picking(&ids, &[(ids[0], &[(0, 0), (0, 1), (0, 2)])], &[]);
    let (bytes, _) = encode_input_picked(&d, &ids, &[], Some(&s), usize::MAX).unwrap();
    assert_eq!(encode_input_picked(&d, &ids, &[], Some(&s), bytes.len()).unwrap().0, bytes, "the exact size fits");
    let (under, _) = encode_input_picked(&d, &ids, &[], Some(&s), bytes.len() - 1).unwrap();
    let mut whole: Value = serde_json::from_slice(&encode_input(&d, &ids)).unwrap();
    whole["selectedOmitted"] = json!(true);
    assert_eq!(serde_json::from_slice::<Value>(&under).unwrap(), whole);
    // Never without picks and without saying so.
    let e = encode_input_picked(&d, &ids, &[], Some(&s), under.len() - 1).unwrap_err();
    assert!(matches!(&e, Error::Limit(m) if m == crate::runtime::SELECTION_TOO_LARGE), "{e}");
}

/// Picks don't take the room of an image's pixels: where only one of the two fits, the pixels are
/// given. Where the pixels don't fit without the picks either, the picks are given.
#[test]
fn picks_do_not_take_the_room_of_pixels() {
    let (mut d, ids, layer) = doc();
    // 1,600 bytes of pixels, far more than the picks take.
    d.images.insert("i".into(), ImageBlob::png(png(20, 20)));
    let image = image_node(&mut d, "i", (20, 20), None);
    let image = d.insert(Some(layer), usize::MAX, image).unwrap();
    let order = [ids[0], image];
    let s = picking(&order, &[(ids[0], &[(0, 0), (0, 1), (0, 2)])], &[]);
    let read = |capacity: usize| {
        let (bytes, _) = encode_input_picked(&d, &order, &[InputKind::Image], Some(&s), capacity).unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        (v["objects"][0].get("selected").is_some(), v["objects"][1].get("pixelsBase64").is_some(), v.get("selectedOmitted").is_some())
    };
    let (whole, _) = encode_input_with(&d, &order, &[InputKind::Image], usize::MAX).unwrap();
    assert_eq!(read(usize::MAX), (true, true, false));
    assert_eq!(read(whole.len() + PICKS_OMITTED.len()), (false, true, true));
    assert_eq!(read(whole.len() - 500), (true, false, false));
}

/// Each read-only object's place in the input holds that object, pixels included, and the input's
/// paths have no place. An output that echoes an object is compared with what that place holds; an
/// input that doesn't hold it refuses the output, as the host's own error rather than the
/// plug-in's.
#[test]
fn read_only_objects_are_read_from_their_place_in_the_input_and_fail_closed() {
    let (d, ids, _, [text, embedded, ..]) = mixed();
    let order = [ids[0], text, embedded];
    let (bytes, read_only) = encode_input_with(&d, &order, &InputKind::ALL, usize::MAX).unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(read_only.len(), 2);
    let at = |id: NodeId| serde_json::from_slice::<Value>(&bytes[read_only[&id].clone()]).unwrap();
    assert_eq!(at(text), v["objects"][1]);
    assert_eq!(at(embedded), v["objects"][2]);
    assert!(at(embedded)["pixelsBase64"].is_string());
    let echo = json!({"objects": [v["objects"][1], v["objects"][2]]}).to_string();
    assert!(decode_output_with(echo.as_bytes(), &bytes, &read_only).is_ok());
    let garbage = vec![b'x'; bytes.len()];
    for input in [garbage.as_slice(), b"not json", br#"{"objects":[]}"#, b"{}", b""] {
        let e = decode_output_with(echo.as_bytes(), input, &read_only).unwrap_err().to_string();
        assert!(!e.starts_with("plug-in"), "{e}");
    }
    // `{"id": …}` alone needs nothing from the input.
    let kept = json!({"objects": [{"id": text.0}, {"id": embedded.0}]}).to_string();
    assert!(decode_output_with(kept.as_bytes(), b"", &read_only).is_ok());
}

/// A path's effect parameters can nest deeper than the JSON reader goes. Checking the output reads
/// only the read-only objects from the input, so such a path beside one doesn't fail the run.
#[test]
fn a_path_nested_past_the_json_reader_beside_a_read_only_object_passes_the_check() {
    let (mut d, ids, _, [text, ..]) = mixed();
    let params = (0..200).fold(json!(1), |inner, _| json!([inner]));
    d.node_mut(ids[0]).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "x".into(), params, visible: true });
    let (bytes, read_only) = encode_input_with(&d, &[ids[0], text], &[InputKind::Type], usize::MAX).unwrap();
    assert!(serde_json::from_slice::<Value>(&bytes).is_err(), "the input is deeper than the reader goes");
    let echo = serde_json::from_slice::<Value>(&bytes[read_only[&text].clone()]).unwrap();
    let out = decode_output_with(json!({"objects": [echo]}).to_string().as_bytes(), &bytes, &read_only).unwrap();
    assert_eq!(out.objects.iter().filter(|o| o.kept).count(), 1);
}

/// A symbol instance comes with the symbol it shows and its transform, never its art; one whose
/// symbol the document lacks says so.
#[test]
fn declared_symbol_instance_keeps_identity_and_transform() {
    let (d, _, _, [.., star, ghost]) = mixed();
    let s = encode_read_only(&d, d.node(star).unwrap()).unwrap();
    assert_eq!((&s["type"], &s["symbolId"], &s["overrides"]), (&json!("symbolInstance"), &json!("Star"), &json!({})));
    assert_eq!(s["transform"], json!([1.0, 0.0, 0.0, 1.0, 100.0, 0.0]));
    assert!(s.get("missing").is_none() && s.get("path").is_none());
    let g = encode_read_only(&d, d.node(ghost).unwrap()).unwrap();
    assert_eq!((&g["symbolId"], &g["missing"]), (&json!("Gone"), &json!(true)));
}

/// Pixels and type count against totals over the whole input, in order: an image whose pixels
/// don't fit what the images before it left comes with `pixelsOmitted` (its size checked before it
/// is decoded), and type whose runs and paragraphs don't fit comes with `truncated`. The read-only
/// objects returned are the ones in the input.
#[test]
fn input_totals_cover_images_and_type_in_order() {
    let (mut d, _, layer, [text, embedded, ..]) = mixed();
    let copy = |d: &mut Document, id: NodeId| {
        let mut n = d.node(id).unwrap().clone();
        n.id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, n).unwrap()
    };
    let (text2, image2, image3) = (copy(&mut d, text), copy(&mut d, embedded), copy(&mut d, embedded));
    let one = encode_read_only(&d, d.node(text).unwrap()).unwrap();
    // The runs and paragraphs with the commas between them, without their brackets.
    let size: usize = ["runs", "paragraphs"].iter().map(|k| one["text"][k].to_string().len() - 2).sum();
    // A 2 × 1 image is 12 characters of base64: two fit 30, the third doesn't.
    let ids = [text, text2, embedded, image2, image3];
    let left = Allowance { pixels: 30, text: size, ..Allowance::FULL };
    let (bytes, read_only) = encode_input_within(&d, &ids, &InputKind::ALL, None, left).unwrap();
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    let objects = v["objects"].as_array().unwrap();
    assert_eq!(objects.len(), 5);
    let flags: Vec<&Value> = objects.iter().map(|o| if o["type"] == "type" { &o["truncated"] } else { &o["pixelsOmitted"] }).collect();
    assert_eq!(flags, [&json!(false), &json!(true), &json!(false), &json!(false), &json!(true)]);
    assert!(objects[1]["text"]["runs"].as_array().unwrap().is_empty() && objects[4].get("pixelsBase64").is_none());
    assert_eq!(objects[3]["pixelsBase64"], encode_read_only(&d, d.node(embedded).unwrap()).unwrap()["pixelsBase64"]);
    for o in objects {
        assert!(read_only.contains_key(&NodeId(o["id"].as_u64().unwrap())));
    }
    // Within the full totals every one of them is given.
    let (bytes, _) = encode_input_with(&d, &ids, &InputKind::ALL, usize::MAX).unwrap();
    let all = String::from_utf8(bytes).unwrap();
    assert!(!all.contains("\"pixelsOmitted\":true") && !all.contains("\"truncated\":true"), "{all}");
}

/// Every object counts toward the input's capacity in order, its id, bounds, transform and name
/// included: a symbol instance before type leaves the type less room, so text that fits the exact
/// size of the whole input comes with `truncated` one byte under it, and an image's pixels are
/// omitted the same way.
#[test]
fn object_fields_count_toward_the_input_capacity() {
    let (d, ids, _, [text, embedded, _, star, _]) = mixed();
    for (order, flag) in [([ids[0], star, text], "truncated"), ([ids[0], star, embedded], "pixelsOmitted")] {
        let (bytes, _) = encode_input_with(&d, &order, &InputKind::ALL, usize::MAX).unwrap();
        let (exact, _) = encode_input_with(&d, &order, &InputKind::ALL, bytes.len()).unwrap();
        assert_eq!(exact, bytes, "{flag}: the exact size fits");
        let (under, _) = encode_input_with(&d, &order, &InputKind::ALL, bytes.len() - 1).unwrap();
        let v: Value = serde_json::from_slice(&under).unwrap();
        assert_eq!(v["objects"][2][flag], json!(true), "{flag}: one byte under");
        assert!(under.len() < bytes.len() - 1, "{flag}");
    }
}

/// Type with fractional colors counts the bytes the input gives it: one byte under its exact size
/// it comes with `truncated`, not a limit.
#[test]
fn fractional_colors_count_as_the_input_writes_them() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let (mut d, ids, layer, _) = mixed();
    let style = CharStyle { fill: Paint::solid(Color::rgb(0.1, 0.2, 0.3)), ..CharStyle::default() };
    let t = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 0.0), "Hi", style))));
    let text = d.insert(Some(layer), usize::MAX, t).unwrap();
    let order = [ids[0], text];
    let (bytes, _) = encode_input_with(&d, &order, &[InputKind::Type], usize::MAX).unwrap();
    let (under, _) = encode_input_with(&d, &order, &[InputKind::Type], bytes.len() - 1).unwrap();
    let v: Value = serde_json::from_slice(&under).unwrap();
    assert_eq!(v["objects"][1]["truncated"], json!(true));
}

/// A read-only object whose fields other than its pixels and text alone don't fit what is left of
/// the input fails the run with a limit naming it and its size, rather than being left out.
#[test]
fn an_object_too_large_to_give_is_a_limit_naming_it() {
    let (mut d, ids, _, [_, _, linked, star, _]) = mixed();
    d.node_mut(linked).unwrap().name = Some("n".repeat(4096));
    let (fits, _) = encode_input_with(&d, &[ids[0], star], &InputKind::ALL, usize::MAX).unwrap();
    let order = [ids[0], star, linked];
    let e = encode_input_with(&d, &order, &InputKind::ALL, fits.len() + 4096).unwrap_err();
    assert!(matches!(e, Error::Limit(_)), "{e}");
    // Measured with `pixelsOmitted` false and a comma before it.
    let mut o = encode_read_only(&d, d.node(linked).unwrap()).unwrap();
    o["pixelsOmitted"] = json!(false);
    let size = o.to_string().len() + 1;
    assert_eq!(e.to_string(), format!("plug-in exceeded its memory budget (object {} needs {size} bytes of input, 4096 left)", linked.0));
    // A filter that doesn't list its kind is given the rest.
    let (bytes, read_only) = encode_input_with(&d, &order, &[InputKind::SymbolInstance], fits.len() + 4096).unwrap();
    assert_eq!((bytes, read_only.len()), (fits, 1));
}

/// A path or compound path that doesn't fit what is left of the input fails the run with the limit
/// the runtime gives an input past its share, before anything after it is written; the exact size
/// still fits.
#[test]
fn a_path_past_the_input_capacity_is_the_runtime_limit() {
    let (d, ids, _, [text, ..]) = mixed();
    let (bytes, _) = encode_input_with(&d, &ids, &[], usize::MAX).unwrap();
    assert_eq!(encode_input_with(&d, &ids, &[], bytes.len()).unwrap().0, bytes, "the exact size fits");
    let e = encode_input_with(&d, &[ids[0], ids[1], ids[2], text], &[InputKind::Type], bytes.len() - 1).unwrap_err();
    assert_eq!(e.to_string(), "plug-in exceeded its memory budget (the selection is too large to hand over)");
}

/// An output lists at most [`MAX_OBJECTS`] objects and must return every read-only one, so an input
/// with more read-only objects than that is a limit; exactly that many are given.
#[test]
fn more_read_only_objects_than_an_output_lists_is_a_limit() {
    let (mut d, _, layer, [.., ghost]) = mixed();
    let mut ids = vec![ghost];
    for _ in 1..MAX_OBJECTS {
        let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Gone".into(), xf: Affine::IDENTITY });
        ids.push(d.insert(Some(layer), usize::MAX, n).unwrap());
    }
    let (_, read_only) = encode_input_with(&d, &ids, &[InputKind::SymbolInstance], usize::MAX).unwrap();
    assert_eq!(read_only.len(), MAX_OBJECTS);
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Gone".into(), xf: Affine::IDENTITY });
    ids.push(d.insert(Some(layer), usize::MAX, n).unwrap());
    let e = encode_input_with(&d, &ids, &[InputKind::SymbolInstance], usize::MAX).unwrap_err();
    assert_eq!(e.to_string(), format!("plug-in exceeded its object budget (more than {MAX_OBJECTS} read-only objects)"));
    // A filter that doesn't list the kind is given none of them.
    assert!(encode_input_with(&d, &ids, &[], usize::MAX).unwrap().1.is_empty());
}

/// Objects that clip a clip group are left out, and so are those inside a group that clips one;
/// those it clips are given. This covers a filter that lists no `inputs` too.
#[test]
fn objects_that_clip_a_clip_group_are_not_inputs() {
    let (mut d, _, layer, [text, embedded, ..]) = mixed();
    let (t, e) = (Arc::new(d.node(text).unwrap().clone()), Arc::new(d.node(embedded).unwrap().clone()));
    let mut copy = |n: &Arc<Node>| {
        let mut c = (**n).clone();
        c.id = d.alloc_id();
        Arc::new(c)
    };
    let (t_source, e_source, t_inner, e_inner, t_clipped) = (copy(&t), copy(&e), copy(&t), copy(&e), copy(&t));
    let inner = Node::group(d.alloc_id(), vec![t_inner.clone(), e_inner.clone()]);
    let mut by_group = Node::group(d.alloc_id(), vec![Arc::new(inner), t_clipped.clone()]);
    by_group.set_clips(true);
    let mut by_type = Node::group(d.alloc_id(), vec![t_source.clone(), e_source.clone()]);
    by_type.set_clips(true);
    let by_group = d.insert(Some(layer), usize::MAX, by_group).unwrap();
    let by_type = d.insert(Some(layer), usize::MAX, by_type).unwrap();
    let path = |d: &mut Document, x: f64| Arc::new(Node::path(d.alloc_id(), square(x), Appearance::default()));
    let (part, clipped_by_compound, in_source, clipped_by_paths) = (path(&mut d, 0.0), path(&mut d, 10.0), path(&mut d, 20.0), path(&mut d, 30.0));
    let compound = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![part], rule: FillRule::NonZero });
    let mut by_compound = Node::group(d.alloc_id(), vec![Arc::new(compound), clipped_by_compound.clone()]);
    by_compound.set_clips(true);
    let source = Node::group(d.alloc_id(), vec![in_source]);
    let mut by_paths = Node::group(d.alloc_id(), vec![Arc::new(source), clipped_by_paths.clone()]);
    by_paths.set_clips(true);
    let by_compound = d.insert(Some(layer), usize::MAX, by_compound).unwrap();
    let by_paths = d.insert(Some(layer), usize::MAX, by_paths).unwrap();
    // The clipping paths below the art they clip, and above it.
    let mut above = d.clone();
    above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    for (d, at) in [(&d, 0), (&above, 1)] {
        for group in [by_type, by_group, by_compound, by_paths] {
            assert_eq!(d.node(group).unwrap().clipping_path_index(), Some(at));
        }
        let ids = |list: &[NodeId]| filter_targets_with(d, list, &InputKind::ALL);
        assert_eq!(ids(&[by_type]), [e_source.id], "the type clips; the image is clipped");
        assert_eq!(ids(&[by_group]), [t_clipped.id], "the group's type and image clip");
        assert_eq!(ids(&[by_compound]), [clipped_by_compound.id], "the compound path clips");
        assert_eq!(ids(&[by_paths]), [clipped_by_paths.id], "the group's path clips");
        assert_eq!(filter_targets(d, &[by_compound]), [clipped_by_compound.id], "a filter without inputs");
        assert_eq!(filter_targets(d, &[by_paths]), [clipped_by_paths.id], "a filter without inputs");
    }
}

/// A TIFF with more strips and planes than the decoder can count comes as `"unknown"`, without its
/// pixels, and never reaches the decoder.
#[test]
fn a_tiff_too_large_to_count_is_unknown_and_has_no_pixels() {
    let entries: [(u16, u16, u32); 9] =
        [(256, 4, 1), (257, 4, 1 << 31 | 1), (258, 3, 8), (262, 3, 1), (273, 4, 0), (277, 3, 2), (278, 4, 1), (279, 4, 0), (284, 3, 2)];
    let mut tiff = b"II*\0\x08\0\0\0".to_vec();
    tiff.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
    for (tag, ty, v) in entries {
        tiff.extend(tag.to_le_bytes());
        tiff.extend(ty.to_le_bytes());
        tiff.extend(1u32.to_le_bytes());
        tiff.extend(v.to_le_bytes());
    }
    tiff.extend([0; 4]);
    let (mut d, _, layer, _) = mixed();
    d.images.insert("big".into(), ImageBlob::new("image/tiff", tiff));
    let big = image_node(&mut d, "big", (1, 1), None);
    let big = d.insert(Some(layer), usize::MAX, big).unwrap();
    let (bytes, _) = encode_input_with(&d, &[big], &[InputKind::Image], usize::MAX).unwrap();
    let input: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(input["objects"][0]["colorMode"], "unknown");
    assert_eq!(input["objects"][0]["pixelsOmitted"], true);
}

/// A field a plug-in adds to a read-only object is named in the refusal with its control and
/// direction characters escaped, and cut short.
#[test]
fn a_changed_field_is_named_escaped_and_short() {
    let (d, _, layer, [text, ..]) = mixed();
    let targets = filter_targets_with(&d, &[layer], &[InputKind::Type]);
    let (bytes, read_only) = encode_input_with(&d, &targets, &[InputKind::Type], usize::MAX).unwrap();
    let mut v: Value = serde_json::from_slice(&bytes).unwrap();
    let at = v["objects"].as_array().unwrap().iter().position(|o| o["id"] == json!(text.0)).unwrap();
    let key = format!("\u{202E}{}", "k".repeat(500));
    v["objects"][at][key.as_str()] = json!(1);
    let e = decode_output_with(v.to_string().as_bytes(), &bytes, &read_only).unwrap_err().to_string();
    let shown = e.split('\'').nth(1).unwrap_or_default();
    assert!(!e.contains('\u{202E}') && shown.starts_with("\\u{202E}kkk") && shown.ends_with('…'), "{e}");
    assert_eq!(shown.chars().count(), crate::permissions::MAX_SHOWN_FIELD, "{e}");
}

/// A filter given read-only objects returns each one as `{"id": …}` or exactly as given (numbers by
/// value; an image may leave out its `opacity`), and they stay as they are, new objects listed
/// after one going just above it. Any change,
/// an object left out or listed twice, and a new object of such a kind are refused before anything
/// changes.
#[test]
fn read_only_kind_field_and_omission_refuse() {
    let (mut d, ids, layer, [text, embedded, linked, star, ghost]) = mixed();
    let targets = filter_targets_with(&d, &[layer], &InputKind::ALL);
    let (bytes, read_only) = encode_input_with(&d, &targets, &InputKind::ALL, usize::MAX).unwrap();
    assert_eq!(read_only.len(), 5);
    let input: Value = serde_json::from_slice(&bytes).unwrap();
    let before = d.clone();
    let out = decode_output_with(&bytes, &bytes, &read_only).unwrap();
    assert_eq!(out.objects.iter().filter(|o| o.kept).count(), 5);
    apply_output(&mut d, &targets, out.objects, None, &keep).unwrap();
    assert_eq!(d, before, "an exact echo changes nothing");
    // A filter that doesn't list `inputs` could never hand them back.
    assert!(decode_output(&bytes).is_err());
    // Numbers written another way are the same numbers.
    let mut echo = input.clone();
    echo["objects"][3]["transform"] = json!([1, 0, 0, 1, 5, 50]);
    assert!(decode_output_with(echo.to_string().as_bytes(), &bytes, &read_only).is_ok());
    // An image without `opacity`, as plug-in API level 2 gave it, is the image as given.
    let mut echo = input.clone();
    for i in [4, 5] {
        assert_eq!(echo["objects"][i]["type"], json!("image"));
        echo["objects"][i].as_object_mut().unwrap().remove("opacity");
    }
    let out = decode_output_with(echo.to_string().as_bytes(), &bytes, &read_only).unwrap();
    assert_eq!(out.objects.iter().filter(|o| o.kept).count(), 5);
    // So is an id written as a float; a fractional one names no object.
    let id = input["objects"][3]["id"].as_u64().unwrap();
    let mut echo = input.clone();
    echo["objects"][3]["id"] = json!(id as f64);
    let out = decode_output_with(echo.to_string().as_bytes(), &bytes, &read_only).unwrap();
    assert_eq!(out.objects.iter().filter(|o| o.kept).count(), 5);
    echo["objects"][3]["id"] = json!(id as f64 + 0.5);
    assert!(decode_output_with(echo.to_string().as_bytes(), &bytes, &read_only).is_err());
    // `{"id"}` alone keeps it; the paths left out are deleted and a new path goes above the type.
    let ro = |id: NodeId| json!({"id": id.0});
    let out = json!({"objects": [ro(text), {"name": "new", "path": square(0.0)}, ro(embedded), ro(linked), ro(star), ro(ghost)]});
    let made =
        apply_output(&mut d, &targets, decode_output_with(out.to_string().as_bytes(), &bytes, &read_only).unwrap().objects, None, &keep).unwrap();
    assert_eq!(names(&d, layer), ["?", "?", "T", "new", "E", "L", "S", "G"]);
    assert_eq!(made.len(), 6);
    assert!(ids.iter().all(|id| d.node(*id).is_none()));
    assert_eq!(d.node(text), before.node(text), "the type is as it was");
    // Refused, naming the object and the field.
    let t = text.0;
    let changed = |f: &dyn Fn(&mut Value)| {
        let mut v = input.clone();
        f(&mut v);
        v
    };
    for (out, says) in [
        (
            changed(&|v| v["objects"][3]["text"]["runs"][0]["text"] = json!("Bye")),
            format!("objects[3] (id {t}): read-only field 'text.runs[0].text' changed"),
        ),
        (changed(&|v| v["objects"][3]["type"] = json!("path")), format!("(id {t}): read-only field 'type' changed")),
        (changed(&|v| v["objects"][3]["opacity"] = json!(0.5)), format!("(id {t}): read-only field 'opacity' changed")),
        (changed(&|v| v["objects"][3]["transform"][4] = json!(6)), format!("(id {t}): read-only field 'transform[4]' changed")),
        (
            changed(&|v| {
                v["objects"][4].as_object_mut().unwrap().remove("pixelsBase64");
            }),
            format!("(id {}): read-only field 'pixelsBase64' changed", embedded.0),
        ),
        (changed(&|v| v["objects"][6]["symbolId"] = json!("Moon")), format!("(id {}): read-only field 'symbolId' changed", star.0)),
        (
            changed(&|v| {
                v["objects"].as_array_mut().unwrap().remove(3);
            }),
            format!("objects (id {t}): a read-only object was left out"),
        ),
        (changed(&|v| v["objects"].as_array_mut().unwrap().push(json!({"id": ghost.0}))), format!("objects[8] (id {}): is listed twice", ghost.0)),
        (
            changed(&|v| v["objects"].as_array_mut().unwrap().push(json!({"type": "type", "path": square(0.0)}))),
            "`type` must be \"path\" or \"compound\"".to_string(),
        ),
    ] {
        let e = decode_output_with(out.to_string().as_bytes(), &bytes, &read_only).unwrap_err().to_string();
        assert!(e.contains(&says), "{says}: {e}");
    }
    // Writing one or leaving one out is refused when applying too, whatever decoded the output.
    let mut d = before.clone();
    let write = vec![OutObject { id: Some(text), name: Some("Renamed".into()), ..OutObject::default() }];
    let e = apply_output(&mut d, &[text], write, None, &keep).unwrap_err().to_string();
    assert!(e.contains("is read-only"), "{e}");
    let e = apply_output(&mut d, &[text], vec![], None, &keep).unwrap_err().to_string();
    assert!(e.contains("a read-only object was left out"), "{e}");
    assert_eq!(d, before);
}

/// [`mixed`] with a second symbol, "Moon", and its targets and input for a filter that reads and may
/// change every kind.
fn writable() -> (Document, Vec<NodeId>, Vec<u8>, ReadOnlySpans, [NodeId; 5]) {
    let (mut d, _, layer, extra) = mixed();
    let art = Arc::new(Node::path(d.alloc_id(), square(5.0), Appearance::default()));
    d.symbols.push(vectorcraft_doc::Symbol { name: "Moon".into(), art, dynamic: false });
    let targets = filter_targets_with(&d, &[layer], &InputKind::ALL);
    let (bytes, read_only) = encode_input_with(&d, &targets, &InputKind::ALL, usize::MAX).unwrap();
    (d, targets, bytes, read_only, extra)
}

#[test]
fn typed_filter_deletion_requires_an_explicit_scoped_input_and_declared_kind() {
    let (mut doc, targets, bytes, read_only, [text, embedded, linked, star, ghost]) = writable();
    let retained = |id: NodeId| json!({"id": id.0});
    let remove = |id: NodeId| json!({"id": id.0, "delete": true});
    let decode =
        |output: Value, deletes: &[InputKind]| decode_output_with_typed_edits(output.to_string().as_bytes(), &bytes, &read_only, &[], deletes);
    let all = &InputKind::ALL;
    for (entry, deletes, reason) in [
        (Some(remove(text)), &[][..], "not listed in `deleteInputs`"),
        (None, &all[..], "a read-only object was left out"),
        (Some(remove(NodeId(u64::MAX))), &all[..], "id of a typed input object"),
        (Some(remove(targets[0])), &all[..], "id of a typed input object"),
        (Some(json!({"id": text.0, "delete": false})), &all[..], "`delete: true`"),
        (Some(json!({"id": text.0, "delete": true, "name": "Both"})), &all[..], "`delete: true`"),
    ] {
        let mut objects = vec![retained(embedded), retained(linked), retained(star), retained(ghost)];
        objects.extend(entry);
        let err = decode(json!({"objects": objects}), deletes).unwrap_err().to_string();
        assert!(err.contains(reason), "{err}");
    }
    let repeated = json!({"objects": [remove(text), retained(text), retained(embedded), retained(linked), retained(star), retained(ghost)]});
    assert!(decode(repeated, all).unwrap_err().to_string().contains("listed twice"));

    let output = json!({"objects": [remove(text), remove(embedded), retained(linked), remove(star), retained(ghost)]});
    let out = decode(output, all).unwrap();
    let mut changed = doc.clone();
    changed.node_mut(text).unwrap().locked = true;
    let before = changed.clone();
    let err = apply_output(&mut changed, &targets, out.objects.clone(), None, &keep).unwrap_err().to_string();
    assert!(err.contains("can no longer be deleted"), "{err}");
    assert_eq!(changed, before);

    assert_eq!(apply_output(&mut doc, &targets, out.objects, None, &keep).unwrap(), [linked, ghost]);
    for removed in [text, embedded, star] {
        assert!(doc.node(removed).is_none());
    }
    for kept in [linked, ghost] {
        assert!(doc.node(kept).is_some());
    }
}

#[test]
fn explicitly_deleted_inputs_keep_their_position_for_new_output_objects() {
    let (mut doc, ids, base_layer, [text, ..]) = mixed();
    let layer = doc.add_layer(Some("Other"));
    let mut anchor = doc.node(text).unwrap().clone();
    anchor.id = doc.alloc_id();
    let text = doc.insert(Some(layer), usize::MAX, anchor).unwrap();
    let source = ids[0];
    let targets = [source, text];
    let (bytes, spans) = encode_input_with(&doc, &targets, &[InputKind::Type], usize::MAX).unwrap();

    let out = json!({"objects": [
        {"id": source.0},
        {"id": text.0, "delete": true},
        {"name": "Replacement", "path": square(0.0)}
    ]});
    let out = decode_output_with_typed_edits(out.to_string().as_bytes(), &bytes, &spans, &[], &[InputKind::Type]).unwrap();
    let selected = apply_output(&mut doc, &targets, out.objects, None, &keep).unwrap();
    assert_eq!(selected.len(), 2);
    assert_eq!(selected[0], source);
    assert!(doc.node(text).is_none());
    assert_eq!(doc.layer_of(source), Some(base_layer));
    assert_eq!(doc.layer_of(selected[1]), Some(layer));
    assert_eq!(names(&doc, layer), ["Replacement"]);
}

/// Decodes `out` for [`writable`]'s input with `writes` and applies it to `d`.
fn write_out(
    d: &mut Document,
    targets: &[NodeId],
    bytes: &[u8],
    read_only: &ReadOnlySpans,
    writes: &[InputKind],
    out: &Value,
) -> Result<Vec<NodeId>> {
    let out = decode_output_writing(out.to_string().as_bytes(), bytes, read_only, writes)?;
    apply_output(d, targets, out.objects, None, &keep)
}

/// A filter that may write type, images and symbol instances changes type's runs and character
/// attributes, an image's transform and opacity, and the symbol and transform of an instance,
/// with entries that give only the fields they change. What it writes reads back the same. An
/// exact echo, `{"id": …}` alone and fields given as they were (numbers by value) change nothing.
#[test]
fn writable_kinds_take_type_runs_image_placement_and_instance_symbols() {
    use vectorcraft_doc::{CharStyle, ParaStyle};
    let (mut d, targets, bytes, read_only, [text, embedded, linked, star, ghost]) = writable();
    let before = d.clone();
    let all = &InputKind::ALL;
    let echo = decode_output_writing(&bytes, &bytes, &read_only, all).unwrap();
    assert!(echo.objects.iter().all(|o| o.edit.is_none()));
    apply_output(&mut d, &targets, echo.objects, None, &keep).unwrap();
    assert_eq!(d, before, "an exact echo changes nothing");
    let ro = |id: NodeId| json!({"id": id.0});
    let paths: Vec<Value> = targets.iter().filter(|id| !read_only.contains_key(id)).map(|id| ro(*id)).collect();
    let with = |entries: Vec<Value>| {
        let objects = [paths.clone(), entries].concat();
        json!({ "objects": objects })
    };
    let same = with(vec![
        json!({"id": text.0, "transform": [1, 0, 0, 1, 5, 50], "name": "T"}),
        json!({"id": embedded.0, "opacity": 1}),
        ro(linked),
        json!({"id": star.0, "symbolId": "Star"}),
        ro(ghost),
    ]);
    let out = decode_output_writing(same.to_string().as_bytes(), &bytes, &read_only, all).unwrap();
    assert!(out.objects.iter().all(|o| o.edit.is_none()));
    assert_eq!(out.objects.iter().filter(|o| o.kept).count(), 5, "fields given as they were change nothing");
    // The changes, each entry giving only what it changes.
    let big = CharStyle { size: 24.0, ..CharStyle::default() };
    let runs = json!([{"text": "Bye\n", "style": CharStyle::default()}, {"text": "now", "style": big}]);
    let out = with(vec![
        json!({"id": text.0, "name": "Renamed", "text": {"runs": runs}}),
        json!({"id": embedded.0, "transform": [1, 0, 0, 1, 10, 20], "opacity": 0.5}),
        ro(linked),
        json!({"id": star.0, "symbolId": "Moon", "transform": [1, 0, 0, 1, 50, 0]}),
        ro(ghost),
    ]);
    let made = write_out(&mut d, &targets, &bytes, &read_only, all, &out).unwrap();
    assert_eq!(made.len(), targets.len());
    let node = |id: NodeId| d.node(id).unwrap().clone();
    let NodeKind::Text(t) = &node(text).kind else { panic!("type") };
    assert_eq!((t.plain_text().as_str(), t.runs[1].style.size), ("Bye\nnow", 24.0));
    assert_eq!(t.para_at(1).space_before, 6.0, "paragraphs keep their styles");
    assert_eq!(t.para_at(0), &ParaStyle::default());
    assert_eq!(node(text).name.as_deref(), Some("Renamed"));
    let NodeKind::Image(im) = &node(embedded).kind else { panic!("image") };
    assert_eq!((im.xf, node(embedded).opacity), (Affine::new([1.0, 0.0, 0.0, 1.0, 10.0, 20.0]), 0.5));
    assert_eq!(node(star).kind, NodeKind::SymbolInstance { symbol: "Moon".into(), xf: Affine::translate((50.0, 0.0)) });
    for id in [linked, ghost] {
        assert_eq!(d.node(id), before.node(id), "objects returned by id stay as they were");
    }
    // Read again, the changed objects give what was written.
    let read = |id: NodeId| encode_read_only(&d, d.node(id).unwrap()).unwrap();
    assert_eq!(read(text)["text"]["runs"], runs);
    assert_eq!((&read(embedded)["transform"], &read(embedded)["opacity"]), (&json!([1.0, 0.0, 0.0, 1.0, 10.0, 20.0]), &json!(0.5)));
    assert_eq!((&read(star)["symbolId"], &read(star)["transform"]), (&json!("Moon"), &json!([1.0, 0.0, 0.0, 1.0, 50.0, 0.0])));
    assert!(read(star).get("missing").is_none());
    // An instance of a symbol the document lacks can point to one it has.
    let mut d = before.clone();
    let out = with(vec![ro(text), ro(embedded), ro(linked), ro(star), json!({"id": ghost.0, "symbolId": "Star"})]);
    write_out(&mut d, &targets, &bytes, &read_only, all, &out).unwrap();
    assert!(matches!(&d.node(ghost).unwrap().kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Star"));
}

/// An entry that changes a field its kind can't change, a kind the manifest doesn't list in
/// `writes`, or gives a value out of range is refused naming the object and the field, before
/// anything changes.
#[test]
fn bad_writes_are_refused_naming_the_object_and_the_field() {
    use vectorcraft_doc::CharStyle;
    let (d, targets, bytes, read_only, [text, embedded, linked, star, ghost]) = writable();
    let input: Value = serde_json::from_slice(&bytes).unwrap();
    let at = |id: NodeId| input["objects"].as_array().unwrap().iter().position(|o| o["id"] == json!(id.0)).unwrap();
    let style = serde_json::to_value(CharStyle::default()).unwrap();
    let styled = |f: &dyn Fn(&mut Value)| {
        let mut s = style.clone();
        f(&mut s);
        json!([{"text": "Hi\nthere", "style": s}])
    };
    let (t, e, l, s) = (text.0, embedded.0, linked.0, star.0);
    let (ti, ei, si) = (at(text), at(embedded), at(star));
    let cases: Vec<(NodeId, Value, &[InputKind], String)> = vec![
        (text, json!({"text": {"kind": "area"}}), &InputKind::ALL, format!("objects[{ti}] (id {t}): read-only field 'text.kind' changed")),
        (text, json!({"text": {"x": 1}}), &InputKind::ALL, format!("(id {t}): read-only field 'text.x' changed")),
        (text, json!({"bounds": [0, 0, 1, 1]}), &InputKind::ALL, format!("(id {t}): read-only field 'bounds[0]' changed")),
        (text, json!({"opacity": 0.5}), &InputKind::ALL, format!("(id {t}): read-only field 'opacity' changed")),
        (text, json!({"text": {"runs": []}}), &InputKind::ALL, "text.runs: type needs at least one run".into()),
        (
            text,
            json!({"text": {"runs": styled(&|s| s["fontSzie"] = json!(9))}}),
            &InputKind::ALL,
            "text.runs[0].style: unknown key 'fontSzie'".into(),
        ),
        (
            text,
            json!({"text": {"runs": styled(&|s| s["size"] = json!(5000))}}),
            &InputKind::ALL,
            "text.runs[0].style.size: `size` must be from 0.1 to 1296".into(),
        ),
        (
            text,
            json!({"text": {"runs": styled(&|s| s["warichuCharsBefore"] = json!(2.5))}}),
            &InputKind::ALL,
            "text.runs[0].style.warichuCharsBefore: `warichuCharsBefore` must be a whole number from 1 to 10".into(),
        ),
        (
            text,
            json!({"text": {"runs": styled(&|s| s["warichuLines"] = json!(-1))}}),
            &InputKind::ALL,
            "text.runs[0].style.warichuLines: `warichuLines` must be a whole number from 1 to 6".into(),
        ),
        (text, json!({"text": {"runs": styled(&|s| s["size"] = json!("big"))}}), &InputKind::ALL, "text.runs[0].style:".into()),
        (
            text,
            json!({"text": {"runs": styled(&|s| s["font_family"] = json!(" "))}}),
            &InputKind::ALL,
            "font_family: must be 1-256 printable characters".into(),
        ),
        (
            text,
            json!({"text": {"runs": styled(&|s| s["font_family"] = json!(format!(" {}", "a".repeat(256))))}}),
            &InputKind::ALL,
            "font_family: must be 1-256 printable characters".into(),
        ),
        (
            text,
            json!({"text": {"runs": styled(&|s| s["fill"] = json!({"type": "solid", "color": s["fill"]["color"], "tintt": 0.5}))}}),
            &InputKind::ALL,
            "text.runs[0].style.fill: unknown key 'tintt'".into(),
        ),
        (
            text,
            json!({"text": {"runs": styled(&|s| s["stroke"] = json!({"type": "none", "pattern": "Dots"}))}}),
            &InputKind::ALL,
            "text.runs[0].style.stroke: unknown key 'pattern'".into(),
        ),
        (
            text,
            json!({"text": {"runs": [{"text": "A\nB\nC", "style": style}], "paragraphs": input["objects"][at(text)]["text"]["paragraphs"]}}),
            &InputKind::ALL,
            "text.paragraphs: expected 3 paragraph styles, one per paragraph".into(),
        ),
        (text, json!({"text": {"runs": [{"text": "Hi", "style": style, "color": 1}]}}), &InputKind::ALL, "text.runs[0]: unknown key 'color'".into()),
        (text, json!({"text": 5}), &InputKind::ALL, format!("objects[{ti}] (id {t}): `text` must be an object")),
        (text, json!({"text": {"runs": [{"text": 5, "style": style}]}}), &InputKind::ALL, "text.runs[0]: `text` must be a string".into()),
        (text, json!({"text": {"runs": [{"text": "Hi", "style": 5}]}}), &InputKind::ALL, "text.runs[0]: `style` must be an object".into()),
        (text, json!({"text": {"paragraphs": [5, {}]}}), &InputKind::ALL, "text: `paragraphs[0]` must be an object".into()),
        (text, json!({"text": {"paragraphs": [{"spaceBefor": 1}, {}]}}), &InputKind::ALL, "text.paragraphs[0]: unknown key 'spaceBefor'".into()),
        (
            text,
            json!({"text": {"paragraphs": [{"hyphenation": {"wordLongerThen": 3}}, {}]}}),
            &InputKind::ALL,
            "text.paragraphs[0].hyphenation: unknown key 'wordLongerThen'".into(),
        ),
        (
            text,
            json!({"text": {"paragraphs": [{"justification": {"wordSpacng": [80, 100, 133]}}, {}]}}),
            &InputKind::ALL,
            "text.paragraphs[0].justification: unknown key 'wordSpacng'".into(),
        ),
        (
            text,
            json!({"text": {"paragraphs": [{}, {"tabs": [{"position": 36}, {"position": 72, "aling": "center"}]}]}}),
            &InputKind::ALL,
            "text.paragraphs[1].tabs[1]: unknown key 'aling'".into(),
        ),
        (text, json!({"text": {"paragraphs": [{"list": {"levl": 2}}, {}]}}), &InputKind::ALL, "text.paragraphs[0].list: unknown key 'levl'".into()),
        (
            text,
            json!({"text": {"runs": styled(&|s| s["stroke_dash"] = json!({"pattern": [2, 2], "ofset": 1}))}}),
            &InputKind::ALL,
            "text.runs[0].style.stroke_dash: unknown key 'ofset'".into(),
        ),
        (
            text,
            json!({"text": {"runs": [{"text": "Hi\u{FFFC}", "style": style}]}}),
            &InputKind::ALL,
            "holds the character of an inline graphic".into(),
        ),
        (text, json!({"text": {"paragraphs": [{}]}}), &InputKind::ALL, "text.paragraphs: expected 2 paragraph styles, one per paragraph".into()),
        (text, json!({"transform": [1, 0, 0, 0, 0, 0]}), &InputKind::ALL, format!("objects[{ti}] (id {t}).transform: flattens the object")),
        (text, json!({"transform": [1, 0, 0, 1, 1e9, 0]}), &InputKind::ALL, "transform: a number is out of range".into()),
        (text, json!({"transform": [1, 0, null, 0, 1, 10, 20]}), &InputKind::ALL, "transform: must be a list of 6 numbers".into()),
        (text, json!({"transform": [1, 0, 0, 1, 10]}), &InputKind::ALL, "transform: must be a list of 6 numbers".into()),
        (text, json!({"transform": [1, 0, 0, 1]}), &InputKind::ALL, "transform: must be a list of 6 numbers".into()),
        (embedded, json!({"pixelSize": [3, 1]}), &InputKind::ALL, format!("(id {e}): read-only field 'pixelSize[0]' changed")),
        (embedded, json!({"opacity": 2}), &InputKind::ALL, format!("objects[{ei}] (id {e}).opacity: must be a number from 0 to 1")),
        (embedded, json!({"opacity": "half"}), &InputKind::ALL, "opacity: must be a number from 0 to 1".into()),
        (linked, json!({"linked": false}), &InputKind::ALL, format!("(id {l}): read-only field 'linked' changed")),
        (embedded, json!({"opacity": 0.5}), &[InputKind::Type, InputKind::SymbolInstance], format!("(id {e}): read-only field 'opacity' changed")),
        (
            star,
            json!({"symbolId": "Nowhere"}),
            &InputKind::ALL,
            format!("objects[{si}] (id {s}).symbolId: 'Nowhere' is not a symbol in this document"),
        ),
        (star, json!({"symbolId": 7}), &InputKind::ALL, "symbolId: must be the name of a symbol".into()),
        (star, json!({"overrides": {"a": 1}}), &InputKind::ALL, format!("(id {s}): read-only field 'overrides.a' changed")),
        (ghost, json!({"missing": false}), &InputKind::ALL, "read-only field 'missing' changed".into()),
        (star, json!({"symbolId": "Moon"}), &[InputKind::Type], format!("(id {s}): read-only field 'symbolId' changed")),
    ];
    for (id, entry, writes, says) in cases {
        let mut out = input.clone();
        let mut e = entry.clone();
        e["id"] = json!(id.0);
        out["objects"][at(id)] = e;
        let mut doc = d.clone();
        let err = write_out(&mut doc, &targets, &bytes, &read_only, writes, &out).unwrap_err().to_string();
        assert!(err.contains(&says), "{entry}: {says}: {err}");
        assert_eq!(doc, d, "{entry}: nothing changed");
    }
    // Leaving a writable object out is still refused: it isn't deleted.
    let mut out = input.clone();
    out["objects"].as_array_mut().unwrap().remove(at(star));
    let e = write_out(&mut d.clone(), &targets, &bytes, &read_only, &InputKind::ALL, &out).unwrap_err().to_string();
    assert!(e.contains(&format!("objects (id {s}): a read-only object was left out")), "{e}");
}

/// The text a filter writes to one type object is held to [`MAX_INPUT_TEXT`] bytes and
/// [`MAX_INPUT_RUNS`] runs and paragraphs, as the text it is given; type given as `truncated`
/// keeps its text, though it can still move.
#[test]
fn written_text_is_held_to_the_input_limits_and_truncated_type_keeps_its_text() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let (mut d, _, layer, [text, ..]) = mixed();
    let long = Node::new(
        d.alloc_id(),
        NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 0.0), &"x".repeat(MAX_INPUT_TEXT + 1), CharStyle::default()))),
    );
    let long = d.insert(Some(layer), usize::MAX, long).unwrap();
    let targets = filter_targets_with(&d, &[layer], &[InputKind::Type]);
    let (bytes, read_only) = encode_input_with(&d, &targets, &[InputKind::Type], usize::MAX).unwrap();
    let input: Value = serde_json::from_slice(&bytes).unwrap();
    let at = |id: NodeId| input["objects"].as_array().unwrap().iter().position(|o| o["id"] == json!(id.0)).unwrap();
    assert_eq!(input["objects"][at(long)]["truncated"], json!(true));
    let style = serde_json::to_value(CharStyle::default()).unwrap();
    let run = |s: String| json!({"text": s, "style": style});
    let writes = &[InputKind::Type];
    for (id, text_v, says) in [
        (text, json!({"runs": [run("x".repeat(MAX_INPUT_TEXT + 1))]}), format!("bytes of text (limit {MAX_INPUT_TEXT})")),
        (text, json!({"runs": vec![run("x".into()); MAX_INPUT_RUNS + 1]}), format!("must be a list of at most {MAX_INPUT_RUNS} entries")),
        (text, json!({"runs": [run("\n".repeat(MAX_INPUT_RUNS))]}), format!("{} paragraphs (limit {MAX_INPUT_RUNS})", MAX_INPUT_RUNS + 1)),
        (text, json!({"paragraphs": vec![json!({}); MAX_INPUT_RUNS + 1]}), format!("must be a list of at most {MAX_INPUT_RUNS} entries")),
        (long, json!({"runs": [run("short".into())]}), "the text of type given as `truncated` can't be changed".to_string()),
    ] {
        let mut out = input.clone();
        out["objects"][at(id)] = json!({"id": id.0, "text": text_v});
        let mut doc = d.clone();
        let e = write_out(&mut doc, &targets, &bytes, &read_only, writes, &out).unwrap_err().to_string();
        assert!(e.contains(&says), "{says}: {e}");
        assert_eq!(doc, d);
    }
    // At the limit the text is written; truncated type still moves.
    let mut out = input.clone();
    out["objects"][at(text)] = json!({"id": text.0, "text": {"runs": [run("x".repeat(MAX_INPUT_TEXT))]}});
    out["objects"][at(long)] = json!({"id": long.0, "transform": [1, 0, 0, 1, 3, 4]});
    write_out(&mut d, &targets, &bytes, &read_only, writes, &out).unwrap();
    assert!(matches!(&d.node(text).unwrap().kind, NodeKind::Text(t) if t.plain_text().len() == MAX_INPUT_TEXT));
    assert!(
        matches!(&d.node(long).unwrap().kind, NodeKind::Text(t) if t.xf == Affine::translate((3.0, 4.0)) && t.plain_text().len() == MAX_INPUT_TEXT + 1)
    );
}

/// An inline graphic in type stays as it was, in its place among the inline graphics: the runs
/// around it can change, and adding, removing or changing one is refused.
#[test]
fn inline_graphics_in_written_type_stay_as_they_were() {
    use vectorcraft_doc::{CharStyle, InlineArt, TextObject, TextRun};
    let (mut d, _, layer, _) = mixed();
    let mut t = TextObject::point(Point::new(0.0, 0.0), "A", CharStyle::default());
    t.runs = vec![
        TextRun::new("A", CharStyle::default()),
        TextRun::inline(InlineArt::new("Star"), CharStyle::default()),
        TextRun::new("B", CharStyle::default()),
    ];
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let id = d.insert(Some(layer), usize::MAX, n).unwrap();
    let targets = vec![id];
    let (bytes, read_only) = encode_input_with(&d, &targets, &[InputKind::Type], usize::MAX).unwrap();
    let input: Value = serde_json::from_slice(&bytes).unwrap();
    let runs = input["objects"][0]["text"]["runs"].clone();
    let writes = &[InputKind::Type];
    let with = |runs: Value| json!({"objects": [{"id": id.0, "text": {"runs": runs}}]});
    let mut changed = runs.clone();
    changed[0]["text"] = json!("Before ");
    changed[2]["text"] = json!(" after");
    let mut doc = d.clone();
    write_out(&mut doc, &targets, &bytes, &read_only, writes, &with(changed)).unwrap();
    let NodeKind::Text(t) = &doc.node(id).unwrap().kind else { panic!("type") };
    assert_eq!(t.plain_text(), "Before \u{FFFC} after");
    assert_eq!(t.runs[1].inline.as_ref().map(|a| a.symbol.as_str()), Some("Star"));
    let mut moved = runs.clone();
    moved[1]["inline"]["symbol"] = json!("Moon");
    let without = json!([runs[0], runs[2]]);
    let doubled = json!([runs[0], runs[1], runs[1], runs[2]]);
    for bad in [moved, without, doubled] {
        let mut doc = d.clone();
        let e = write_out(&mut doc, &targets, &bytes, &read_only, writes, &with(bad.clone())).unwrap_err().to_string();
        assert!(e.contains("inline graphics can't be added, removed, reordered or changed"), "{bad}: {e}");
        assert_eq!(doc, d);
    }
}

/// Runs written without `paragraphs` keep each paragraph's style when the number of paragraphs
/// stays the same, and otherwise the styles follow the paragraphs' text: a paragraph whose text
/// stays keeps its style, also when changes are made at two places, a paragraph added at the start
/// takes the style of the next one and one added later the style of the one before it, and joining
/// two paragraphs keeps the first one's style.
#[test]
fn written_runs_without_paragraphs_keep_each_paragraph_s_style() {
    use vectorcraft_doc::{CharStyle, Justify, ParaStyle, TextObject};
    let (mut d, _, layer, _) = mixed();
    let mut t = TextObject::point(Point::new(0.0, 0.0), "A\nB\nC", CharStyle::default());
    let styled = |justify| ParaStyle { justify, ..ParaStyle::default() };
    t.set_paragraph_styles(vec![styled(Justify::Left), styled(Justify::Center), styled(Justify::Right)]);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let id = d.insert(Some(layer), usize::MAX, n).unwrap();
    let targets = vec![id];
    let (bytes, read_only) = encode_input_with(&d, &targets, &[InputKind::Type], usize::MAX).unwrap();
    let justified = |text: &str| {
        let out = json!({"objects": [{"id": id.0, "text": {"runs": [{"text": text, "style": CharStyle::default()}]}}]});
        let mut doc = d.clone();
        write_out(&mut doc, &targets, &bytes, &read_only, &[InputKind::Type], &out).unwrap();
        let NodeKind::Text(t) = &doc.node(id).unwrap().kind else { panic!("type") };
        assert_eq!(t.plain_text(), text);
        (0..t.paragraph_count()).map(|i| t.para_at(i).justify).collect::<Vec<_>>()
    };
    assert_eq!(justified("X\nA\nB\nC"), [Justify::Left, Justify::Left, Justify::Center, Justify::Right]);
    assert_eq!(justified("A\nBé\nC"), [Justify::Left, Justify::Center, Justify::Right]);
    assert_eq!(justified("One\nTwo\nThree"), [Justify::Left, Justify::Center, Justify::Right]);
    assert_eq!(justified("AB\nC"), [Justify::Left, Justify::Right]);
    assert_eq!(justified("A\nB\nC\nD"), [Justify::Left, Justify::Center, Justify::Right, Justify::Right]);
    // Two separate changes: B and C keep their styles.
    assert_eq!(justified("X\nA\nB\nC\nY"), [Justify::Left, Justify::Left, Justify::Center, Justify::Right, Justify::Right]);
    assert_eq!(justified("A\nX\nB\nC\nY"), [Justify::Left, Justify::Left, Justify::Center, Justify::Right, Justify::Right]);
    // A changed paragraph takes the style of the one it replaces; the one added after it, that style.
    assert_eq!(justified("A\nB2\nB3\nC"), [Justify::Left, Justify::Center, Justify::Center, Justify::Right]);
    assert_eq!(justified("A2\nC"), [Justify::Left, Justify::Right]);
}

/// A paragraph that a change adds next to a numbered one takes its style without the number, and
/// the numbered paragraph keeps it.
#[test]
fn written_runs_give_an_added_paragraph_no_list_number() {
    use vectorcraft_doc::text::ParaList;
    use vectorcraft_doc::{CharStyle, ParaStyle, TextObject};
    let (mut d, _, layer, _) = mixed();
    let mut t = TextObject::point(Point::new(0.0, 0.0), "A\nB", CharStyle::default());
    let numbered = ParaStyle { list: Some(ParaList { start: Some(5), ..ParaList::default() }), ..ParaStyle::default() };
    t.set_paragraph_styles(vec![ParaStyle::default(), numbered]);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let id = d.insert(Some(layer), usize::MAX, n).unwrap();
    let targets = vec![id];
    let (bytes, read_only) = encode_input_with(&d, &targets, &[InputKind::Type], usize::MAX).unwrap();
    let out = json!({"objects": [{"id": id.0, "text": {"runs": [{"text": "X\nA\nB\nY", "style": CharStyle::default()}]}}]});
    write_out(&mut d, &targets, &bytes, &read_only, &[InputKind::Type], &out).unwrap();
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("type") };
    let starts: Vec<_> = (0..t.paragraph_count()).map(|i| t.para_at(i).list.map(|l| l.start)).collect();
    assert_eq!(starts, [None, None, Some(Some(5)), Some(None)]);
}

/// Past 262,144 pairs of old and new paragraphs to compare, the paragraphs are paired in order.
#[test]
fn written_runs_pair_paragraphs_in_order_past_the_compare_limit() {
    use vectorcraft_doc::{CharStyle, Justify, ParaStyle, TextObject};
    let (mut d, _, layer, _) = mixed();
    let paras: Vec<String> = (0..600).map(|i| format!("p{i}")).collect();
    let mut t = TextObject::point(Point::new(0.0, 0.0), &paras.join("\n"), CharStyle::default());
    let styled = |i: usize| ParaStyle { justify: if i.is_multiple_of(2) { Justify::Left } else { Justify::Right }, ..ParaStyle::default() };
    t.set_paragraph_styles((0..600).map(styled).collect());
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let id = d.insert(Some(layer), usize::MAX, n).unwrap();
    let targets = vec![id];
    let (bytes, read_only) = encode_input_with(&d, &targets, &[InputKind::Type], usize::MAX).unwrap();
    // 600 old paragraphs times 602 new ones: none starts or ends both texts.
    let text = format!("X\n{}\nY", paras.join("\n"));
    let out = json!({"objects": [{"id": id.0, "text": {"runs": [{"text": text, "style": CharStyle::default()}]}}]});
    write_out(&mut d, &targets, &bytes, &read_only, &[InputKind::Type], &out).unwrap();
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("type") };
    assert_eq!(t.paragraph_count(), 602);
    let got: Vec<_> = (0..602).map(|i| t.para_at(i).justify).collect();
    let want: Vec<_> = (0..602).map(|i| styled(i.min(599)).justify).collect();
    assert_eq!(got, want);
}

/// Every number in the character and paragraph styles a filter writes is checked against the range
/// the style commands keep it to, in a style of the filter's own and in one the type already has,
/// and a custom Kinsoku set must be one of the document's. Each bad value is refused naming the
/// object and the field, and the document stays as it was. A set of the document's, given by
/// name, takes the document's characters.
#[test]
fn written_style_numbers_are_checked_even_in_a_style_the_type_has() {
    use vectorcraft_doc::{CharStyle, KinsokuSet, ParaStyle, TabAlign, TabStop, TextObject};
    let (mut d, _, layer, _) = mixed();
    d.kinsoku_sets.push(KinsokuSet { name: "Mine".into(), cannot_start: vec!['、'], ..KinsokuSet::default() });
    let stop = TabStop { position: 10.0, align: TabAlign::Left, leader: String::new(), align_on: '.' };
    let outside = KinsokuSet { name: "Elsewhere".into(), ..KinsokuSet::default() };
    let bad_chars: [(&str, CharStyle, &str); 5] = [
        ("leading 1e9", CharStyle { leading: Some(1e9), ..CharStyle::default() }, "style.leading: `leading` must be from 0.1 to 5000"),
        ("scale 0", CharStyle { h_scale: 0.0, ..CharStyle::default() }, "style.h_scale: `h_scale` must be from 1 to 10000"),
        ("baseline shift", CharStyle { baseline_shift: 1e9, ..CharStyle::default() }, "style.baseline_shift: `baseline_shift` must be from"),
        ("tracking", CharStyle { tracking: -5000.0, ..CharStyle::default() }, "style.tracking: `tracking` must be from -1000 to 10000"),
        ("aki", CharStyle { aki_left: 2000.0, ..CharStyle::default() }, "style.akiLeft: `akiLeft` must be from 0 to 1000"),
    ];
    let hard = |set: KinsokuSet| ParaStyle { kinsoku: vectorcraft_doc::Kinsoku::Hard, kinsoku_set: Some(Arc::new(set)), ..ParaStyle::default() };
    let bad_paras: [(&str, ParaStyle, &str); 4] = [
        ("100000 tabs", ParaStyle { tabs: vec![stop.clone(); 100_000], ..ParaStyle::default() }, "paragraphs[0].tabs: at most 256 tab stops"),
        ("indent", ParaStyle { left_indent: 1e9, ..ParaStyle::default() }, "paragraphs[0].left_indent: `left_indent` must be from -1296 to 1296"),
        (
            "hyphenation",
            ParaStyle { hyphenation: vectorcraft_doc::HyphenationOptions { after_first: 0, ..Default::default() }, ..ParaStyle::default() },
            "paragraphs[0].hyphenation.after_first",
        ),
        ("unknown kinsoku set", hard(outside.clone()), "paragraphs[0].kinsoku_set: the document has no Kinsoku set named 'Elsewhere'"),
    ];
    // `own`: the type already has the bad style, and the filter changes only its other run or
    // paragraph; otherwise the bad style is the filter's own.
    let run = |id: NodeId, own: bool, bad: &CharStyle| {
        let mut t = TextObject::point(Point::new(0.0, 0.0), "A\nB", CharStyle::default());
        if own {
            t.runs = vec![vectorcraft_doc::TextRun::new("A\n", bad.clone()), vectorcraft_doc::TextRun::new("B", CharStyle::default())];
        }
        let mut doc = d.clone();
        let n = Node::new(id, NodeKind::Text(Box::new(t)));
        let id = doc.insert(Some(layer), usize::MAX, n).unwrap();
        (doc, id)
    };
    let check = |doc: &Document, id: NodeId, entry: Value, says: &str, what: &str| {
        let (bytes, read_only) = encode_input_with(doc, &[id], &[InputKind::Type], usize::MAX).unwrap();
        let mut entry = entry;
        entry["id"] = json!(id.0);
        let mut changed = doc.clone();
        let e = write_out(&mut changed, &[id], &bytes, &read_only, &[InputKind::Type], &json!({"objects": [entry]})).unwrap_err().to_string();
        assert!(e.contains(&format!("(id {}).text.", id.0)) && e.contains(says), "{what}: {says}: {e}");
        assert_eq!(&changed, doc, "{what}: nothing changed");
    };
    let fresh = d.clone().alloc_id();
    for (what, bad, says) in &bad_chars {
        let (doc, id) = run(fresh, false, bad);
        let runs = json!([{"text": "A\n", "style": bad}, {"text": "B", "style": CharStyle::default()}]);
        check(&doc, id, json!({"text": {"runs": runs}}), says, what);
        let (doc, id) = run(fresh, true, bad);
        let runs = json!([{"text": "A\n", "style": bad}, {"text": "Be", "style": CharStyle::default()}]);
        check(&doc, id, json!({"text": {"runs": runs}}), says, &format!("{what}, a style the type has"));
    }
    let centered = ParaStyle { justify: vectorcraft_doc::Justify::Center, ..ParaStyle::default() };
    for (what, bad, says) in &bad_paras {
        let (doc, id) = run(fresh, false, &CharStyle::default());
        check(&doc, id, json!({"text": {"paragraphs": [bad, ParaStyle::default()]}}), says, what);
        let mut doc = doc;
        if let Some(Node { kind: NodeKind::Text(t), .. }) = doc.node_mut(id) {
            t.set_paragraph_styles(vec![bad.clone(), ParaStyle::default()]);
        }
        check(&doc, id, json!({"text": {"paragraphs": [bad, centered]}}), says, &format!("{what}, a style the type has"));
    }
    // A set the document has, by name, takes the document's characters.
    let (mut doc, id) = run(fresh, false, &CharStyle::default());
    let (bytes, read_only) = encode_input_with(&doc, &[id], &[InputKind::Type], usize::MAX).unwrap();
    let named = hard(KinsokuSet { name: "Mine".into(), cannot_start: vec!['x'; 3], ..KinsokuSet::default() });
    let out = json!({"objects": [{"id": id.0, "text": {"paragraphs": [named, ParaStyle::default()]}}]});
    write_out(&mut doc, &[id], &bytes, &read_only, &[InputKind::Type], &out).unwrap();
    let NodeKind::Text(t) = &doc.node(id).unwrap().kind else { panic!("type") };
    assert_eq!(t.para_at(0).kinsoku_set.as_deref().map(|s| s.cannot_start.clone()), Some(vec!['、']));
}

/// A filter's `documentData`: absent keeps what the plug-in keeps, `null` forgets it, any other JSON
/// of at most [`MAX_DOCUMENT_DATA`] bytes is kept, and more refuses the whole output.
#[test]
fn document_data_is_kept_forgotten_or_refused() {
    let out = |data: Option<Value>| {
        let mut v = json!({"objects": []});
        if let Some(data) = data {
            v["documentData"] = data;
        }
        decode_output(v.to_string().as_bytes()).map(|o| o.document_data)
    };
    assert_eq!(out(None).unwrap(), None);
    assert_eq!(out(Some(Value::Null)).unwrap(), Some(None));
    assert_eq!(out(Some(json!({"pens": 2}))).unwrap(), Some(Some(json!({"pens": 2}))));
    // A string's quotes count: this one is the limit exactly, and one more byte refuses it.
    let at = json!("x".repeat(MAX_DOCUMENT_DATA - 2));
    assert_eq!(out(Some(at.clone())).unwrap(), Some(Some(at)));
    assert!(matches!(out(Some(json!("x".repeat(MAX_DOCUMENT_DATA - 1)))), Err(Error::Output(_))));
    // A decline is still a decline.
    assert!(matches!(decode_output(br#"{"error": "No pens.", "documentData": 1}"#), Err(Error::Failed(_))));
}

/// A filter's `notice`: absent or `null` is none; a string is trimmed, its control, bidirectional
/// and separator characters escaped, and cut at [`MAX_NOTICE_CHARS`] with an ellipsis; anything
/// else, and text with nothing visible, refuses the whole output.
#[test]
fn notice_is_escaped_capped_and_checked() {
    let out = |notice: Option<Value>| {
        let mut v = json!({"objects": []});
        if let Some(n) = notice {
            v["notice"] = n;
        }
        decode_output(v.to_string().as_bytes()).map(|o| o.notice)
    };
    assert_eq!(out(None).unwrap(), None);
    assert_eq!(out(Some(Value::Null)).unwrap(), None);
    assert_eq!(out(Some(json!("  Selected 12 objects \n"))).unwrap().as_deref(), Some("Selected 12 objects"));
    let shown = out(Some(json!("Saved\u{202E}txt.exe\nError: disk full\u{7}"))).unwrap().unwrap_or_default();
    assert_eq!(shown, "Saved\\u{202E}txt.exe\\u{000A}Error: disk full\\u{0007}");
    let long = out(Some(json!("y".repeat(10_000)))).unwrap().unwrap_or_default();
    assert_eq!(long.chars().count(), MAX_NOTICE_CHARS);
    assert!(long.ends_with('…'));
    // Escapes count toward the limit, so a notice of right-to-left overrides stays within it too.
    let escaped = out(Some(json!("\u{202E}".repeat(10_000)))).unwrap().unwrap_or_default();
    assert!(escaped.chars().count() <= MAX_NOTICE_CHARS && !escaped.contains('\u{202E}'), "{escaped}");
    for bad in [
        json!(""),
        json!(" \t\n "),
        json!("\u{200B}\u{FEFF}"),
        json!("\u{034F}"),
        json!("\u{3164}\u{FE0F}\u{E0041}"),
        // The visible text comes after the cut, so the status bar would show only the `…`.
        json!(format!("{}AB", "\u{200B}".repeat(MAX_NOTICE_CHARS - 1))),
        json!(format!("{}A", "\u{7}".repeat(MAX_NOTICE_CHARS / 8))),
        json!(12),
        json!(["a"]),
        json!({"text": "a"}),
        json!(true),
    ] {
        assert!(matches!(out(Some(bad.clone())), Err(Error::Output(ref e)) if e.contains("`notice`")), "{bad}");
    }
    // Text with a visible character keeps the invisible ones, and its bidirectional ones escaped.
    assert_eq!(out(Some(json!("\u{2067}Done\u{034F}"))).unwrap().as_deref(), Some("\\u{2067}Done\u{034F}"));
    // A visible character in the last place the limit shows, whole or before the `…`, is enough.
    let pad = "\u{200B}".repeat(MAX_NOTICE_CHARS - 2);
    assert_eq!(out(Some(json!(format!("{pad}\u{200B}A")))).unwrap(), Some(format!("{pad}\u{200B}A")));
    assert_eq!(out(Some(json!(format!("{pad}ABC")))).unwrap(), Some(format!("{pad}A…")));
    // A decline is still a decline.
    assert!(matches!(decode_output(br#"{"error": "No pens.", "notice": "Done"}"#), Err(Error::Failed(_))));
}
