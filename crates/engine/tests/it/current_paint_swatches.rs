//! A swatch chosen as the current fill or stroke keeps its gradient's aspect, focal point and
//! direction on new art, and the current fill and stroke lie on the faces and edges the Live Paint
//! Bucket paints as the swatches they were chosen as.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::{GradientGeom, Paint};
use vectorcraft_doc::{AppearanceItem, NodeId};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::{PointerEvent, PointerKind, SwatchPlace};

const MATRIX: [f64; 6] = [0.0, 2.0, -2.0, 0.0, 5.0, 7.0];

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn made(reply: &Value) -> NodeId {
    NodeId(reply["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, size: f64) -> NodeId {
    made(&run(s, "shape.rectangle", json!({"x": x, "y": y, "width": size, "height": size})))
}

/// A document with the radial gradient swatch "Glow", half as tall as it is wide, and nothing
/// selected.
fn glow() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 800, "height": 600}));
    run(&mut s, "swatch.new", json!({"name": "Glow", "gradient": {"kind": "radial", "aspect": 50}}));
    s
}

/// [`glow`] with the patterns "Dots" and "Bars" and a Live Paint group of two overlapping squares:
/// (275, 250) is in the 50 by 100 pt face they share, and (300, 250) is on the 100 pt upright edge
/// at its right.
fn live() -> (Session, NodeId) {
    let mut s = glow();
    for (name, x) in [("Dots", 0.0), ("Bars", 40.0)] {
        let tile = rect(&mut s, x, 0.0, 10.0);
        run(&mut s, "object.pattern.make", json!({"ids": [tile.0], "name": name, "width": 20, "height": 20, "edit": false}));
    }
    let ids = [rect(&mut s, 200.0, 200.0, 100.0).0, rect(&mut s, 250.0, 200.0, 100.0).0];
    let g = made(&run(&mut s, "livePaint.make", json!({"ids": ids})));
    run(&mut s, "select.none", json!({}));
    (s, g)
}

/// The top fill (`fill`) or the top stroke of object `id`.
fn paint_of(s: &Session, id: NodeId, fill: bool) -> Paint {
    let look = &s.doc().unwrap().doc.node(id).unwrap().appearance;
    if fill { look.fill_paint() } else { look.stroke_paint() }
}

fn geom_of(paint: &Paint, what: &str) -> GradientGeom {
    let Paint::Gradient(g) = paint else { panic!("{what}: {paint:?}") };
    g.geom.unwrap_or_else(|| panic!("{what}: the gradient has no place of its own: {g:?}"))
}

/// `paint` is a radial gradient around `center` with `radius` across and half of that upright.
fn assert_glows(paint: &Paint, center: Point, radius: f64, what: &str) {
    let geom = geom_of(paint, what);
    let end = Point::new(center.x + radius, center.y);
    assert!((geom.start - center).hypot() < 1e-6 && (geom.end - end).hypot() < 1e-6, "{what}: {geom:?}");
    assert!((geom.aspect - 0.5).abs() < 1e-9, "{what}: {geom:?}");
}

#[test]
fn new_art_takes_the_aspect_of_the_current_fill_and_stroke_swatches() {
    let mut s = glow();
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    run(&mut s, "paint.setStroke", json!({"swatch": "Glow"}));
    run(&mut s, "stroke.set", json!({"weight": 4}));
    // The second one is drawn while the first is selected.
    for (x, what) in [(100.0, "the first rectangle"), (400.0, "the next rectangle")] {
        let id = rect(&mut s, x, 100.0, 100.0);
        let center = Point::new(x + 50.0, 150.0);
        assert_glows(&paint_of(&s, id, true), center, 50.0, what);
        assert_glows(&paint_of(&s, id, false), center, 52.0, what);
    }
}

