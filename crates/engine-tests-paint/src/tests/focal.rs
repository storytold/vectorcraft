//! Radial gradients' extent and focal point (M3.98): `paint.setGradientGeom {aspect, focal}`,
//! focal points through transforms, params and the native format, and the radial annotator.

use craft_geom::Point;
use serde_json::json;
use vectorcraft_color::{GradientGeom, Paint};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

/// A 200 pt square at (100, 100) with a radial fill centred on it, radius 100.
fn radial() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 200})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial", "start": [200, 200], "end": [300, 200]}})).unwrap();
    (s, id)
}

fn geom(s: &Session, id: NodeId) -> GradientGeom {
    match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        Paint::Gradient(g) => g.geom.expect("placed"),
        p => panic!("not a gradient: {p:?}"),
    }
}

fn close(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-6
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn set_gradient_geom_sets_aspect_and_focal_in_one_step() {
    let (mut s, id) = radial();
    let n = undo_len(&s);
    s.execute("paint.setGradientGeom", &json!({"focal": [160, 210], "aspect": 50})).unwrap();
    let g = geom(&s, id);
    assert_eq!((g.start, g.end, g.aspect, g.focal), (Point::new(200.0, 200.0), Point::new(300.0, 200.0), 0.5, Some(Point::new(160.0, 210.0))));
    assert_eq!(undo_len(&s), n + 1);
    // Out of the extent ellipse it is pulled in; null centres it.
    s.execute("paint.setGradientGeom", &json!({"focal": [200, 400]})).unwrap();
    assert!(close(geom(&s, id).focal.unwrap(), Point::new(200.0, 249.5)), "{:?}", geom(&s, id));
    s.execute("paint.setGradientGeom", &json!({"focal": null})).unwrap();
    assert_eq!(geom(&s, id).focal, None);
    // One end without the other is an error; linear gradients have no focal point.
    assert!(s.execute("paint.setGradientGeom", &json!({"end": [0, 0]})).is_err());
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"start": [100, 200], "end": [300, 200], "focal": [150, 200]})).unwrap();
    assert_eq!(geom(&s, id).focal, None);
}

#[test]
fn the_focal_point_keeps_its_place_as_the_gradient_moves_and_reshapes() {
    let (mut s, id) = radial();
    s.execute("paint.setGradientGeom", &json!({"focal": [160, 210]})).unwrap();
    // A new vector: moved 10 right and turned to point down.
    s.execute("paint.setGradientGeom", &json!({"start": [210, 200], "end": [210, 300]})).unwrap();
    assert!(close(geom(&s, id).focal.unwrap(), Point::new(200.0, 160.0)), "{:?}", geom(&s, id));
    // The aspect ratio (Gradient panel) squashes it with the ellipse.
    s.execute("paint.editGradient", &json!({"aspect": 50})).unwrap();
    assert!(close(geom(&s, id).focal.unwrap(), Point::new(205.0, 160.0)), "{:?}", geom(&s, id));
    // Transforming the object maps it.
    s.execute("object.move", &json!({"dx": 5, "dy": 7})).unwrap();
    assert!(close(geom(&s, id).focal.unwrap(), Point::new(210.0, 167.0)), "{:?}", geom(&s, id));
    s.execute("object.transform", &json!({"matrix": [0, 1, -1, 0, 0, 0]})).unwrap();
    assert!(close(geom(&s, id).focal.unwrap(), Point::new(-167.0, 210.0)), "{:?}", geom(&s, id));
}

#[test]
fn the_focal_point_round_trips_through_params_and_the_native_format() {
    let (mut s, id) = radial();
    s.execute("paint.setGradientGeom", &json!({"focal": [170, 190], "aspect": 80})).unwrap();
    let want = geom(&s, id);
    // Gradient params (what swatches and agents read) carry it, and give it back.
    let Paint::Gradient(g) = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() else { panic!("a gradient fill") };
    let params = vectorcraft_tools::params::gradient_params(&g);
    assert_eq!(params["focal"], json!([170.0, 190.0]));
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setFill", &json!({ "gradient": params })).unwrap();
    assert_eq!(geom(&s, id), want);
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let Paint::Gradient(g) = back.node(id).unwrap().appearance.fill_paint() else { panic!("gradient lost") };
    assert_eq!(g.geom, Some(want));
}