#[test]
fn selected_text_keeps_its_fill_and_stroke_swatches_for_new_art() {
    let mut s = glow();
    let text = made(&run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Glow", "size": 24})));
    run(&mut s, "paint.setFill", json!({"id": text.0, "swatch": "Glow"}));
    run(&mut s, "paint.setStroke", json!({"id": text.0, "swatch": "Glow"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.set", json!({"ids": [text.0]}));
    assert!(s.paint.swatch_place(true).is_some());
    assert!(s.paint.swatch_place(false).is_some());
}

#[test]
fn selected_text_keeps_a_fill_swatch_that_a_swap_made_its_stroke() {
    let mut s = glow();
    let text = made(&run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "Glow", "size": 24})));
    run(&mut s, "paint.setFill", json!({"id": text.0, "swatch": "Glow"}));
    run(&mut s, "paint.swap", json!({}));
    assert!(s.paint.swatch_place(false).is_some(), "after the swap");
    run(&mut s, "select.none", json!({}));
    run(&mut s, "select.set", json!({"ids": [text.0]}));
    assert!(s.paint.swatch_place(false).is_some(), "after selecting the text again");
}

/// Rounding far from the origin does not end the match of a small object's gradient.
#[test]
fn a_small_object_moved_back_from_far_away_keeps_its_fill_swatch() {
    for (canvas, far, size) in [("standard", 2_000_000.0, 0.0001), ("infinite", 800_000_000.0, 0.1)] {
        let mut s = glow();
        run(&mut s, "document.setup", json!({"canvas": canvas}));
        run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let id = rect(&mut s, far + 0.1, 0.0, size);
        run(&mut s, "object.move", json!({"ids": [id.0], "dx": -far, "dy": 0}));
        run(&mut s, "select.none", json!({}));
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        assert!(s.paint.swatch_place(true).is_some(), "{canvas}");
    }
}

#[test]
fn undo_and_redo_keep_each_current_paints_swatch_place() {
    let mut s = glow();
    run(&mut s, "pattern.new", json!({"name": "Dots"}));
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    run(&mut s, "paint.setStroke", json!({"pattern": "Dots"}));
    let glow = s.paint.shown(true);
    let dots = s.paint.stroke.clone();
    run(&mut s, "pattern.new", json!({"name": "Bars"}));
    run(&mut s, "paint.setFill", json!({"swatch": "Bars"}));
    run(&mut s, "paint.setStroke", json!({"swatch": "Bars"}));

    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.paint.shown(true), glow);
    assert_eq!(s.paint.stroke, dots);
    assert_eq!(s.paint.swatch_place(false), None);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.paint.swatch_place(true), Some(SwatchPlace::Pattern));
    assert_eq!(s.paint.swatch_place(false), Some(SwatchPlace::Pattern));
}

#[test]
fn a_connector_refits_its_stroke_swatch_when_it_reroutes() {
    let mut s = glow();
    let target = rect(&mut s, 100.0, 100.0, 100.0);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setStroke", json!({"swatch": "Glow"}));
    run(&mut s, "stroke.set", json!({"weight": 4}));
    let route = json!({"start": {"object": target.0, "port": "right"}, "end": [300, 150]});
    let id = made(&run(&mut s, "connector.create", route));
    assert_glows(&paint_of(&s, id, false), Point::new(250.0, 150.0), 52.0, "the original route");

    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
    let movement = json!({"ids": [target.0], "dx": -50, "dy": 0});
    run(&mut s, "object.move", movement.clone());
    assert_glows(&paint_of(&s, id, false), Point::new(225.0, 150.0), 77.0, "the new route");

    let vector = json!({"id": id.0, "stroke": true, "start": [200, 150], "end": [225, 150]});
    run(&mut s, "paint.setGradientGeom", vector);
    let placed = paint_of(&s, id, false);
    run(&mut s, "object.move", movement);
    assert_eq!(paint_of(&s, id, false), placed);
}

#[test]
fn an_edge_only_live_paint_group_keeps_the_current_fill_swatch() {
    let mut s = glow();
    run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
    let path = made(&run(&mut s, "path.create", json!({"anchors": [{"x": 100, "y": 100}, {"x": 200, "y": 100}]})));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    let group = run(&mut s, "livePaint.make", json!({"ids": [path.0]}));
    assert_eq!(group["faces"], json!(0));
    run(&mut s, "select.none", json!({}));
    let id = rect(&mut s, 300.0, 100.0, 100.0);
    assert_glows(&paint_of(&s, id, true), Point::new(350.0, 150.0), 50.0, "after selecting the Live Paint group");
}

#[test]
fn new_art_keeps_the_swatch_shape_of_the_topmost_group_member() {
    let mut s = glow();
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    let bottom = rect(&mut s, 100.0, 100.0, 100.0);
    let top = rect(&mut s, 150.0, 100.0, 100.0);
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "select.set", json!({"ids": [bottom.0, top.0]}));
    run(&mut s, "object.group", json!({}));
    assert!(s.paint.swatch_place(true).is_some());
    let id = rect(&mut s, 300.0, 100.0, 100.0);
    assert_glows(&paint_of(&s, id, true), Point::new(350.0, 150.0), 50.0, "the grouped swatch");
}

#[test]
fn the_current_swatch_shape_overrides_the_graphic_style_shape() {
    for reshape in [true, false] {
        let mut s = glow();
        run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
        let source = rect(&mut s, 100.0, 100.0, 100.0);
        if reshape {
            let vector = json!({"id": source.0, "stroke": false, "start": [150, 150], "end": [200, 150], "aspect": 75});
            run(&mut s, "paint.setGradientGeom", vector);
        }
        run(&mut s, "graphicStyle.new", json!({"id": source.0, "name": "Styled Glow"}));
        run(&mut s, "select.none", json!({}));
        run(&mut s, "graphicStyle.apply", json!({"name": "Styled Glow"}));
        run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
        let id = rect(&mut s, 300.0, 100.0, 100.0);
        assert_glows(&paint_of(&s, id, true), Point::new(350.0, 150.0), 50.0, "the current swatch");
        let tall = made(&run(&mut s, "shape.rectangle", json!({"x": 450, "y": 100, "width": 100, "height": 200})));
        assert_glows(&paint_of(&s, tall, true), Point::new(500.0, 200.0), 100.0, "the current swatch on a tall rectangle");
    }
}

#[test]
fn adding_a_stroke_style_keeps_the_current_fill_swatch() {
    let mut s = glow();
    let source = rect(&mut s, 100.0, 100.0, 100.0);
    run(&mut s, "appearance.removeItem", json!({"id": source.0, "index": 0}));
    run(&mut s, "graphicStyle.new", json!({"id": source.0, "name": "Outline"}));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    let place = s.paint.swatch_place(true);
    run(&mut s, "graphicStyle.apply", json!({"name": "Outline", "add": true}));
    assert_eq!(s.paint.swatch_place(true), place);
    let id = rect(&mut s, 300.0, 100.0, 100.0);
    assert_glows(&paint_of(&s, id, true), Point::new(350.0, 150.0), 50.0, "the stacked fill");

    run(&mut s, "select.none", json!({}));
    run(&mut s, "graphicStyle.apply", json!({"name": "Outline"}));
    assert_eq!(s.paint.swatch_place(true), None);
}

#[test]
fn appearance_set_new_art_gives_new_art_the_shape_of_a_swatch() {
    let mut s = glow();
    assert_eq!(run(&mut s, "appearance.setNewArt", json!({"fill": {"swatch": "Glow"}})), json!({"changed": true}));
    let id = rect(&mut s, 100.0, 100.0, 100.0);
    assert_glows(&paint_of(&s, id, true), Point::new(150.0, 150.0), 50.0, "appearance.setNewArt");
}

#[test]
fn new_art_takes_the_focal_point_and_the_direction_of_the_current_fill_swatch() {
    let mut s = glow();
    run(&mut s, "swatch.new", json!({"name": "Aimed", "gradient": {"kind": "radial", "start": [10, 20], "end": [30, 20], "focal": [20, 20]}}));
    run(&mut s, "swatch.new", json!({"name": "Turned", "gradient": {"kind": "linear", "start": [0, 0], "end": [20, 0]}}));
    s.edit("Turn gradient", |d, _| {
        let Paint::Gradient(gradient) = &mut d.swatch_mut("Turned").unwrap().paint else { panic!("a gradient swatch") };
        gradient.transform(Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, 0.0]));
        Ok(())
    })
    .unwrap();

    run(&mut s, "paint.setFill", json!({"swatch": "Aimed"}));
    let id = rect(&mut s, 100.0, 100.0, 100.0);
    let geom = geom_of(&paint_of(&s, id, true), "Aimed");
    assert!((geom.start - Point::new(150.0, 150.0)).hypot() < 1e-6, "{geom:?}");
    assert!((geom.focal.unwrap() - geom.start.midpoint(geom.end)).hypot() < 1e-6, "{geom:?}");

    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"swatch": "Turned"}));
    let id = rect(&mut s, 300.0, 100.0, 100.0);
    let Paint::Gradient(g) = paint_of(&s, id, true) else { panic!("a gradient fill") };
    let angle = g.geom.map_or(g.angle, |geom| geom.angle_deg());
    assert!((angle - 90.0).abs() < 1e-6, "{angle}");
}