/// The params of a radial gradient with an aspect ratio below those it is drawn with give the ratio and the
/// focal point that it is drawn with, so the art they are set on looks the same.
#[test]
fn the_params_of_a_radial_have_the_aspect_and_focal_point_it_is_drawn_with() {
    let (mut s, id) = radial();
    let Paint::Gradient(mut g) = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() else { panic!("a gradient fill") };
    let placed = geom(&s, id);
    // Halfway across an ellipse that is 0.01 pt across its vector, which is drawn 0.1 pt across.
    g.geom = Some(GradientGeom { aspect: 1e-4, focal: Some(Point::new(225.0, 200.005)), ..placed });
    let params = vectorcraft_tools::params::gradient_params(&g);
    s.execute("paint.setFill", &json!({ "gradient": params })).unwrap();
    let got = geom(&s, id);
    assert!((got.aspect - 1e-3).abs() < 1e-12, "{got:?}");
    assert!(close(got.focal.unwrap(), Point::new(225.0, 200.05)), "{got:?}");
}

/// The params of a gradient keep an aspect ratio past those that an edit can set, with a vector and
/// without one. The edits hold the ratio to their limits.
#[test]
fn an_aspect_past_the_limits_of_an_edit_round_trips_through_params() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};

    let (mut s, id) = radial();
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-12 * b.abs();
    let cases = [(GradientKind::Radial, 0.001), (GradientKind::Radial, 1000.0), (GradientKind::Diamond, 1000.0), (GradientKind::Conic, -1000.0)];
    for (kind, aspect) in cases {
        for placed in [true, false] {
            let mut g = GradientPaint::new(Gradient { kind, ..Gradient::default() });
            let shape = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect, focal: None };
            if placed {
                g.geom = Some(GradientGeom { start: Point::new(150.0, 150.0), end: Point::new(250.0, 150.0), ..shape });
            } else {
                g.shape = Some(shape);
            }
            let params = vectorcraft_tools::params::gradient_params(&g);
            s.execute("paint.setFill", &json!({"gradient": params})).unwrap();
            let got = geom(&s, id);
            assert!(near(got.aspect, aspect), "{kind:?} at {aspect}, placed: {placed}: {got:?}");
        }
    }
    // A ratio whose extent would be flat or not finite is held to the nearest one that is drawn. The canvas squashes the
    // circle of a radial gradient with fewer digits, so its ratios end earlier.
    for (kind, percent, held) in
        [("radial", 1e300, 1e4), ("radial", 1e-4, 1e-3), ("diamond", 1e300, 1e12), ("diamond", 0.0, 1e-12), ("conic", -1e300, -1e12)]
    {
        let params = json!({"kind": kind, "aspect": percent, "start": [150, 150], "end": [250, 150]});
        s.execute("paint.setFill", &json!({"gradient": params})).unwrap();
        let got = geom(&s, id);
        assert!(near(got.aspect, held), "{kind} at {percent}%: {got:?}");
        assert!(got.diamond_frame().is_some(), "{kind} at {percent}%: {got:?} has an extent");
    }
    for (command, aspect, held) in [("paint.editGradient", -0.1, -0.005), ("paint.setGradientGeom", -1.0e6, -327.67)] {
        s.execute(command, &json!({"aspect": aspect})).unwrap();
        assert!(near(geom(&s, id).aspect, held), "{command}: {:?}", geom(&s, id));
    }
}