/// The Bucket's commands without a paint, as its clicks run them, paint with the current fill and
/// stroke, which lie on the face and the edge as the swatches do.
#[test]
fn the_bucket_places_the_current_fill_and_stroke_swatches() {
    let (mut s, g) = live();
    s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    run(&mut s, "paint.setStroke", json!({"swatch": "Glow"}));
    let face = NodeId(run(&mut s, "livePaint.fill", json!({"group": g.0, "point": [275, 250]}))["face"].as_u64().unwrap());
    assert_glows(&paint_of(&s, face, true), Point::new(275.0, 250.0), 50.0, "livePaint.fill");
    let stroke = json!({"group": g.0, "point": [300, 250], "width": 4});
    let edge = NodeId(run(&mut s, "livePaint.strokeEdge", stroke)["edge"].as_u64().unwrap());
    assert_glows(&paint_of(&s, edge, false), Point::new(300.0, 250.0), 52.0, "livePaint.strokeEdge");
}

/// A pattern swatch chosen as the current fill keeps the placement of the pattern it replaces, for
/// a click and for a drag of the Bucket.
#[test]
fn the_bucket_keeps_the_placement_of_the_pattern_its_current_pattern_swatch_replaces() {
    for to in [Point::new(275.0, 250.0), Point::new(275.0, 270.0)] {
        let (mut s, g) = live();
        let placed = json!({"group": g.0, "point": [275, 250], "pattern": "Dots", "patternMatrix": MATRIX});
        let face = NodeId(run(&mut s, "livePaint.fill", placed)["face"].as_u64().unwrap());
        run(&mut s, "select.none", json!({}));
        s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
        run(&mut s, "paint.setFill", json!({"swatch": "Bars"}));
        let steps = [(PointerKind::Down, Point::new(275.0, 250.0)), (PointerKind::Drag, to), (PointerKind::Up, to)];
        for (kind, at) in steps {
            s.pointer(&PointerEvent::new(kind, at.x, at.y), ViewInfo::default()).unwrap();
        }
        assert_eq!(paint_of(&s, face, true), Paint::Pattern { pattern: "Bars".into(), xf: Affine::new(MATRIX) }, "to {to:?}");
    }
}

#[test]
fn the_bucket_keeps_face_placement_when_the_current_pattern_swatch_comes_from_selected_art() {
    let (mut s, g) = live();
    let face_matrix = [1.0, 0.0, 0.0, 1.0, 10.0, 20.0];
    let placed = json!({"group": g.0, "point": [275, 250], "pattern": "Dots", "patternMatrix": face_matrix});
    let face = NodeId(run(&mut s, "livePaint.fill", placed)["face"].as_u64().unwrap());
    rect(&mut s, 500.0, 100.0, 100.0);
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "paint.setFill", json!({"pattern": "Dots", "patternMatrix": MATRIX}));
    run(&mut s, "paint.setFill", json!({"swatch": "Bars"}));
    assert_eq!(s.paint.fill, Paint::Pattern { pattern: "Bars".into(), xf: Affine::new(MATRIX) });
    run(&mut s, "select.none", json!({}));
    s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
    run(&mut s, "livePaint.fill", json!({"group": g.0, "point": [275, 250]}));
    assert_eq!(paint_of(&s, face, true), Paint::Pattern { pattern: "Bars".into(), xf: Affine::new(face_matrix) });
}

/// A pattern given by name is not a swatch, and new art and the Bucket take a gradient or a color
/// that is not one as it is.
#[test]
fn a_current_paint_that_is_not_a_swatch_has_no_shape_to_keep() {
    let (mut s, g) = live();
    let placed = json!({"group": g.0, "point": [275, 250], "pattern": "Dots", "patternMatrix": MATRIX});
    let face = NodeId(run(&mut s, "livePaint.fill", placed)["face"].as_u64().unwrap());
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"pattern": "Bars"}));
    let click = json!({"group": g.0, "point": [275, 250]});
    run(&mut s, "livePaint.fill", click.clone());
    assert_eq!(paint_of(&s, face, true), Paint::Pattern { pattern: "Bars".into(), xf: Affine::IDENTITY });

    for paint in [json!({"gradient": {"kind": "radial", "aspect": 50}}), json!({"color": "#336699"})] {
        run(&mut s, "select.none", json!({}));
        run(&mut s, "paint.setFill", paint.clone());
        let current = s.paint.fill.clone();
        run(&mut s, "livePaint.fill", click.clone());
        assert_eq!(paint_of(&s, face, true), current, "the face after {paint}");
        run(&mut s, "select.none", json!({}));
        run(&mut s, "paint.setFill", paint.clone());
        let id = rect(&mut s, 500.0, 100.0, 100.0);
        assert_eq!(paint_of(&s, id, true), current, "new art after {paint}");
    }
}

#[test]
fn swapping_the_current_fill_and_stroke_swaps_their_shapes() {
    let mut s = glow();
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    run(&mut s, "paint.setStroke", json!({"gradient": {"kind": "radial"}}));
    run(&mut s, "stroke.set", json!({"weight": 4}));
    run(&mut s, "paint.swap", json!({}));
    let id = rect(&mut s, 100.0, 100.0, 100.0);
    assert_glows(&paint_of(&s, id, false), Point::new(150.0, 150.0), 52.0, "the stroke");
    let Paint::Gradient(fill) = paint_of(&s, id, true) else { panic!("a gradient fill") };
    assert_eq!(fill.geom, None, "the fill has the plain gradient");
}

#[test]
fn swapping_selected_gradient_swatches_keeps_both_shapes_for_new_art() {
    let mut s = glow();
    run(&mut s, "appearance.setNewArtBasic", json!({"on": false}));
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    run(&mut s, "paint.setStroke", json!({"swatch": "Glow"}));
    run(&mut s, "stroke.set", json!({"weight": 4}));
    rect(&mut s, 100.0, 100.0, 100.0);
    run(&mut s, "paint.swap", json!({}));
    let id = rect(&mut s, 300.0, 100.0, 100.0);
    assert_glows(&paint_of(&s, id, true), Point::new(350.0, 150.0), 50.0, "the swapped fill");
    assert_glows(&paint_of(&s, id, false), Point::new(350.0, 150.0), 52.0, "the swapped stroke");
}

/// An object with the current fill swatch as its stroke and the current stroke swatch as its fill makes both the
/// current paints when it is selected, and both stay swatches.
#[test]
fn selecting_an_object_with_the_two_swatches_swapped_keeps_both() {
    let mut s = glow();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(&mut s, "swatch.new", json!({"name": "Ember", "gradient": {"kind": "radial", "aspect": 50, "stops": stops}}));
    let choose = |s: &mut Session, fill: &str, stroke: &str| {
        run(s, "paint.setFill", json!({"swatch": fill}));
        run(s, "paint.setStroke", json!({"swatch": stroke}));
    };
    choose(&mut s, "Ember", "Glow");
    run(&mut s, "stroke.set", json!({"weight": 4}));
    let id = rect(&mut s, 100.0, 100.0, 100.0);
    let (ember, glow) = (s.paint.shown(true), s.paint.shown(false));
    run(&mut s, "select.none", json!({}));
    choose(&mut s, "Glow", "Ember");
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    assert_eq!((s.paint.shown(true), s.paint.shown(false)), (ember, glow));
    assert!(s.paint.swatch_place(true).is_some() && s.paint.swatch_place(false).is_some());
}