/// `focalOffset` places the focal point of a gradient without a vector on each object it fits, in
/// fractions of the ellipse's radii, and a swatch made with it keeps the place.
#[test]
fn a_focal_offset_places_the_focal_point_on_each_object() {
    let (mut s, a) = radial();
    let r = s.execute("shape.rectangle", &json!({"x": 400, "y": 100, "width": 100, "height": 100})).unwrap();
    let b = NodeId(r["id"].as_u64().unwrap());
    let oval = json!({"kind": "radial", "aspect": 50, "focalOffset": [0.4, -0.2]});
    s.execute("paint.setFill", &json!({"ids": [a.0, b.0], "gradient": oval})).unwrap();
    for (id, focal) in [(a, Point::new(240.0, 190.0)), (b, Point::new(470.0, 145.0))] {
        let g = geom(&s, id);
        assert!(g.aspect == 0.5 && g.focal.is_some_and(|f| close(f, focal)), "{g:?}");
    }
    s.execute("swatch.new", &json!({"name": "Oval", "gradient": oval})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [b.0], "color": "#ff0000"})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [b.0], "swatch": "Oval"})).unwrap();
    let g = geom(&s, b);
    assert!(g.focal.is_some_and(|f| close(f, Point::new(470.0, 145.0))), "{g:?}");
    // An offset past the edge: the focal point is pulled inside the ellipse in its direction.
    let diagonal = 49.5 * std::f64::consts::FRAC_1_SQRT_2;
    let far = Point::new(450.0 + diagonal, 150.0 + diagonal);
    for (offset, focal) in [([3.0, 0.0], Point::new(499.5, 150.0)), ([1.7e308, 1.7e308], far)] {
        s.execute("paint.setFill", &json!({"ids": [b.0], "gradient": {"kind": "radial", "focalOffset": offset}})).unwrap();
        assert!(geom(&s, b).focal.is_some_and(|f| close(f, focal)), "{offset:?}: {:?}", geom(&s, b));
    }

    let (before, steps) = (geom(&s, b), undo_len(&s));
    for bad in [
        json!({"kind": "conic", "focalOffset": [0.4, 0]}),
        json!({"focalOffset": [0.4, 0]}),
        json!({"kind": "radial", "focalOffset": [0.4]}),
        json!({"kind": "radial", "focalOffset": [0.4, "x"]}),
        json!({"kind": "radial", "start": [0, 0], "end": [10, 0], "focalOffset": [0.4, 0]}),
        json!({"kind": "radial", "focal": [10, 0], "focalOffset": [0.4, 0]}),
    ] {
        let e = s.execute("paint.setFill", &json!({"ids": [b.0], "gradient": bad})).unwrap_err().to_string();
        assert!(e.contains("focalOffset"), "{e}");
    }
    assert_eq!((geom(&s, b), undo_len(&s)), (before, steps));
}

#[test]
fn the_radial_annotator_drags_the_focal_dot_the_aspect_handle_and_the_ring() {
    let (mut s, id) = radial();
    let v = ViewInfo::default();
    s.select_tool("gradient", v).unwrap();
    let drag = |s: &mut Session, pts: &[(f64, f64)]| {
        let n = undo_len(s);
        for (i, (x, y)) in pts.iter().enumerate() {
            let kind = [PointerKind::Down, PointerKind::Drag][i.min(1)];
            s.pointer(&PointerEvent::new(kind, *x, *y).with_mods(Mods::default()), v).unwrap();
        }
        let (x, y) = pts[pts.len() - 1];
        s.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();
        assert_eq!(undo_len(s), n + 1, "one undo step");
    };
    // The focal dot sits on the centre: dragging it moves only the focal point.
    drag(&mut s, &[(200.0, 200.0), (180.0, 195.0), (170.0, 190.0)]);
    let g = geom(&s, id);
    assert_eq!((g.start, g.focal), (Point::new(200.0, 200.0), Some(Point::new(170.0, 190.0))));
    // Back onto the centre, it centres.
    drag(&mut s, &[(170.0, 190.0), (190.0, 195.0), (200.5, 200.5)]);
    assert_eq!(geom(&s, id).focal, None);
    // The handle across the bar (100 pt above the centre) sets the aspect ratio.
    drag(&mut s, &[(200.0, 100.0), (200.0, 120.0), (200.0, 150.0)]);
    assert!((geom(&s, id).aspect - 0.5).abs() < 1e-9, "{:?}", geom(&s, id));
    // The ellipse elsewhere rotates it, keeping its radius: from its bottom round to its left
    // turns the vector a quarter clockwise, to point down.
    drag(&mut s, &[(200.0, 250.0), (170.0, 240.0), (150.0, 200.0)]);
    let g = geom(&s, id);
    assert!(close(g.end, Point::new(200.0, 300.0)) && (g.aspect - 0.5).abs() < 1e-9, "{g:?}");
}