#[test]
fn the_shape_builder_swaps_the_shown_stroke_swatch_into_the_current_fill() {
    let mut s = glow();
    run(&mut s, "paint.setStroke", json!({"swatch": "Glow"}));
    run(&mut s, "stroke.set", json!({"weight": 4}));
    let id = rect(&mut s, 100.0, 100.0, 100.0);
    assert_glows(&paint_of(&s, id, false), Point::new(150.0, 150.0), 52.0, "the shown stroke");

    s.select_tool("shapeBuilder", ViewInfo::default()).unwrap();
    assert_eq!(s.proxy_source_id(true).map(|(source, _)| source), Some(id));
    let (stroke, place) = (s.paint.stroke.clone(), s.paint.swatch_place(false));
    assert!(place.is_some());
    run(&mut s, "paint.swap", json!({}));
    assert_eq!(s.paint.fill, stroke);
    assert_eq!(s.paint.swatch_place(true), place);
}

/// A gradient edit of the current fill leaves the shape of its swatch, and another choice ends it.
#[test]
fn an_edit_of_the_current_gradient_keeps_its_shape_and_another_paint_has_none() {
    let mut s = glow();
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(&mut s, "paint.editGradient", json!({"stops": stops}));
    let id = rect(&mut s, 100.0, 100.0, 100.0);
    assert_glows(&paint_of(&s, id, true), Point::new(150.0, 150.0), 50.0, "after new stops");

    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "radial"}}));
    let id = rect(&mut s, 300.0, 100.0, 100.0);
    let Paint::Gradient(fill) = paint_of(&s, id, true) else { panic!("a gradient fill") };
    assert_eq!(fill.geom, None);
}

/// A path drawn anchor by anchor has the gradient on the box it has so far, and an edit of its
/// anchors afterwards leaves the gradient where it lies.
#[test]
fn a_path_keeps_the_current_gradient_fitted_while_it_is_drawn() {
    let mut s = glow();
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let id = made(&run(&mut s, "path.create", json!({"anchors": [{"x": 100, "y": 100}]})));
    let Paint::Gradient(first) = paint_of(&s, id, true) else { panic!("a gradient fill") };
    assert_eq!(first.geom, None, "one anchor has no box to lie on");
    for (at, center, radius) in [([200, 100], Point::new(150.0, 100.0), 50.0), ([200, 300], Point::new(150.0, 200.0), 100.0)] {
        run(&mut s, "path.appendAnchor", json!({"id": id.0, "x": at[0], "y": at[1]}));
        assert_glows(&paint_of(&s, id, true), center, radius, "after an anchor");
    }
    run(&mut s, "path.close", json!({"id": id.0}));
    let drawn = paint_of(&s, id, true);
    assert_glows(&drawn, Point::new(150.0, 200.0), 100.0, "closed");

    run(&mut s, "path.setHandle", json!({"id": id.0, "anchor": 0, "which": "out", "x": 100, "y": 0, "independent": true}));
    assert_eq!(paint_of(&s, id, true), drawn, "a handle moved later");
}

#[test]
fn quick_pen_refits_the_current_swatch_when_a_segment_changes_length() {
    let mut s = glow();
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    let id = made(&run(&mut s, "path.quickPen", json!({"start": [100, 100], "pieces": [[200, 100]]})));
    assert_glows(&paint_of(&s, id, true), Point::new(150.0, 100.0), 50.0, "the original segment");
    run(&mut s, "path.quickPenLength", json!({"id": id.0, "length": 200}));
    assert_glows(&paint_of(&s, id, true), Point::new(200.0, 100.0), 100.0, "the longer segment");
}

#[test]
fn a_length_change_during_global_edit_leaves_the_paint_of_each_matching_path() {
    let mut s = glow();
    let color = json!({"color": "#336699"});
    run(&mut s, "paint.setFill", color);
    let other = made(&run(&mut s, "path.quickPen", json!({"start": [100, 300], "pieces": [[200, 300], [200, 350]]})));
    let solid = paint_of(&s, other, true);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    let id = made(&run(&mut s, "path.quickPen", json!({"start": [100, 100], "pieces": [[200, 100], [200, 150]]})));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let drawn = paint_of(&s, id, true);
    assert_eq!(run(&mut s, "select.globalEdit", json!({"appearance": false}))["count"], json!(2));
    run(&mut s, "path.quickPenLength", json!({"id": id.0, "length": 80}));
    assert_eq!(paint_of(&s, other, true), solid);
    assert_eq!(paint_of(&s, id, true), drawn);
}

/// The Pen, the Smart Pen and the Quick Pen lay the gradient on the whole path as well when they
/// add to it or join it to another one.
#[test]
fn a_drawn_path_that_joins_another_has_the_current_gradient_on_both() {
    for tool in ["Pen", "Smart Pen", "Quick Pen"] {
        let mut s = glow();
        run(&mut s, "paint.setFill", json!({"color": "#336699"}));
        let other = made(&run(&mut s, "path.create", json!({"anchors": [{"x": 300, "y": 100}, {"x": 400, "y": 100}]})));
        run(&mut s, "select.none", json!({}));
        run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
        let id = made(&run(&mut s, "path.create", json!({"anchors": [{"x": 100, "y": 100}, {"x": 150, "y": 100}]})));
        let append = if tool == "Smart Pen" { "addon.pen.append" } else { "path.appendAnchor" };
        run(&mut s, append, json!({"id": id.0, "x": 200, "y": 100}));
        assert_glows(&paint_of(&s, id, true), Point::new(150.0, 100.0), 50.0, tool);
        if tool == "Quick Pen" {
            let connect = json!({"id": other.0, "end": "start"});
            run(&mut s, "path.quickPen", json!({"id": id.0, "pieces": [], "connect": connect}));
        } else {
            run(&mut s, "path.join", json!({"ids": [id.0, other.0], "ends": ["last", "first"], "subpaths": [0, 0], "drawing": true}));
        }
        assert!(s.doc().unwrap().doc.node(other).is_none(), "{tool}: one path");
        assert_glows(&paint_of(&s, id, true), Point::new(250.0, 100.0), 150.0, tool);
    }
}

#[test]
fn joining_finished_paths_with_explicit_ends_keeps_the_gradient() {
    let mut s = glow();
    let other = made(&run(&mut s, "path.create", json!({"anchors": [{"x": 300, "y": 100}, {"x": 400, "y": 100}]})));
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    let id = made(&run(&mut s, "path.create", json!({"anchors": [{"x": 100, "y": 100}, {"x": 200, "y": 100}]})));
    let paint = paint_of(&s, id, true);
    assert_glows(&paint, Point::new(150.0, 100.0), 50.0, "the finished path");
    let error = s.execute("path.join", &json!({"ids": [id.0, other.0], "ends": ["last", "first"], "drawing": true})).unwrap_err();
    assert!(error.to_string().contains("`drawing` needs two `ids` and `subpaths`"), "{error}");
    run(&mut s, "path.join", json!({"ids": [id.0, other.0], "ends": ["last", "first"], "subpaths": [0, 0]}));
    assert!(s.doc().unwrap().doc.node(other).is_none());
    assert_eq!(paint_of(&s, id, true), paint);
}

/// `PathItem.stroked = true` in a script fits the current stroke to the box of the 1 pt stroke it
/// adds.
#[test]
fn a_script_gives_a_path_the_shape_of_the_current_stroke_swatch() {
    let mut s = glow();
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let id = rect(&mut s, 100.0, 100.0, 100.0);
    s.edit("Remove stroke", |d, _| {
        d.node_mut(id).unwrap().appearance.items.retain(|item| matches!(item, AppearanceItem::Fill(_)));
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setStroke", json!({"swatch": "Glow"}));
    run(&mut s, "script.run", json!({"source": "app.activeDocument.pathItems[0].stroked = true;"}));
    let weight = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_width();
    assert_glows(&paint_of(&s, id, false), Point::new(150.0, 150.0), 50.0 + weight / 2.0, "stroked");
}

/// Applies a brush with `command` to a rectangle without a painted stroke and to one without a stroke
/// item, with the swatch "Glow" as the current stroke, and checks the stroke that each one gets. A
/// rectangle with a painted stroke keeps its color.
fn assert_brush_gives_the_stroke_swatch(command: &str, params: Value) {
    let mut s = glow();
    run(&mut s, "paint.setStroke", json!({"color": "#ee2222"}));
    let painted = rect(&mut s, 700.0, 100.0, 100.0);
    let color = paint_of(&s, painted, false);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let ids = [rect(&mut s, 100.0, 100.0, 100.0), rect(&mut s, 400.0, 100.0, 100.0)];
    s.edit("Remove stroke", |d, _| {
        d.node_mut(ids[1]).unwrap().appearance.items.retain(|item| matches!(item, AppearanceItem::Fill(_)));
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setStroke", json!({"swatch": "Glow"}));
    let mut p = params;
    p["ids"] = json!([ids[0].0, ids[1].0, painted.0]);
    run(&mut s, command, p);
    let stroke = s.doc().unwrap().doc.node(painted).unwrap().appearance.stroke().unwrap().clone();
    assert!(stroke.brush.is_some() && stroke.paint == color, "{command}: {stroke:?}");
    for (id, x) in [(ids[0], 150.0), (ids[1], 450.0)] {
        let stroke = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().clone();
        assert!(stroke.brush.is_some() && stroke.width > 0.0, "{command}: {stroke:?}");
        assert_glows(&stroke.paint, Point::new(x, 150.0), 50.0 + stroke.width / 2.0, command);
    }
}

#[test]
fn applying_a_brush_gives_a_path_without_a_stroke_the_shape_of_the_current_swatch() {
    assert_brush_gives_the_stroke_swatch("brush.apply", json!({"name": "Charcoal"}));
}

#[test]
fn applying_a_library_brush_gives_a_path_without_a_stroke_the_shape_of_the_current_swatch() {
    assert_brush_gives_the_stroke_swatch("brush.addFromLibrary", json!({"library": "energy-beams", "name": "Laser Bolt", "apply": true}));
}

/// Two strokes of the Blob Brush with the same swatch merge, and the gradient fits the whole shape.
#[test]
fn blob_brush_strokes_of_the_current_swatch_merge() {
    // A selected stroke gives new art its fill, which is the current stroke swatch.
    for keep in [false, true] {
        let mut s = glow();
        run(&mut s, "paint.setStroke", json!({"swatch": "Glow"}));
        let first = made(&run(&mut s, "path.blob", json!({"points": [[100, 100], [200, 100]], "size": 20, "keepSelected": keep})));
        let width = fits_bounds(&s, first, "the first stroke").width();
        let second = made(&run(&mut s, "path.blob", json!({"points": [[200, 100], [300, 100]], "size": 20, "keepSelected": keep})));
        assert_eq!(second, first, "keepSelected: {keep}");
        assert!(fits_bounds(&s, first, "both strokes").width() > width + 50.0, "keepSelected: {keep}");
    }
}

/// The fill of object `id` is "Glow" on the bounds it has, which are returned.
fn fits_bounds(s: &Session, id: NodeId, what: &str) -> Rect {
    let bounds = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert_glows(&paint_of(s, id, true), bounds.center(), bounds.width().max(bounds.height()) / 2.0, what);
    bounds
}

/// Align New Objects to Pixel Grid changes the bounds of a new object, and the gradient fits the
/// ones it ends with, for the next object as well.
#[test]
fn the_current_gradient_fits_new_art_on_the_pixel_grid() {
    let mut s = glow();
    run(&mut s, "document.setup", json!({"alignNewObjectsToPixelGrid": true}));
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    for x in [100.3, 300.3] {
        let id = made(&run(&mut s, "shape.rectangle", json!({"x": x, "y": 100.4, "width": 20.4, "height": 60.4})));
        let bounds = fits_bounds(&s, id, "a rectangle");
        assert!((bounds.width() - bounds.width().round()).abs() < 1e-9, "{bounds:?}");
    }
}

/// Pick Color From Color Swatches gives the merged shape the current fill on its own bounds.
#[test]
fn the_shape_builder_fits_the_current_fill_swatch_to_the_merged_shape() {
    let mut s = glow();
    let ids = [rect(&mut s, 100.0, 100.0, 100.0).0, rect(&mut s, 150.0, 100.0, 100.0).0];
    run(&mut s, "select.none", json!({}));
    run(&mut s, "paint.setFill", json!({"swatch": "Glow"}));
    let drag = json!({"ids": ids, "points": [[125, 150], [225, 150]], "pickColorFrom": "swatches"});
    let merged = NodeId(run(&mut s, "shapeBuilder.merge", drag)["merged"].as_u64().unwrap());
    assert_glows(&paint_of(&s, merged, true), Point::new(175.0, 150.0), 75.0, "the merged shape");
}
