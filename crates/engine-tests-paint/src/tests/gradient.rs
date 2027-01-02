//! Gradients through commands: lossless, validated params (M3.14), transforms (M3.15), the active
//! proxy and type (M3.16) and the interactive annotator (M3.17).

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

include!("../../../engine/src/tests/support/gradient.rs");

fn node(s: &Session, id: NodeId) -> &vectorcraft_doc::Node {
    s.doc().unwrap().doc.node(id).unwrap()
}

fn fill_gradient(s: &Session, id: NodeId) -> GradientPaint {
    match node(s, id).appearance.fill_paint() {
        Paint::Gradient(g) => *g,
        p => panic!("expected a gradient fill, got {p:?}"),
    }
}

/// `midpoints` picks the curve midpoints are drawn with, keeps the midpoints themselves, and is one
/// undo step, or none when it changes nothing. A name that is no curve is an error.
#[test]
fn commands_set_the_curve_of_midpoints() {
    use vectorcraft_color::MidpointCurve;
    let mut s = session();
    let id = rect(&mut s, 60.0, 60.0, 90.0, 90.0);
    let stops = json!([{"offset": 0, "color": "#000000", "midpoint": 0.8}, {"offset": 1, "color": "#ffffff"}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
    let straight = fill_gradient(&s, id).gradient;
    assert_eq!(straight.midpoints, MidpointCurve::Straight, "the default");
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = undo(&s);
    s.execute("paint.editGradient", &json!({"midpoints": "smooth"})).unwrap();
    let smooth = fill_gradient(&s, id).gradient;
    assert_eq!((smooth.midpoints, &smooth.stops, undo(&s)), (MidpointCurve::Smooth, &straight.stops, before + 1));
    s.execute("paint.editGradient", &json!({"midpoints": "smooth"})).unwrap();
    assert_eq!(undo(&s), before + 1, "nothing changed");
    for bad in [json!("curved"), json!(true)] {
        let e = s.execute("paint.editGradient", &json!({"midpoints": bad})).unwrap_err().to_string();
        assert!(e.contains("`midpoints` must be straight or smooth"), "{bad}: {e}");
        assert!(s.execute("paint.setFill", &json!({"gradient": {"midpoints": bad}})).is_err(), "{bad}");
    }
    assert_eq!(fill_gradient(&s, id).gradient, smooth);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fill_gradient(&s, id).gradient, straight);
}

#[test]
fn commands_take_contour_gradients_while_the_panels_do_not_offer_them() {
    let mut s = session();
    assert!(!s.prefs.show_contour_gradient, "the preference is off by default");
    let gradient = json!({"kind": "contour", "contour": {"direction": "outward", "distance": 14.0}});
    let contour = |paint: Paint| match paint {
        Paint::Gradient(g) => g.contour().map(|c| c.distance),
        _ => None,
    };

    let edited = rect(&mut s, 60.0, 60.0, 90.0, 90.0);
    s.execute("paint.editGradient", &gradient).unwrap();
    assert_eq!(contour(node(&s, edited).appearance.fill_paint()), Some(14.0));

    let painted = rect(&mut s, 200.0, 60.0, 90.0, 90.0);
    s.execute("paint.setStroke", &json!({"gradient": gradient})).unwrap();
    assert_eq!(contour(node(&s, painted).appearance.stroke_paint()), Some(14.0));

    s.execute("swatch.new", &json!({"name": "Edge", "gradient": gradient})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Edge"})).unwrap();
    let fill = fill_gradient(&s, painted);
    assert_eq!((fill.contour().map(|c| c.distance), fill.swatch.as_deref()), (Some(14.0), Some("Edge")));
}

/// A swatch given together with a gradient paints as the swatch alone: the aspect ratio of the gradient is not read.
#[test]
fn a_swatch_given_with_a_gradient_takes_no_aspect_from_it() {
    let mut s = session();
    let id = rect(&mut s, 60.0, 60.0, 90.0, 40.0);
    let radial = json!({"kind": "radial", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    s.execute("swatch.new", &json!({"name": "Ball", "gradient": radial})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ball"})).unwrap();
    let alone = fill_gradient(&s, id);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ball", "gradient": {"aspect": 40}})).unwrap();
    assert_eq!(fill_gradient(&s, id), alone);
}

#[test]
fn contour_gradient_edits_keep_valid_geometry() {
    let mut s = session();
    let id = rect(&mut s, 60.0, 60.0, 90.0, 90.0);
    let params = json!({"gradient": {"kind": "contour", "contour": {"direction": "outward", "distance": 14.0}}});
    s.execute("paint.setFill", &params).unwrap();
    let before = fill_gradient(&s, id);
    let visible = node(&s, id).visual_bounds().unwrap();
    assert!(visible.width() > node(&s, id).geometric_bounds().unwrap().width());
    assert!(s.execute("paint.editGradient", &json!({"contour": {"distance": 0}})).is_err());
    assert_eq!(fill_gradient(&s, id), before);
    s.execute("paint.setFill", &json!({"defaultsOnly": true, "color": "#ff0000"})).unwrap();
    let default = s.paint.fill.clone();
    s.execute("paint.editGradient", &json!({"id":id.0,"contour": {"direction": "inward"}})).unwrap();
    assert_eq!(s.paint.fill, default, "geometry edits target the contour without changing the drawing default");
    let readback = vectorcraft_tools::params::gradient_params(&fill_gradient(&s, id));
    assert_eq!(readback["contour"], json!({"direction": "inward", "distance": 14.0}));
    assert!(node(&s, id).visual_bounds().unwrap().width() < visible.width());
    let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let opened = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(opened.node(id).unwrap().appearance.fill_paint(), node(&s, id).appearance.fill_paint());
    assert!(s.execute("object.expand", &json!({"object": false, "fill": true, "stroke": false})).unwrap_err().to_string().contains("Contour"));
    assert_eq!(opened.node(id).unwrap().appearance.fill_paint(), node(&s, id).appearance.fill_paint());
}

/// Sharp corners go through a command, the file and undo, and widen the bounds of a corner that
/// points out. Round ones, the default, leave no entry, and any other value is refused.
#[test]
fn contour_corners_are_set_read_back_and_undone() {
    let mut s = session();
    let r = s.execute("shape.polygon", &json!({"cx": 300, "cy": 300, "radius": 60, "sides": 3})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let contour = |s: &Session| vectorcraft_tools::params::gradient_params(&fill_gradient(s, id))["contour"].clone();
    s.execute("paint.editGradient", &json!({"kind": "contour", "contour": {"direction": "outward", "distance": 20}})).unwrap();
    assert_eq!(contour(&s), json!({"direction": "outward", "distance": 20.0}));
    let round = node(&s, id).visual_bounds().unwrap();

    for wrong in [json!("miter"), json!("Sharp"), json!(true), Value::Null] {
        let error = s.execute("paint.editGradient", &json!({"contour": {"corners": wrong}})).unwrap_err().to_string();
        assert!(error.contains("round or sharp"), "{wrong}: {error}");
        assert_eq!(contour(&s), json!({"direction": "outward", "distance": 20.0}), "{wrong} changes nothing");
    }
    s.execute("paint.editGradient", &json!({"contour": {"corners": "sharp"}})).unwrap();
    assert_eq!(contour(&s), json!({"direction": "outward", "distance": 20.0, "corners": "sharp"}));
    // The corner of a regular triangle reaches two distances.
    let sharp = node(&s, id).visual_bounds().unwrap();
    assert!((round.y0 - sharp.y0 - 20.0).abs() < 1e-3, "{sharp:?} with sharp corners, {round:?} with round ones");
    let opened = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(opened.node(id).unwrap().appearance.fill_paint(), node(&s, id).appearance.fill_paint());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(contour(&s), json!({"direction": "outward", "distance": 20.0}));
}

#[test]
fn a_contour_drawing_default_leaves_selected_vector_gradient_edits_available() {
    let mut s = session();
    let id = rect(&mut s, 60.0, 60.0, 90.0, 90.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setFill", &json!({"defaultsOnly": true, "gradient": {"kind": "contour"}})).unwrap();
    let default = s.paint.fill.clone();
    s.execute("paint.editGradient", &json!({"id": id.0, "angle": 40.0, "spread": "repeat"})).unwrap();
    let gradient = fill_gradient(&s, id);
    assert_eq!(gradient.angle, 40.0);
    assert!(gradient.gradient.is_spread());
    assert_eq!(s.paint.fill, default);
}

#[test]
fn contour_gradient_exports_write_an_image_and_report_the_conversion() {
    let mut s = session();
    rect(&mut s, 60.0, 60.0, 90.0, 90.0);
    s.execute("paint.editGradient", &json!({"kind": "contour", "contour": {"direction": "outward", "distance": 14.0}})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let (xml, warnings) = vectorcraft_svg::export_with_report(doc, &vectorcraft_svg::ExportOptions::default());
    assert!(xml.contains("<image"), "{xml}");
    assert!(warnings.iter().any(|w| w.contains("contour gradients")), "{warnings:?}");
    let raster = vectorcraft_svg::import(&xml).unwrap();
    let mut image = false;
    raster.walk(|n| image |= matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)));
    assert!(image, "SVG import reads back the exported image");

    for (command, options) in [
        ("document.exportPdf", json!({})),
        ("document.exportPdf", json!({"compatibility":"1.3"})),
        ("document.exportEps", json!({"previewFormat":"none", "thumbnails": false})),
    ] {
        let out = s.execute(command, &options).unwrap();
        let warnings = out["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("contour gradients"))), "{command}: {warnings:?}");
        let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
        if command == "document.exportPdf" {
            let readback = vectorcraft_pdf::import(&bytes).unwrap();
            let mut image = false;
            readback.walk(|n| image |= matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)));
            assert!(image, "PDF import reads back the exported image");
        } else {
            let marker = b"/ImageType";
            assert!(bytes.windows(marker.len()).any(|w| w == marker), "EPS should include a contour image");
        }
    }
}

#[test]
fn new_gradient_defaults_follow_the_cmyk_document_mode() {
    for kind in ["linear", "radial", "conic", "diamond", "freeform"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width":200,"height":200,"colorMode":"cmyk"})).unwrap();
        let id = rect(&mut s, 10.0, 10.0, 100.0, 100.0);
        s.execute("paint.editGradient", &json!({"kind":kind})).unwrap();
        let g = fill_gradient(&s, id);
        assert!(g.gradient.stops.len() >= 2, "{kind}: {:?}", g.gradient.stops);
        assert!(g.gradient.stops.iter().all(|stop| matches!(stop.color, Color::Cmyk { .. })), "{kind}: {:?}", g.gradient.stops);
        assert_eq!(g.freeform.is_some(), kind == "freeform", "{kind}");
        if let Some(freeform) = g.freeform {
            assert!(!freeform.points.is_empty());
            assert!(freeform.points.iter().all(|point| matches!(point.color, Color::Cmyk { .. })), "freeform points must use the same color model");
        }
    }
}

#[test]
fn editing_an_explicit_rgb_gradient_in_cmyk_keeps_its_color_model() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":200,"height":200,"colorMode":"cmyk"})).unwrap();
    let id = rect(&mut s, 10.0, 10.0, 100.0, 100.0);
    s.execute("paint.editGradient", &json!({"kind":"linear","keepModel":true})).unwrap();
    let before = fill_gradient(&s, id).gradient.stops;
    assert_eq!(before.len(), 2, "{before:?}");
    assert!(before.iter().all(|stop| matches!(stop.color, Color::Rgb { .. })));
    s.execute("paint.editGradient", &json!({"angle":45})).unwrap();
    assert_eq!(fill_gradient(&s, id).gradient.stops, before);
}

#[test]
fn drawing_a_new_gradient_vector_uses_cmyk_default_stops() {
    for stroke in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width":200,"height":200,"colorMode":"cmyk"})).unwrap();
        let id = rect(&mut s, 10.0, 10.0, 100.0, 100.0);
        s.execute("paint.setGradientGeom", &json!({"start":[10,10],"end":[110,10],"stroke":stroke})).unwrap();
        let appearance = &node(&s, id).appearance;
        let paint = if stroke { appearance.stroke_paint() } else { appearance.fill_paint() };
        let Paint::Gradient(g) = paint else { panic!("not a gradient") };
        assert_eq!(g.gradient.stops.len(), 2, "stroke={stroke}: {:?}", g.gradient.stops);
        assert!(g.gradient.stops.iter().all(|stop| matches!(stop.color, Color::Cmyk { .. })), "stroke={stroke}: {:?}", g.gradient.stops);
    }
}

/// A three-stop freeform gradient with a 0.3 midpoint, partial opacity and a placed vector.
fn three_stops() -> GradientPaint {
    let stop = |offset, color, opacity, midpoint| GradientStop { opacity, midpoint, ..GradientStop::new(offset, color) };
    let mut g = GradientPaint::new(Gradient::new(
        GradientKind::Freeform,
        vec![
            stop(0.0, Color::rgb(1.0, 0.0, 0.0), 1.0, 0.3),
            stop(0.4, Color::cmyk(0.1, 0.2, 0.3, 0.4), 0.5, 0.5),
            stop(1.0, Color::gray(0.25), 0.75, 0.5),
        ],
    ));
    g.geom = Some(GradientGeom { start: Point::new(10.0, 20.0), end: Point::new(110.0, 70.0), aspect: 0.5, focal: None });
    g.angle = g.geom.unwrap().angle_deg();
    g
}

fn gradient_param(g: &GradientPaint) -> Value {
    json!({ "gradient": vectorcraft_tools::params::gradient_params(g) })
}

#[test]
fn gradient_params_round_trip_through_fill_and_swatches() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let g = three_stops();
    s.execute("paint.setFill", &gradient_param(&g)).unwrap();
    let got = fill_gradient(&s, id);
    assert_eq!(got.gradient.kind, GradientKind::Freeform);
    assert_eq!(got.gradient.stops, g.gradient.stops);
    let (a, b) = (got.geom.unwrap(), g.geom.unwrap());
    assert!(a.start.distance(b.start) < 1e-9 && a.end.distance(b.end) < 1e-9 && (a.aspect - b.aspect).abs() < 1e-9, "{a:?}");
    // The default for new art keeps all but the placement (new art fits it to itself), and saving
    // it as a swatch is lossless.
    assert_eq!(s.paint.fill, Paint::Gradient(Box::new(GradientPaint { geom: None, ..got.clone() })));
    let mut q = gradient_param(&g);
    q["name"] = json!("Three");
    s.execute("swatch.new", &q).unwrap();
    assert_eq!(s.doc().unwrap().doc.swatch("Three").unwrap().paint, Paint::Gradient(Box::new(got)));
}

#[test]
fn bad_gradients_are_rejected_without_editing() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let before = node(&s, id).appearance.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for bad in [
        json!({"stops": [{"offset": 0, "color": "#ff0000"}]}),
        json!({"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1}]}),
        json!({"stops": [{"offset": 0, "color": "#ff0000"}, {"color": "#000000"}]}),
        json!({"stops": [{"offset": "a", "color": "#ff0000"}, {"offset": 1, "color": "#000000"}]}),
        json!({"stops": "red"}),
        json!({"kind": "spiral"}),
        json!({"start": [0, 0]}),
        json!({"aspect": "wide"}),
    ] {
        assert!(s.execute("paint.setFill", &json!({ "gradient": bad })).is_err(), "accepted {bad}");
        // `start` isn't a paint.editGradient param (it would just apply the gradient).
        if bad.get("start").is_none() {
            assert!(s.execute("paint.editGradient", &bad).is_err(), "editGradient accepted {bad}");
        }
    }
    assert_eq!(node(&s, id).appearance, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// The gradient commands refuse a `reverse` or `stroke` that is not true or false, and an `angle`
/// or a stop's `tint` that is not a number, given as text or as another value of the wrong kind:
/// the object and the undo history stay as they were. True, false, numbers and null still work.
#[test]
fn gradient_commands_refuse_a_number_or_boolean_given_as_text() {
    use crate::tests::{not_a_number, not_a_switch, not_refused};
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    let red = s.execute("swatch.new", &json!({"color": "#ff0000", "global": true})).unwrap()["name"].clone();
    let stops = |tint: Value| json!([{"offset": 0, "color": "#ff0000", "swatch": red, "tint": tint}, {"offset": 1, "color": "#000000"}]);
    let calls = [
        not_a_switch("paint.editGradient", json!({"reverse": "true"}), "reverse"),
        not_a_switch("paint.editGradient", json!({"angle": 45, "stroke": "false"}), "stroke"),
        not_a_switch("paint.setGradientGeom", json!({"aspect": 50, "stroke": 0}), "stroke"),
        not_a_number("paint.editGradient", json!({"angle": "45"}), "angle"),
        ("paint.setFill".to_string(), json!({"gradient": {"angle": "45"}}), "`angle` must be a number, not \"45\"".to_string()),
        ("paint.editGradient".to_string(), json!({"stops": stops(json!("50"))}), "stop 0: `tint` must be a number".to_string()),
        ("paint.setFill".to_string(), json!({"gradient": {"stops": stops(json!([50]))}}), "stop 0: `tint` must be a number".to_string()),
    ];
    let wrong = not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    s.execute("paint.editGradient", &json!({"angle": 30, "reverse": false, "stops": stops(json!(50))})).unwrap();
    let g = fill_gradient(&s, id);
    assert_eq!((g.angle, g.gradient.stops[0].tint), (30.0, 0.5));
}

/// A kind, a swatch name, a freeform Draw mode or a stroke mode that is not a string is refused,
/// by the commands that take a `gradient` and by `paint.editGradient`, instead of reading as left
/// out: the document and the undo history stay as they were.
#[test]
fn gradient_commands_refuse_a_name_that_is_not_a_string() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial"}})).unwrap();
    let stops = |swatch: Value| json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#000000", "swatch": swatch}]);
    let freeform = json!({"points": [{"at": [10, 10], "color": "#ff0000"}], "mode": 5});
    let call = |cmd: &str, p: Value, msg: &str| (cmd.to_string(), p, msg.to_string());
    let calls = [
        call("paint.setFill", json!({"gradient": {"kind": 5}}), "`kind` must be a string"),
        call("paint.setStroke", json!({"gradient": {"kind": null}}), "`kind` must be a string"),
        call("swatch.new", json!({"name": "Ramp", "gradient": {"kind": ["linear"]}}), "`kind` must be a string"),
        call("paint.setFill", json!({"gradient": {"swatch": 5}}), "`swatch` must be a string"),
        call("paint.setFill", json!({"gradient": {"stops": stops(json!(5))}}), "stop 1: `swatch` must be a string"),
        call("paint.setFill", json!({"gradient": {"kind": "freeform", "freeform": freeform}}), "freeform: `mode` must be a string"),
        call("paint.editGradient", json!({"kind": 5, "angle": 45}), "`kind` must be a string"),
        call("paint.editGradient", json!({"mode": 5, "angle": 45}), "`mode` must be a string"),
        call("paint.editGradient", json!({"strokeMode": 5, "angle": 45, "stroke": true}), "`strokeMode` must be a string"),
        call("paint.editGradient", json!({"kind": null, "angle": 45}), "`kind` must be a string"),
        call("paint.editGradient", json!({"mode": null, "angle": 45}), "`mode` must be a string"),
        call("paint.editGradient", json!({"strokeMode": null, "angle": 45, "stroke": true}), "`strokeMode` must be a string"),
        call("paint.editGradient", json!({"stops": stops(json!({}))}), "stop 1: `swatch` must be a string"),
    ];
    let wrong = crate::tests::not_refused(&mut s, &calls);
    assert!(wrong.is_empty(), "not refused: {wrong:#?}");
    // A null swatch names none, for the gradient and for a stop, and a saved step's null names are left out.
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial", "swatch": null, "stops": stops(json!(null))}})).unwrap();
    let g = fill_gradient(&s, id);
    assert_eq!((g.gradient.kind, &g.swatch, &g.gradient.stops[1].swatch), (GradientKind::Radial, &None, &None));
    s.replay("paint.editGradient", &json!({"kind": null, "mode": null, "strokeMode": null, "angle": 45})).unwrap();
    let g = fill_gradient(&s, id);
    assert_eq!((g.gradient.kind, g.angle), (GradientKind::Radial, 45.0));
    // Nor are they, or the number and switches, another edit beside a saved step's `stop`.
    for key in ["kind", "mode", "strokeMode", "angle", "reverse", "dither", "skipFreeform"] {
        let mut p = json!({"stop": {"index": 0, "opacity": 50}});
        p[key] = json!(null);
        assert!(s.execute("paint.editGradient", &p).is_err(), "a null `{key}` in a new command");
        assert_eq!(fill_gradient(&s, id).gradient.stops[0].opacity, 1.0, "{key}");
        s.replay("paint.editGradient", &p).unwrap_or_else(|e| panic!("a saved null `{key}`: {e}"));
        assert_eq!(fill_gradient(&s, id).gradient.stops[0].opacity, 0.5, "{key}");
        s.execute("paint.editGradient", &json!({"stop": {"index": 0, "opacity": 100}})).unwrap();
    }
}

#[test]
fn stop_opacity_and_offsets_are_normalised() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute(
        "paint.setFill",
        &json!({"gradient": {"stops": [{"offset": 1.5, "color": "#000000", "opacity": 50}, {"offset": -1, "color": "#ffffff", "opacity": 0.25, "midpoint": 0.99}]}}),
    )
    .unwrap();
    let g = fill_gradient(&s, id);
    // Sorted, offsets clamped, 0..100 opacity normalised, midpoint clamped to the diamond's range.
    let st = &g.gradient.stops;
    assert_eq!((st[0].offset, st[0].opacity, st[0].midpoint), (0.0, 0.25, 0.87));
    assert_eq!((st[1].offset, st[1].opacity), (1.0, 0.5));
    assert!(g.geom.is_none());
}

#[test]
fn geometry_and_aspect_in_one_call() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial", "start": [200, 150], "end": [260, 150], "aspect": 40}})).unwrap();
    let geom = fill_gradient(&s, id).geom.unwrap();
    assert_eq!((geom.start, geom.end), (Point::new(200.0, 150.0), Point::new(260.0, 150.0)));
    assert!((geom.aspect - 0.4).abs() < 1e-9);
    // An aspect without a vector places the gradient on the object's bounds so the aspect sticks.
    s.execute("paint.setStroke", &json!({"gradient": {"kind": "radial", "aspect": 25}})).unwrap();
    let Paint::Gradient(sg) = node(&s, id).appearance.stroke_paint() else { panic!() };
    let geom = sg.geom.unwrap();
    assert_eq!(geom.start, Point::new(200.0, 150.0));
    assert!((geom.aspect - 0.25).abs() < 1e-9 && (geom.length() - 100.5).abs() < 1e-9, "fits the stroke-inflated bounds: {geom:?}");
    // appearance.setItem takes the same gradient object.
    let g = three_stops();
    let mut q = gradient_param(&g);
    q["index"] = json!(0);
    s.execute("appearance.setItem", &q).unwrap();
    assert_eq!(fill_gradient(&s, id).gradient, g.gradient);
}

// ---------- M3.15: gradients follow every transform ----------

fn fill_geom(s: &Session, id: NodeId) -> GradientGeom {
    fill_gradient(s, id).geom.expect("placed")
}

#[test]
fn rotate_reflect_and_scale_carry_unplaced_gradients() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 50.0);
    s.execute("paint.setFill", &json!({"gradient": {}})).unwrap();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert!(fill_gradient(&s, id).geom.is_none(), "a move keeps refitting");
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let g = fill_geom(&s, id);
    assert!((g.end.x - g.start.x).abs() < 1e-9 && (g.length() - 100.0).abs() < 1e-9, "vertical after a 90° turn: {g:?}");
    s.execute("object.reflect", &json!({"axis": "horizontal", "basis": "page"})).unwrap();
    let r = fill_geom(&s, id);
    // The vertical vector is centred on the object, so the reflection across the page's
    // horizontal axis swaps its ends.
    assert!(r.start.distance(g.end) < 1e-9 && r.end.distance(g.start) < 1e-9, "{g:?} → {r:?}");

    // A circle's radial gradient becomes an ellipse under a non-uniform scale.
    let c = s.execute("shape.ellipse", &json!({"x": 300, "y": 300, "width": 100, "height": 100})).unwrap();
    let c = NodeId(c["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial"}})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    let e = fill_geom(&s, c);
    assert!((e.aspect - 0.5).abs() < 1e-9 && (e.length() - 100.0).abs() < 1e-9, "{e:?}");
}

#[test]
fn a_radial_gradient_scaled_nearly_flat_scales_back() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 200.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial"}})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"start": [100, 50], "end": [200, 50], "aspect": 50})).unwrap();
    let mut scale = |sy: f64| {
        s.execute("object.scale", &json!({"sx": 100, "sy": sy, "origin": [100, 50], "basis": "page"})).unwrap();
        fill_geom(&s, id)
    };
    scale(0.001);
    let thin = scale(0.001);
    assert!((thin.aspect / 5e-11 - 1.0).abs() < 1e-9 && (thin.length() - 100.0).abs() < 1e-9, "{thin:?}");
    scale(1e7);
    let back = scale(1e7);
    assert!((back.aspect - 0.5).abs() < 1e-9 && (back.length() - 100.0).abs() < 1e-9, "{back:?}");
}

#[test]
fn free_distort_maps_gradients_once() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {}})).unwrap();
    // An affine distort (a sheared parallelogram) maps the gradient exactly like object.transform.
    s.execute("object.distort", &json!({"corners": [[20, 0], [120, 0], [100, 100], [0, 100]]})).unwrap();
    let g = fill_geom(&s, id);
    let mut want = GradientGeom::fit(GradientKind::Linear, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
    want.transform(craft_geom::Affine::new([1.0, 0.0, -0.2, 1.0, 20.0, 0.0]), GradientKind::Linear);
    assert!(g.start.distance(want.start) < 1e-6 && g.end.distance(want.end) < 1e-6, "{g:?} vs {want:?}");
}

// ---------- M3.16: the active proxy and type objects ----------

fn text(s: &mut Session, x: f64, y: f64) -> NodeId {
    let r = s.execute("text.create", &json!({"x": x, "y": y, "text": "Gradient", "size": 40})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn text_obj(s: &Session, id: NodeId) -> &vectorcraft_doc::TextObject {
    match &node(s, id).kind {
        vectorcraft_doc::NodeKind::Text(t) => t,
        k => panic!("not text: {k:?}"),
    }
}

fn run_gradient(p: &Paint) -> &GradientPaint {
    match p {
        Paint::Gradient(g) => g,
        p => panic!("expected a gradient, got {p:?}"),
    }
}

#[test]
fn stop_patch_keeps_coincident_stops_in_order_when_location_is_unchanged() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"stops": [{"offset": 0.5, "color": "#ff0000"}, {"offset": 0.5, "color": "#0000ff"}]}})).unwrap();
    let before = fill_gradient(&s, id);
    assert_eq!(before.gradient.stops.len(), 2);
    assert_ne!(before.gradient.stops[0].color, before.gradient.stops[1].color);
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("paint.editGradient", &json!({"stop": {"index": 0, "offset": 0.5}})).unwrap();
    assert_eq!(fill_gradient(&s, id), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// A location given to one stop moves that stop of each selected ramp, past the stops there, and keeps the other stops.
#[test]
fn a_stop_location_moves_the_stop_of_each_selected_ramp() {
    let mut s = session();
    let ramp = |s: &mut Session, x: f64, middle: f64| {
        let id = rect(s, x, 0.0, 100.0, 100.0);
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.2, "color": "#00ff00"}, {"offset": middle, "color": "#0000ff"}]);
        s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
        id
    };
    let ids = [ramp(&mut s, 0.0, 0.4), ramp(&mut s, 200.0, 0.8)];
    s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
    s.execute("paint.editGradient", &json!({"stop": {"index": 1, "offset": 0.6}})).unwrap();
    let hexes = ids.map(|id| fill_gradient(&s, id).gradient.stops.iter().map(|stop| stop.color.to_hex()).collect::<Vec<_>>());
    assert_eq!(hexes[0], ["#ff0000", "#0000ff", "#00ff00"], "past the stop at 40 percent");
    assert_eq!(hexes[1], ["#ff0000", "#00ff00", "#0000ff"], "before the stop at 80 percent");
}

#[test]
fn review_11354_art_stop_noop_keeps_defaults_and_remembered_gradient() {
    let mut s = session();
    let solid = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let original = node(&s, solid).appearance.clone();
    s.execute("paint.editGradient", &json!({"kind": "linear", "defaultsOnly": true})).unwrap();
    let default = s.paint.fill.clone();
    let remembered = s.last_gradient.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let patch = json!({"index": 0, "opacity": 0.25});
    s.execute("paint.editGradient", &json!({"id": solid.0, "stop": patch})).unwrap();
    assert_eq!(node(&s, solid).appearance, original);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert_eq!(s.paint.fill, default, "a stop edit that skips all art must preserve the default");
    assert_eq!(s.last_gradient, remembered);
    let next = rect(&mut s, 120.0, 0.0, 100.0, 100.0);
    assert_eq!(fill_gradient(&s, next).gradient, run_gradient(&default).gradient);

    s.execute("paint.editGradient", &json!({"stop": patch})).unwrap();
    s.execute("paint.editGradient", &json!({"defaultsOnly": true, "stop": {"index": 0, "opacity": 0.75}})).unwrap();
    let remembered = s.last_gradient.clone();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("paint.editGradient", &json!({"id": next.0, "stop": patch})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert_eq!(run_gradient(&s.paint.fill).gradient.stops[0].opacity, 0.75, "an already matching art stop must preserve the default");
    assert_eq!(s.last_gradient, remembered, "an already matching art stop must preserve the remembered gradient");

    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.editGradient", &json!({"stop": patch})).unwrap();
    assert_eq!(run_gradient(&s.paint.fill).gradient.stops[0].opacity, 0.25);
}

#[test]
fn stop_patch_preserves_distinct_text_runs_and_undo() {
    for stroke in [false, true] {
        let mut s = session();
        let id = text(&mut s, 100.0, 200.0);
        s.execute(
            "paint.editGradient",
            &json!({"stroke": stroke, "stops": [
                {"offset": 0, "color": "#ff0000", "opacity": 0.4},
                {"offset": 1, "color": "#0000ff", "midpoint": 0.3}
            ]}),
        )
        .unwrap();
        let node = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        let vectorcraft_doc::NodeKind::Text(t) = &mut node.kind else { panic!("the fixture must contain text") };
        if stroke {
            t.runs[0].style.stroke_width = 0.0;
        }
        let mut other = t.runs[0].clone();
        other.text = "Other".into();
        let paint = if stroke { &mut other.style.stroke } else { &mut other.style.fill };
        let Paint::Gradient(g) = paint else { panic!("the fixture must contain a gradient") };
        g.gradient.kind = GradientKind::Radial;
        g.gradient.stops[0].offset = 0.2;
        g.gradient.stops[0].opacity = 0.7;
        g.gradient.stops[1].color = Color::BLACK;
        t.runs.push(other);
        let before = s.doc().unwrap().doc.clone();
        let runs = text_obj(&s, id).runs.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let params = json!({"stroke": stroke, "stop": {"index": 0, "color": "#00ff00"}, "keepModel": true});
        s.execute("paint.editGradient", &params).unwrap();
        for (was, now) in runs.iter().zip(&text_obj(&s, id).runs) {
            let mut expected = was.clone();
            let paint = if stroke { &mut expected.style.stroke } else { &mut expected.style.fill };
            let Paint::Gradient(g) = paint else { panic!("the fixture must contain a gradient") };
            g.gradient.stops[0].set_color(Color::from_hex("#00ff00").unwrap(), None);
            g.swatch = None;
            assert_eq!(now, &expected);
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        s.execute("paint.editGradient", &params).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "an unchanged stop adds no undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn stop_patch_preserves_lower_appearance_rows_in_a_group() {
    for grouped in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
        s.execute("appearance.addFill", &json!({})).unwrap();
        let top = node(&s, a).appearance.items.iter().rposition(|row| row.is_fill()).unwrap();
        s.execute("paint.setFill", &json!({"item": top, "color": "#00ff00"})).unwrap();
        let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
        s.execute("paint.editGradient", &json!({"item": 0, "kind": "radial"})).unwrap();
        s.execute("appearance.addFill", &json!({})).unwrap();
        let top = node(&s, b).appearance.items.iter().rposition(|row| row.is_fill()).unwrap();
        s.execute("paint.setFill", &json!({"item": top, "color": "#0000ff"})).unwrap();
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        if grouped {
            s.execute("object.group", &json!({})).unwrap();
        }
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("paint.editGradient", &json!({"item": 0, "target": "contents", "stop": {"index": 0, "color": "#ff00ff"}})).unwrap();
        for id in [a, b] {
            let mut expected = before.node(id).unwrap().appearance.clone();
            let Paint::Gradient(mut g) = expected.paint_at(Some(0), true).unwrap().clone() else { panic!("the fixture must contain a gradient") };
            g.gradient.stops[0].set_color(Color::from_hex("#ff00ff").unwrap(), None);
            g.swatch = None;
            expected.set_paint_at(Some(0), true, Paint::Gradient(g));
            assert_eq!(node(&s, id).appearance, expected);
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before);
    }
}

#[test]
fn stop_patch_rejects_invalid_fields_without_edits() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#003399"})).unwrap();
    s.execute("paint.editGradient", &json!({})).unwrap();
    for stop in [
        json!({}),
        json!({"index": -1, "color": "#ff0000"}),
        json!({"index": 0, "color": "invalid"}),
        json!({"index": 0, "colorMode": "unknown"}),
        json!({"index": 0, "opacity": "half"}),
        json!({"index": 0, "opacity": -1}),
        json!({"index": 0, "opacity": 101}),
        json!({"index": 0, "offset": -0.1}),
        json!({"index": 0, "offset": 1.1}),
        json!({"index": 0, "swatch": "Ink", "tint": -1}),
        json!({"index": 0, "swatch": "Ink", "tint": 101}),
        json!({"index": 0, "swatch": ""}),
        json!({"index": 0, "swatch": "Missing"}),
        json!({"index": 0, "swatch": "Ink", "color": "invalid"}),
        json!({"index": 0, "color": "#ff0000", "extra": true}),
        json!({"index": 0, "colorMode": "rgb", "color": "#ff0000"}),
    ] {
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        assert!(s.execute("paint.editGradient", &json!({"stop": stop})).is_err(), "{stop}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    }
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    assert!(s.execute("paint.editGradient", &json!({"stop": {"index": 0, "color": "#ff0000"}})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// `colorMode` cmyk gives a stop and a freeform point the inks Document Color Mode gives their
/// colors, and a stop that is CMYK already keeps its own.
#[test]
fn color_mode_cmyk_separates_a_stop_and_a_point_through_the_color_settings() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let ink = Color::cmyk(0.12, 0.34, 0.56, 0.07);
    let stops = json!([{"offset": 0, "color": "#53aadf"}, {"offset": 1, "color": ink}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
    for index in [0, 1] {
        s.execute("paint.editGradient", &json!({"stop": {"index": index, "colorMode": "cmyk"}})).unwrap();
    }
    let want = Color::rgb8(83, 170, 223).separated();
    let stops = fill_gradient(&s, id).gradient.stops;
    assert_eq!([stops[0].color, stops[1].color], [want, ink]);

    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("paint.freeform.setPoint", &json!({"index": 0, "color": "#53aadf"})).unwrap();
    s.execute("paint.freeform.setPoint", &json!({"index": 0, "colorMode": "cmyk"})).unwrap();
    assert_eq!(fill_gradient(&s, id).freeform.unwrap().points[0].color, want);
}

/// Two selected freeform fills with different colors and models at point 1.
fn two_freeform_fills() -> (Session, [NodeId; 2]) {
    let mut s = session();
    let ids = [rect(&mut s, 0.0, 0.0, 100.0, 100.0), rect(&mut s, 150.0, 0.0, 100.0, 100.0)];
    let colors = [Color::rgb8(83, 170, 223), Color::cmyk(0.12, 0.34, 0.56, 0.07)];
    for ((id, x), color) in ids.into_iter().zip([0.0, 150.0]).zip(colors) {
        let points = json!([
            {"at": [x + 10.0, 20.0], "color": "#115533"},
            {"at": [x + 60.0, 70.0], "color": color, "opacity": 0.7, "spread": 0.25}
        ]);
        s.execute("paint.setFill", &json!({"id": id.0, "keepModel": true, "gradient": {"kind": "freeform", "freeform": {"points": points}}}))
            .unwrap();
        assert_eq!(fill_gradient(&s, id).freeform.unwrap().points[1].color, color);
    }
    s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
    (s, ids)
}

/// Invert and Complement use each point's own color. One undo restores both fills.
#[test]
fn freeform_point_recolor_uses_each_points_own_color() {
    type Change = fn(&Color) -> Color;
    let (mut s, ids) = two_freeform_fills();
    let original = s.doc().unwrap().doc.clone();
    let before = ids.map(|id| fill_gradient(&s, id));
    let undo = s.doc().unwrap().history.undo.len();
    let cases: [(&str, Change); 2] = [("invert", Color::invert_keep_model), ("complement", Color::complement_keep_model)];
    for (recolor, change) in cases {
        s.execute("paint.freeform.setPoint", &json!({"index": 1, "recolor": recolor})).unwrap();
        for (id, mut expected) in ids.into_iter().zip(before.clone()) {
            let mut freeform = expected.freeform.clone().unwrap();
            let point = &mut freeform.points[1];
            let color = change(&point.color);
            assert_ne!(point.color, color);
            point.color = color;
            expected.set_freeform(freeform);
            assert_eq!(fill_gradient(&s, id), expected, "{recolor} changes only point 1's color");
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, original);
    }
}

/// Invalid or conflicting recolor parameters leave the document and undo history alone.
#[test]
fn freeform_point_recolor_refuses_invalid_or_conflicting_params() {
    let (mut s, _) = two_freeform_fills();
    let original = s.doc().unwrap().doc.clone();
    let steps = |s: &Session| {
        let history = &s.doc().unwrap().history;
        (history.undo.len(), history.redo.len())
    };
    let before = steps(&s);
    for params in [
        json!({"index": 1, "recolor": "reverse"}),
        json!({"index": 1, "recolor": null}),
        json!({"index": 1, "recolor": 1}),
        json!({"index": 1, "recolor": "invert", "color": "#ffffff"}),
        json!({"index": 1, "recolor": "complement", "colorMode": "rgb"}),
    ] {
        let error = s.execute("paint.freeform.setPoint", &params).unwrap_err().to_string();
        assert!(error.contains("`recolor`"), "{params}: {error}");
        assert_eq!(s.doc().unwrap().doc, original, "{params}");
        assert_eq!(steps(&s), before, "{params}");
    }
}

#[test]
fn stop_patch_preserves_other_points_in_a_freeform_default() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("paint.freeform.addPoint", &json!({"at": [20, 30], "color": "#0000ff"})).unwrap();
    let mut expected = fill_gradient(&s, id);
    s.execute("select.none", &json!({})).unwrap();
    s.paint.fill = Paint::Gradient(Box::new(expected.clone()));
    s.execute("paint.editGradient", &json!({"stop": {"index": 0, "color": "#ff0000"}, "keepModel": true})).unwrap();
    let mut freeform = expected.freeform.clone().unwrap();
    freeform.points[0].color = Color::from_hex("#ff0000").unwrap();
    expected.set_freeform(freeform);
    expected.swatch = None;
    assert_eq!(s.paint.fill, Paint::Gradient(Box::new(expected)));
}

#[test]
fn stop_patch_keeps_existing_models_and_stores_new_colors_in_the_document_mode() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute(
        "paint.setFill",
        &json!({"gradient": {"stops": [
        {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}
    ]}, "keepModel": true}),
    )
    .unwrap();
    let before = s.doc().unwrap().doc.clone();
    let mut expected = fill_gradient(&s, id);
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("paint.editGradient", &json!({"stop": {"index": 0, "color": "#ff0000"}})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.execute("paint.editGradient", &json!({"stop": {"index": 0, "color": "#00ff00"}})).unwrap();
    let now = fill_gradient(&s, id);
    assert!(matches!(now.gradient.stops[0].color, Color::Cmyk { .. }));
    expected.gradient.stops[0].color = now.gradient.stops[0].color;
    assert_eq!(now, expected, "the other stop keeps its native RGB model");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn gradient_vector_follows_the_active_proxy_or_an_item_index() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.toggleActive", &json!({})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"start": [0, 50], "end": [100, 50]})).unwrap();
    let ap = &node(&s, id).appearance;
    assert!(matches!(ap.fill_paint(), Paint::Solid { .. }), "the fill stays solid");
    let Paint::Gradient(g) = ap.stroke_paint() else { panic!("the stroke proxy is in front") };
    assert_eq!(g.geom.map(|g| (g.start, g.end)), Some((Point::new(0.0, 50.0), Point::new(100.0, 50.0))));
    // `index` targets one appearance item (item 0 is the fill), whichever proxy is in front.
    s.execute("paint.setGradientGeom", &json!({"start": [50, 0], "end": [50, 100], "index": 0})).unwrap();
    assert_eq!(fill_geom(&s, id).start, Point::new(50.0, 0.0));
    let err = s.execute("paint.setGradientGeom", &json!({"start": [0, 0], "end": [1, 1], "index": 7})).unwrap_err();
    assert!(err.to_string().contains("item 7"), "{err}");
}

#[test]
fn type_objects_take_the_vector_on_their_runs_in_text_space() {
    let mut s = session();
    let id = text(&mut s, 100.0, 200.0);
    s.execute("paint.setGradientGeom", &json!({"start": [100, 190], "end": [300, 190]})).unwrap();
    let t = text_obj(&s, id);
    let geom = run_gradient(&t.runs[0].style.fill).geom.unwrap();
    // Text space starts at the first baseline (100, 200).
    assert!(geom.start.distance(Point::new(0.0, -10.0)) < 1e-9 && geom.end.distance(Point::new(200.0, -10.0)) < 1e-9, "{geom:?}");
    // The annotator reads it back in document coordinates, and it turns with the text.
    let (_, doc) = node(&s, id).proxy_gradient(false, None).unwrap();
    assert!(doc.start.distance(Point::new(100.0, 190.0)) < 1e-9, "{doc:?}");
    s.execute("object.rotate", &json!({"angle": 90, "origin": [100, 200]})).unwrap();
    let (_, doc) = node(&s, id).proxy_gradient(false, None).unwrap();
    assert!(doc.start.distance(Point::new(90.0, 200.0)) < 1e-9 && doc.end.distance(Point::new(90.0, 0.0)) < 1e-9, "{doc:?}");
    // paint.setFill's vector is in document coordinates too.
    s.execute("paint.setFill", &json!({"gradient": {"start": [90, 200], "end": [90, 100]}})).unwrap();
    let (_, doc) = node(&s, id).proxy_gradient(false, None).unwrap();
    assert!(doc.end.distance(Point::new(90.0, 100.0)) < 1e-9, "{doc:?}");
    // A null `swatch` next to it names no swatch, so the vector still moves into text space.
    s.execute("paint.setFill", &json!({"gradient": {"start": [90, 200], "end": [90, 50]}, "swatch": null})).unwrap();
    let (_, doc) = node(&s, id).proxy_gradient(false, None).unwrap();
    assert!(doc.end.distance(Point::new(90.0, 50.0)) < 1e-9, "{doc:?}");
}

#[test]
fn aspect_works_on_type_and_run_strokes_fit_the_inflated_box() {
    let mut s = session();
    let id = text(&mut s, 100.0, 200.0);
    s.execute("paint.editGradient", &json!({"kind": "radial", "aspect": 50, "stroke": false})).unwrap();
    let t = text_obj(&s, id);
    let lb = t.local_bounds();
    let geom = run_gradient(&t.runs[0].style.fill).geom.expect("an aspect places the gradient");
    assert!((geom.aspect - 0.5).abs() < 1e-9 && geom.start.distance(lb.center()) < 1e-9, "{geom:?} on {lb:?}");
    // A stroke gradient fits the layout box grown by half the run's stroke weight.
    s.execute("paint.setStroke", &json!({"gradient": {}})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "radial", "aspect": 200, "stroke": true})).unwrap();
    let t = text_obj(&s, id);
    let w = t.runs[0].style.stroke_width;
    let geom = run_gradient(&t.runs[0].style.stroke).geom.unwrap();
    assert!((geom.length() - (lb.width().max(lb.height()) + w) / 2.0).abs() < 1e-9, "{geom:?}");
    // The Stroke proxy's vector lands on the runs' strokes.
    s.execute("paint.setGradientGeom", &json!({"start": [100, 190], "end": [150, 190], "stroke": true})).unwrap();
    let (g, doc) = node(&s, id).proxy_gradient(true, None).unwrap();
    assert!(doc.end.distance(Point::new(150.0, 190.0)) < 1e-9 && (doc.aspect - 2.0).abs() < 1e-9, "aspect kept: {doc:?}");
    assert_eq!(g.gradient.kind, GradientKind::Radial);
}

// ---------- M3.17: the interactive annotator ----------

/// A 100 × 100 rectangle at (100, 100) with a horizontal fill gradient across it, and the
/// Gradient tool.
fn annotated() -> (Session, NodeId) {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"start": [100, 150], "end": [200, 150]}})).unwrap();
    s.select_tool("gradient", crate::ViewInfo::default()).unwrap();
    (s, id)
}

fn gesture(s: &mut Session, events: &[(PointerKind, f64, f64)]) {
    for (k, x, y) in events {
        s.pointer(&PointerEvent::new(*k, *x, *y), crate::ViewInfo::default()).unwrap();
    }
}

#[test]
fn gradient_annotator_selects_marks_on_editable_art_in_a_mixed_graph_selection() {
    use vectorcraft_tools::Overlay;

    for kind in [GradientKind::Linear, GradientKind::Freeform] {
        let mut s = session();
        let generated = rect(&mut s, 20.0, 100.0, 100.0, 100.0);
        let editable = rect(&mut s, 200.0, 100.0, 100.0, 100.0);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(generated).unwrap().appearance.set_fill(marked_gradient(kind, 20.0, 2));
        doc.node_mut(editable).unwrap().appearance.set_fill(marked_gradient(kind, 200.0, 4));
        let graph_id = wrap_in_graph_design(doc, generated);

        let view = ViewInfo::default();
        s.select_tool("gradient", view).unwrap();
        s.execute("select.set", &json!({"ids": [generated.0, editable.0]})).unwrap();
        let swatches: Vec<_> = s
            .overlays(view)
            .into_iter()
            .filter_map(|o| match o {
                Overlay::Swatch { p, .. } => Some(p),
                _ => None,
            })
            .collect();
        assert_eq!(swatches.len(), 4, "{kind:?}");
        let last = swatches[3];
        gesture(&mut s, &[(PointerKind::Down, last.x, last.y), (PointerKind::Up, last.x, last.y)]);
        let (cmd, selected): (_, fn(&Session) -> Option<usize>) = if kind == GradientKind::Freeform {
            ("paint.freeform.selectPoint", Session::selected_freeform_point)
        } else {
            ("gradient.selectStop", Session::selected_stop)
        };
        assert_eq!(selected(&s), Some(3), "{kind:?}: the displayed mark can be selected");
        assert_eq!(s.proxy_source_id(false), Some((editable, None)));
        assert!(s.overlays(view).iter().any(|o| matches!(o, Overlay::Swatch { p, selected: true, .. } if *p == last)));
        assert!(s.execute(cmd, &json!({"index": 4})).is_err());
        assert_eq!(selected(&s), Some(3), "a refused index leaves the mark selected");
        if kind == GradientKind::Freeform {
            let before = fill_gradient(&s, editable);
            gesture(&mut s, &[(PointerKind::Down, 75.0, 170.0), (PointerKind::Up, 75.0, 170.0)]);
            assert_eq!(fill_gradient(&s, editable), before, "a click on generated art does not add a point to editable art");
            gesture(&mut s, &[(PointerKind::Down, 250.0, 180.0), (PointerKind::Up, 250.0, 180.0)]);
            assert_eq!(s.selected_freeform_point(), Some(4), "a click on editable art still adds a point");
        } else {
            s.execute("gradient.selectMidpoint", &json!({"index": 2})).unwrap();
            assert_eq!(s.selected_gradient_midpoint(), Some(2));
            assert_eq!(s.selected_stop(), None);
            assert!(s.execute("gradient.selectMidpoint", &json!({"index": 3})).is_err());
            assert_eq!(s.selected_gradient_midpoint(), Some(2), "a refused index leaves the midpoint selected");
        }

        s.execute("select.set", &json!({"ids": [generated.0]})).unwrap();
        assert_eq!(selected(&s), None);
        assert!(s.proxy_source_id(false).is_none());
        assert!(!s.overlays(view).iter().any(|o| matches!(o, Overlay::Swatch { .. })));

        s.execute("select.set", &json!({"ids": [graph_id.0, editable.0]})).unwrap();
        gesture(&mut s, &[(PointerKind::Down, last.x, last.y), (PointerKind::Up, last.x, last.y)]);
        assert_eq!(selected(&s), Some(3), "a selected graph must also skip its generated descendants");
        assert_eq!(s.proxy_source_id(false), Some((editable, None)));
    }
}

fn marked_gradient(kind: GradientKind, x: f64, count: usize) -> Paint {
    use vectorcraft_color::{Freeform, FreeformPoint};

    let color = Color::rgb(0.1, 0.2, 0.3);
    let stops = (0..count).map(|i| GradientStop::new(i as f32 / (count - 1) as f32, color)).collect();
    let mut g = GradientPaint::new(Gradient::new(kind, stops));
    if kind == GradientKind::Freeform {
        let points = (0..count).map(|i| FreeformPoint::new(Point::new(x + 14.0 + 23.0 * i as f64, 150.0), color)).collect();
        g.set_freeform(Freeform { points, ..Freeform::default() });
    }
    Paint::Gradient(Box::new(g))
}

pub(super) fn wrap_in_graph_design(doc: &mut vectorcraft_doc::Document, id: NodeId) -> NodeId {
    use std::sync::Arc;
    use vectorcraft_doc::Node;

    let layer = doc.layers[0].id;
    let art = doc.remove(id).unwrap();
    let design = Node::group(doc.alloc_id(), vec![art]);
    let mut series = Node::group(doc.alloc_id(), vec![Arc::new(design)]);
    series.extras_mut().series_index = Some(0);
    let mut graph = Node::group(doc.alloc_id(), vec![Arc::new(series)]);
    graph.extras_mut().graph = Some(Box::default());
    doc.insert(Some(layer), 0, graph).unwrap()
}

#[test]
fn gradient_proxy_skips_a_graph_with_only_generated_paint() {
    let mut s = session();
    let generated = rect(&mut s, 20.0, 100.0, 100.0, 100.0);
    let editable = rect(&mut s, 200.0, 100.0, 100.0, 100.0);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let fill = Paint::solid(Color::rgb(0.1, 0.2, 0.3));
    doc.node_mut(generated).unwrap().appearance.set_fill(fill.clone());
    doc.node_mut(editable).unwrap().appearance.set_fill(fill);
    let graph = wrap_in_graph_design(doc, generated);

    // What is selected, and the objects that the Fill proxy shows with the Selection tool and with the Gradient tool.
    for (selected, selection, gradient) in
        [(vec![graph.0, editable.0], Some(editable), Some(editable)), (vec![graph.0], Some(generated), None)]
    {
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        for (tool, shown) in [("selection", selection), ("gradient", gradient)] {
            s.select_tool(tool, ViewInfo::default()).unwrap();
            assert_eq!(s.proxy_source_id(false), shown.map(|id| (id, None)), "{selected:?} with {tool}");
        }
    }
}

/// An edit of graph design art alone changes nothing, but its params are checked also when the drawing
/// default is a gradient of a kind that does not take them.
#[test]
fn gradient_edits_of_design_art_alone_check_params_the_default_does_not_take() {
    let mut s = session();
    let art = rect(&mut s, 20.0, 100.0, 100.0, 100.0);
    wrap_in_graph_design(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), art);
    let before = node(&s, art).clone();
    let one_stop = json!([{"offset": 0, "color": "#ff0000"}]);
    let cases = [
        ("linear", json!({"contour": {"corners": "sharp"}}), json!({"contour": {"corners": "miter"}})),
        ("linear", json!({"contour": {"distance": 5}}), json!({"contour": {"distance": -5}})),
        ("linear", json!({"contour": {"direction": "inward"}}), json!({"contour": {"direction": "up"}})),
        ("linear", json!({"contour": {}}), json!({"contour": {}, "stops": one_stop})),
        ("contour", json!({"angle": 40}), json!({"angle": 40, "stops": one_stop})),
        ("contour", json!({"mode": "lines"}), json!({"mode": "circles"})),
    ];
    for (kind, right, wrong) in cases {
        s.execute("paint.setFill", &json!({"defaultsOnly": true, "gradient": {"kind": kind}})).unwrap();
        let default = s.paint.fill.clone();
        for (params, taken) in [(right, true), (wrong, false)] {
            let mut p = params.clone();
            p["ids"] = json!([art.0]);
            let reply = s.execute("paint.editGradient", &p);
            assert_eq!(reply.is_ok(), taken, "{kind} default, {params}: {reply:?}");
            assert_eq!((node(&s, art), &s.paint.fill), (&before, &default), "{kind} default, {params}");
        }
    }
}

fn freeform_frame(s: &mut Session, x: f64, count: usize) -> NodeId {
    use vectorcraft_doc::{Appearance, NodeKind};

    let reply = s.execute("text.create", &json!({"x": x, "y": 100, "area": {"width": 100, "height": 100}, "text": "Frame"})).unwrap();
    let id = NodeId(reply["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a type frame") };
    t.type_path_paint = Some(Box::new(Appearance::basic(marked_gradient(GradientKind::Freeform, x, count), Paint::None, 0.0)));
    id
}

#[test]
fn gradient_annotator_excludes_generated_type_paths_in_a_mixed_selection() {
    use vectorcraft_tools::Overlay;

    let mut s = session();
    let generated = freeform_frame(&mut s, 20.0, 2);
    let editable = freeform_frame(&mut s, 200.0, 4);
    wrap_in_graph_design(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), generated);
    let view = ViewInfo::default();
    s.select_tool("gradient", view).unwrap();
    s.execute("select.typePath", &json!({"ids": [generated.0, editable.0]})).unwrap();

    let last = s
        .overlays(view)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Swatch { p, .. } => Some(p),
            _ => None,
        })
        .next_back()
        .unwrap();
    gesture(&mut s, &[(PointerKind::Down, last.x, last.y), (PointerKind::Up, last.x, last.y)]);
    assert_eq!(s.selected_freeform_point(), Some(3));
    assert_eq!(s.proxy_source_id(false), Some((editable, None)));
    assert!(s.execute("paint.freeform.selectPoint", &json!({"typePath": generated.0, "index": 0})).is_err());

    let before = node(&s, generated).clone();
    s.execute("paint.freeform.setPoint", &json!({"index": 0, "color": "#f00000"})).unwrap();
    assert_eq!(node(&s, generated), &before);
}

#[test]
fn freeform_queries_and_implicit_point_edits_skip_generated_type_paths() {
    let mut s = session();
    let generated = freeform_frame(&mut s, 20.0, 2);
    let editable = freeform_frame(&mut s, 200.0, 4);
    wrap_in_graph_design(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), generated);
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.execute("select.typePath", &json!({"ids": [generated.0, editable.0]})).unwrap();

    let generated_before = node(&s, generated).clone();
    let editable_points = |s: &Session| node(s, editable).type_path_shape().unwrap().proxy_freeform(false, None).unwrap().0;
    let before = editable_points(&s);
    let index = before.points.len() - 1;
    s.execute("paint.freeform.selectPoint", &json!({"index": index})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(index));
    assert_eq!(s.proxy_freeform(false).unwrap().0, before);
    let reported = s.execute("paint.freeform.get", &json!({})).unwrap();
    assert_eq!(reported["points"].as_array().unwrap().len(), before.points.len());
    assert_eq!(reported["selected"], json!(index));

    s.execute("paint.freeform.setPoint", &json!({"opacity": 0.25})).unwrap();
    let after = editable_points(&s);
    assert_eq!(after.points[index].opacity, 0.25);
    assert_eq!(node(&s, generated), &generated_before);
    let reported = s.execute("paint.freeform.get", &json!({})).unwrap();
    assert_eq!(reported["points"][index]["opacity"], json!(0.25));
}

/// The active row is resolved against the editable frames only, so the proxy and the annotator show
/// the lower fill that a stop edit changes even when generated art lacks that row.
#[test]
fn gradient_annotator_resolves_the_active_frame_row_without_generated_type_paths() {
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, NodeKind, StrokeLayer};
    use vectorcraft_tools::Overlay;

    let mut s = session();
    let frame = |s: &mut Session, x: f64, items: Vec<AppearanceItem>| {
        let reply = s.execute("text.create", &json!({"x": x, "y": 100, "area": {"width": 100, "height": 100}, "text": "Frame"})).unwrap();
        let id = NodeId(reply["id"].as_u64().unwrap());
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a type frame") };
        t.type_path_paint = Some(Box::new(Appearance { items, ..Appearance::default() }));
        id
    };
    let lower = AppearanceItem::Fill(FillLayer::new(marked_gradient(GradientKind::Linear, 20.0, 3)));
    let top = AppearanceItem::Fill(FillLayer::new(marked_gradient(GradientKind::Linear, 20.0, 2)));
    let editable = frame(&mut s, 20.0, vec![lower, top]);
    let generated = frame(&mut s, 200.0, vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 0.0)), 1.0))]);
    wrap_in_graph_design(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), generated);
    let view = ViewInfo::default();
    s.select_tool("gradient", view).unwrap();
    s.execute("select.typePath", &json!({"ids": [editable.0, generated.0]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();

    assert_eq!(s.proxy_source_id(false), Some((editable, Some(0))), "the proxy shows the active lower fill");
    let swatches = s.overlays(view).into_iter().filter(|o| matches!(o, Overlay::Swatch { .. })).count();
    assert_eq!(swatches, 3, "the annotator shows the active lower fill's stops");
    s.execute("gradient.selectStop", &json!({"index": 2})).unwrap();
    assert_eq!(s.selected_stop(), Some(2), "a displayed stop of the lower fill can be selected");
}

#[test]
fn gradient_stop_selection_uses_the_vector_gradient_before_contour() {
    use vectorcraft_tools::Overlay;

    let mut s = session();
    let generated = rect(&mut s, 20.0, 100.0, 100.0, 100.0);
    let contour = rect(&mut s, 200.0, 100.0, 100.0, 100.0);
    let linear = rect(&mut s, 380.0, 100.0, 100.0, 100.0);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(generated).unwrap().appearance.set_fill(marked_gradient(GradientKind::Freeform, 20.0, 2));
    doc.node_mut(contour).unwrap().appearance.set_fill(marked_gradient(GradientKind::Contour, 200.0, 2));
    doc.node_mut(linear).unwrap().appearance.set_fill(marked_gradient(GradientKind::Linear, 380.0, 4));
    wrap_in_graph_design(doc, generated);

    let view = ViewInfo::default();
    s.select_tool("gradient", view).unwrap();
    s.execute("select.set", &json!({"ids": [generated.0, contour.0, linear.0]})).unwrap();
    let stops: Vec<_> = s
        .overlays(view)
        .into_iter()
        .filter_map(|overlay| match overlay {
            Overlay::Swatch { p, .. } => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(stops.len(), 4);
    let last = stops[3];
    gesture(&mut s, &[(PointerKind::Down, last.x, last.y), (PointerKind::Up, last.x, last.y)]);
    assert_eq!(s.selected_stop(), Some(3));
    assert_eq!(s.proxy_source_id(false), Some((linear, None)));
    s.execute("gradient.selectMidpoint", &json!({"index": 2})).unwrap();
    assert_eq!(s.selected_gradient_midpoint(), Some(2));
    assert_eq!(s.selected_stop(), None);

    s.execute("select.set", &json!({"ids": [contour.0]})).unwrap();
    assert_eq!(s.proxy_source_id(false), Some((contour, None)));
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    assert_eq!(s.selected_stop(), Some(1));
}

/// Without an active row, the proxy uses the selected group's member and the annotator draws no stops.
#[test]
fn gradient_annotator_skips_a_groups_own_gradient_without_an_active_row() {
    use vectorcraft_tools::Overlay;

    let mut s = session();
    let member = rect(&mut s, 20.0, 100.0, 100.0, 100.0);
    let group = NodeId(s.execute("object.group", &json!({"ids": [member.0]})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(member).unwrap().appearance.set_fill(marked_gradient(GradientKind::Linear, 20.0, 4));
    doc.node_mut(group).unwrap().appearance.set_fill(marked_gradient(GradientKind::Linear, 20.0, 2));
    let view = ViewInfo::default();
    s.select_tool("gradient", view).unwrap();
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();

    assert_eq!(s.proxy_source_id(false), Some((member, None)), "the proxy shows the member the edits change");
    let swatches = s.overlays(view).into_iter().filter(|o| matches!(o, Overlay::Swatch { .. })).count();
    assert_eq!(swatches, 0);
    s.execute("gradient.selectStop", &json!({"index": 3})).unwrap();
    assert_eq!(s.selected_stop(), Some(3));
}

#[test]
fn gradient_annotator_uses_the_compound_path_of_a_selected_member() {
    use vectorcraft_tools::Overlay;

    let mut s = session();
    let member = rect(&mut s, 20.0, 100.0, 100.0, 100.0);
    let other = rect(&mut s, 200.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [member.0, other.0]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(compound).unwrap().appearance.set_fill(marked_gradient(GradientKind::Linear, 20.0, 2));
    doc.node_mut(member).unwrap().appearance.set_fill(marked_gradient(GradientKind::Linear, 20.0, 4));
    s.execute("select.set", &json!({"ids": [member.0]})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("gradient", view).unwrap();

    assert_eq!(s.proxy_source_id(false), Some((compound, None)));
    let swatches = s.overlays(view).into_iter().filter(|o| matches!(o, Overlay::Swatch { .. })).count();
    assert_eq!(swatches, 2);
}

/// With a member of a compound path selected, a click on the compound's art adds a point to the
/// freeform gradient the annotator shows.
#[test]
fn freeform_click_on_a_selected_members_compound_adds_a_point() {
    let mut s = session();
    let member = rect(&mut s, 20.0, 100.0, 100.0, 100.0);
    let other = rect(&mut s, 200.0, 100.0, 100.0, 100.0);
    s.execute("select.set", &json!({"ids": [member.0, other.0]})).unwrap();
    let compound = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(compound).unwrap().appearance.set_fill(marked_gradient(GradientKind::Freeform, 20.0, 2));
    s.execute("select.set", &json!({"ids": [member.0]})).unwrap();
    s.select_tool("gradient", ViewInfo::default()).unwrap();

    gesture(&mut s, &[(PointerKind::Down, 60.0, 180.0), (PointerKind::Up, 60.0, 180.0)]);
    assert_eq!(s.selected_freeform_point(), Some(2), "the click adds a third point to the compound's gradient");
}

/// Ordinary fill commands still edit the active row of every selected frame when generated art is
/// the first selected type path; only the Gradient tool's edits leave that art out.
#[test]
fn fill_commands_keep_the_active_frame_row_with_generated_type_paths_first() {
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, NodeKind};

    let mut s = session();
    let solid = |c: f32| AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(c, c, c))));
    let frame = |s: &mut Session, x: f64, items: Vec<AppearanceItem>| {
        let reply = s.execute("text.create", &json!({"x": x, "y": 100, "area": {"width": 100, "height": 100}, "text": "Frame"})).unwrap();
        let id = NodeId(reply["id"].as_u64().unwrap());
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a type frame") };
        t.type_path_paint = Some(Box::new(Appearance { items, ..Appearance::default() }));
        id
    };
    let generated = frame(&mut s, 20.0, vec![solid(0.1), solid(0.2)]);
    let editable = frame(&mut s, 200.0, vec![solid(0.1), solid(0.2)]);
    wrap_in_graph_design(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), generated);
    s.execute("select.typePath", &json!({"ids": [generated.0, editable.0]})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();

    let NodeKind::Text(t) = &node(&s, editable).kind else { panic!("expected a type frame") };
    let rows = &t.type_path_paint.as_ref().unwrap().items;
    let red =
        |it: &AppearanceItem| matches!(it, AppearanceItem::Fill(f) if matches!(&f.paint, Paint::Solid { color, .. } if color.to_rgba8(1.0)[0] > 230));
    assert!(red(&rows[0]), "the active lower row is edited: {rows:?}");
    assert!(!red(&rows[1]), "the topmost row is left as it was: {rows:?}");
}

/// A targeted layer whose own row is active keeps the proxy and the annotator: the active row's
/// edits change the layer's stack, not its selected art.
#[test]
fn gradient_annotator_stays_on_a_targeted_layers_active_row() {
    use vectorcraft_tools::Overlay;

    let mut s = session();
    let child = rect(&mut s, 20.0, 100.0, 100.0, 100.0);
    let layer = s.doc().unwrap().doc.layers[0].id;
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(child).unwrap().appearance.set_fill(marked_gradient(GradientKind::Linear, 20.0, 4));
    doc.node_mut(layer).unwrap().appearance.set_fill(marked_gradient(GradientKind::Linear, 20.0, 2));
    let view = ViewInfo::default();
    s.select_tool("gradient", view).unwrap();
    s.execute("layer.target", &json!({"id": layer.0})).unwrap();
    let row = node(&s, layer).appearance.items.iter().position(|it| it.is_fill()).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": row})).unwrap();

    assert_eq!(s.proxy_source_id(false), Some((layer, Some(row))), "the proxy shows the layer's active row");
    let swatches = s.overlays(view).into_iter().filter(|o| matches!(o, Overlay::Swatch { .. })).count();
    assert_eq!(swatches, 2, "the annotator shows the layer's stops");

    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    assert_eq!(s.proxy_source_id(false), Some((child, None)), "without an active row the painted art stays the source");
}

fn stop_count(s: &Session, id: NodeId) -> usize {
    fill_gradient(s, id).gradient.stops.len()
}

#[test]
fn select_stop_is_validated_and_shared() {
    let (mut s, _) = annotated();
    assert_eq!(s.execute("gradient.selectStop", &json!({"index": 1})).unwrap(), json!({"index": 1}));
    assert_eq!(s.selected_stop(), Some(1));
    assert!(s.execute("gradient.selectStop", &json!({"index": 2})).is_err(), "two stops");
    // A 32-bit build read 2^32 + 1 as stop 1.
    assert!(s.execute("gradient.selectStop", &json!({"index": (1u64 << 32) + 1})).is_err(), "past u32");
    assert!(s.execute("gradient.selectStop", &json!({"index": "a"})).is_err());
    assert!(s.execute("gradient.selectStop", &json!({})).is_err());
    s.execute("gradient.selectStop", &json!({"index": null})).unwrap();
    assert_eq!(s.selected_stop(), None);
    // The stroke proxy's paint is solid: nothing to select there.
    s.execute("paint.toggleActive", &json!({})).unwrap();
    assert!(s.execute("gradient.selectStop", &json!({"index": 0})).is_err());
}

/// A stop shown during a preview is found at its new index after a later preview of the same interaction adds a stop
/// before it, and no stop is shown once a later preview changes it, rather than the stop now at its index.
#[test]
fn a_previewed_stop_follows_a_later_preview() {
    let mut s = previewing_a_moved_stop();
    assert!(s.preview_stop(Some(1)));
    let added = json!([
        {"offset": 0.25, "color": "#ff0000"}, {"offset": 0.5, "color": "#808080"}, {"offset": 0.75, "color": "#ffffff"},
        {"offset": 1, "color": "#000000"},
    ]);
    s.preview("paint.editGradient", &json!({"stroke": false, "stops": added})).unwrap();
    assert_eq!(s.shown_stop(), Some(2), "the white stop is shown where the later preview put it");
    let back = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#808080"}, {"offset": 1, "color": "#000000"}]);
    s.preview("paint.editGradient", &json!({"stroke": false, "stops": back})).unwrap();
    assert_eq!(s.shown_stop(), None, "the gray stop now at index 1 is not shown");
}

/// A later preview that changes the shown stop itself loses it, as the Gradient panel's Location gesture loses it: no
/// stop is shown, and the selected stop stays as it was.
#[test]
fn a_previewed_stop_changed_by_a_later_preview_is_not_shown() {
    let mut s = previewing_a_moved_stop();
    assert!(s.preview_stop(Some(1)));
    let recolored = json!([{"offset": 0.5, "color": "#808080"}, {"offset": 0.75, "color": "#ff0000"}, {"offset": 1, "color": "#000000"}]);
    s.preview("paint.editGradient", &json!({"stroke": false, "stops": recolored})).unwrap();
    assert_eq!(s.shown_stop(), None, "the recolored stop is lost");
    assert_eq!(s.selected_stop(), Some(0), "the selected stop stays as it was");
}

/// A stop shown among stops equal to it is not found again once a later preview changes the stops: its twin is not
/// shown in its place.
#[test]
fn a_previewed_stop_with_a_twin_is_not_passed_to_the_twin() {
    let mut s = previewing_a_moved_stop();
    let twins = json!([{"offset": 0.5, "color": "#808080"}, {"offset": 0.5, "color": "#808080"}, {"offset": 1, "color": "#000000"}]);
    s.preview("paint.editGradient", &json!({"stroke": false, "stops": twins})).unwrap();
    assert!(s.preview_stop(Some(1)));
    assert_eq!(s.shown_stop(), Some(1), "shown among the stops it was shown among");
    let recolored = json!([{"offset": 0.5, "color": "#808080"}, {"offset": 0.5, "color": "#ff0000"}, {"offset": 1, "color": "#000000"}]);
    s.preview("paint.editGradient", &json!({"stroke": false, "stops": recolored})).unwrap();
    assert_eq!(s.shown_stop(), None, "the twin left at index 0 is not shown");
}

/// A stop shown as selected during a preview is the stop the Color panel and the Gradient tool act on until the
/// interaction ends, and the selected stop stays as it was: a cancel shows the stop selected before the interaction.
/// A preview that shows no stop shows none until then.
#[test]
fn a_previewed_stop_is_shown_until_the_interaction_ends() {
    let mut s = previewing_a_moved_stop();
    assert!(s.preview_stop(Some(1)), "the preview's stop is shown");
    assert_eq!((s.shown_stop(), s.selected_stop()), (Some(1), Some(0)), "shown during the preview");
    s.cancel_interaction().unwrap();
    assert_eq!((s.shown_stop(), s.selected_stop()), (Some(0), Some(0)), "a cancel shows the stop selected before");

    let mut s = previewing_a_moved_stop();
    assert!(s.preview_stop(Some(1)));
    s.commit_interaction().unwrap();
    assert_eq!((s.shown_stop(), s.selected_stop()), (Some(0), Some(0)), "the commit leaves the selection to the caller");

    let mut s = previewing_a_moved_stop();
    assert!(s.preview_stop(None));
    assert_eq!((s.shown_stop(), s.selected_stop()), (None, Some(0)), "a preview that shows no stop");
    s.cancel_interaction().unwrap();
    assert_eq!(s.shown_stop(), Some(0), "the cancel shows the stop selected before");
}

/// A stop selected during the preview replaces the stop shown; a stop shown on another gradient is not shown on the
/// one in front, and only an open interaction and an existing stop can be shown.
#[test]
fn a_previewed_stop_gives_way_to_a_selection_and_to_another_gradient() {
    let mut s = previewing_a_moved_stop();
    assert!(s.preview_stop(Some(1)));
    s.execute("gradient.selectStop", &json!({"index": 2})).unwrap();
    assert_eq!(s.shown_stop(), Some(2), "a stop selected during the preview is shown");

    let mut s = previewing_a_moved_stop();
    assert!(s.preview_stop(Some(1)));
    s.execute("paint.toggleActive", &json!({})).unwrap();
    assert!(!s.fill_active, "the stroke proxy is in front");
    assert_eq!(s.shown_stop(), None, "the stroke shows no stop shown on the fill's gradient");

    let mut s = previewing_a_moved_stop();
    assert!(!s.preview_stop(Some(3)), "no stop 3");
    assert_eq!(s.shown_stop(), Some(0));
    s.commit_interaction().unwrap();
    assert!(!s.preview_stop(Some(1)), "no interaction");
    assert_eq!(s.shown_stop(), Some(0));
}

/// `color.contrast` measures the stop a preview shows as selected: the white stop the preview moved to index 1, not
/// the gray stop now at the selected stop's index.
#[test]
fn color_contrast_measures_the_stop_a_preview_shows() {
    let mut s = previewing_a_moved_stop();
    assert!(s.preview_stop(Some(1)));
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ffffff", "{r}");
    assert!((r["ratio"].as_f64().unwrap() - 1.0).abs() < 1e-3, "the white stop against the white artboard: {r}");
}

#[test]
fn annotator_gestures_edit_the_gradient_as_single_undo_steps() {
    let (mut s, id) = annotated();
    // A click on the bar adds a stop there and selects it.
    gesture(&mut s, &[(PointerKind::Down, 130.0, 150.0), (PointerKind::Up, 130.0, 150.0)]);
    let stops = fill_gradient(&s, id).gradient.stops;
    assert_eq!(stops.len(), 3);
    assert!((stops[1].offset - 0.3).abs() < 1e-6);
    assert_eq!(s.selected_stop(), Some(1));
    // Dragging the end handle changes only the length (the end stays on the bar's line), as one
    // undo step.
    let undo = s.doc().unwrap().history.undo.len();
    gesture(
        &mut s,
        &[(PointerKind::Down, 200.0, 150.0), (PointerKind::Drag, 210.0, 160.0), (PointerKind::Drag, 220.0, 170.0), (PointerKind::Up, 220.0, 170.0)],
    );
    let g = fill_geom(&s, id);
    assert_eq!((g.start, g.end), (Point::new(100.0, 150.0), Point::new(220.0, 150.0)));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    // The selected stop takes Delete ahead of edit.clear; the object stays.
    let view = crate::ViewInfo::default();
    assert!(s.tool_claims_key(ToolKey::Delete, view));
    s.tool_key(ToolKey::Delete, Mods::default(), view).unwrap();
    assert_eq!(stop_count(&s, id), 2);
    assert_eq!(s.selected_stop(), Some(1));
    // Never below two stops.
    s.tool_key(ToolKey::Backspace, Mods::default(), view).unwrap();
    assert_eq!(stop_count(&s, id), 2);
    assert!(s.doc().unwrap().doc.node(id).is_some());
}

/// [`annotated`] with white, two grays and black at 0, 40, 60 and 100 %, and stop `select` selected.
fn annotated_four_stops(select: usize) -> (Session, NodeId) {
    let (mut s, id) = annotated();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ]);
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": select})).unwrap();
    (s, id)
}

/// The selected stop's color and location in percent.
fn selected_stop(s: &Session, id: NodeId) -> Option<(String, f64)> {
    let stops = fill_gradient(s, id).gradient.stops;
    let stop = stops.get(s.selected_stop()?)?;
    Some((stop.color.to_hex(), (f64::from(stop.offset) * 100.0).round()))
}

fn stop(hex: &str, percent: f64) -> Option<(String, f64)> {
    Some((hex.to_owned(), percent))
}

/// Undo of a stop dragged past a neighbor on the annotator selects the stop selected before the drag, and Redo the
/// stop selected before the Undo, each at the index the step puts it.
#[test]
fn undo_and_redo_of_an_annotator_stop_drag_select_the_stops_selected_before() {
    let (mut s, id) = annotated_four_stops(0);
    gesture(
        &mut s,
        &[(PointerKind::Down, 140.0, 160.0), (PointerKind::Drag, 160.0, 160.0), (PointerKind::Drag, 180.0, 160.0), (PointerKind::Up, 180.0, 160.0)],
    );
    assert_eq!(selected_stop(&s, id), stop("#808080", 80.0), "the drag moves the 40 % stop to 80 % and keeps it selected");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#808080", 40.0), "undo selects the dragged stop back at 40 %");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#808080", 80.0), "redo selects the dragged stop at 80 % again");
    // The 60 % stop, selected after the drag: Undo selects the dragged stop, and Redo the 60 % stop again.
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#404040", 60.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#808080", 40.0), "undo selects the dragged stop, as before the drag");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#404040", 60.0), "redo selects the 60 % stop, as before the undo");
}

/// The stops of `gradient` as (hex, percent) pairs.
fn stop_list(gradient: &GradientPaint) -> Vec<(String, f64)> {
    gradient.gradient.stops.iter().map(|stop| (stop.color.to_hex(), (f64::from(stop.offset) * 100.0).round())).collect()
}

/// The stops of the default fill for new art, as [`stop_list`] gives them.
fn default_stops(s: &Session) -> Vec<(String, f64)> {
    let Paint::Gradient(g) = &s.paint.fill else { panic!("expected a gradient default fill") };
    stop_list(g)
}

/// A stop dragged past its neighbor in several steps leaves the default fill with the stops of the art, and so does one
/// dragged past it and back.
#[test]
fn a_stop_drag_past_its_neighbor_gives_new_art_the_dragged_gradient() {
    let moved = [("#ffffff", 0.0), ("#404040", 60.0), ("#808080", 80.0), ("#000000", 100.0)];
    let unmoved = [("#ffffff", 0.0), ("#808080", 40.0), ("#404040", 60.0), ("#000000", 100.0)];
    for (end, expected) in [(180.0, moved), (140.0, unmoved)] {
        let (mut s, id) = annotated_four_stops(0);
        gesture(
            &mut s,
            &[(PointerKind::Down, 140.0, 160.0), (PointerKind::Drag, 170.0, 160.0), (PointerKind::Drag, end, 160.0), (PointerKind::Up, end, 160.0)],
        );
        let expected = expected.map(|(hex, percent)| (hex.to_owned(), percent));
        assert_eq!(stop_list(&fill_gradient(&s, id)), expected, "the art after a drag to {end}");
        assert_eq!(default_stops(&s), expected, "the default after a drag to {end}");
    }
}

/// Previews that move a stop or reverse the stops start from the default fill the first one found, as they do from the
/// art, and a cancel puts that default back.
#[test]
fn previews_that_reorder_stops_edit_the_default_once() {
    let (mut s, id) = annotated_four_stops(0);
    let before = default_stops(&s);
    s.begin_interaction("Gradient").unwrap();
    for (params, order) in [
        (json!({"stroke": false, "stop": {"index": 1, "offset": 0.7}}), ["#ffffff", "#404040", "#808080", "#000000"]),
        (json!({"stroke": false, "reverse": true}), ["#000000", "#404040", "#808080", "#ffffff"]),
        (json!({"stroke": false, "reverse": true}), ["#000000", "#404040", "#808080", "#ffffff"]),
        (json!({"stroke": false, "stop": {"index": 0, "color": "#ff0000"}}), ["#ff0000", "#808080", "#404040", "#000000"]),
        (json!({"stroke": false, "stop": {"index": 2, "offset": 0.2}}), ["#ffffff", "#404040", "#808080", "#000000"]),
    ] {
        s.preview("paint.editGradient", &params).unwrap();
        assert_eq!(default_stops(&s).into_iter().map(|(hex, _)| hex).collect::<Vec<_>>(), order, "{params}");
        assert_eq!(default_stops(&s), stop_list(&fill_gradient(&s, id)), "the default is the art's gradient after {params}");
    }
    s.cancel_interaction().unwrap();
    assert_eq!(default_stops(&s), before, "the cancel restores the default");
}

/// Undo of a stop added on the annotator selects the stop selected before the click, not the stop that takes the
/// added stop's index; Redo selects the added stop again.
#[test]
fn undo_and_redo_of_an_added_stop_select_the_stops_selected_before() {
    let (mut s, id) = annotated_four_stops(0);
    gesture(&mut s, &[(PointerKind::Down, 190.0, 150.0), (PointerKind::Up, 190.0, 150.0)]);
    assert_eq!(stop_count(&s, id), 5);
    assert_eq!(s.selected_stop(), Some(3), "the click adds a stop at 90 % and selects it");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(stop_count(&s, id), 4);
    assert_eq!(selected_stop(&s, id), stop("#ffffff", 0.0), "undo selects the 0 % stop, as before the click");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.selected_stop(), Some(3), "redo selects the added stop again");
}

/// Undo of a deleted stop selects that stop again, even when another stop was selected after the deletion, and Redo
/// selects the stop that was selected before the Undo.
#[test]
fn undo_and_redo_of_a_deleted_stop_select_the_stops_selected_before() {
    let (mut s, id) = annotated_four_stops(1);
    s.tool_key(ToolKey::Delete, Mods::default(), crate::ViewInfo::default()).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#404040", 60.0), "Delete removes the 40 % stop and selects the 60 % stop");
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(stop_count(&s, id), 4);
    assert_eq!(selected_stop(&s, id), stop("#808080", 40.0), "undo selects the deleted stop again");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#ffffff", 0.0), "redo selects the 0 % stop, as before the undo");
}

/// Undo of a script run that moved the selected stop past a neighbor and selected it at its new index selects the
/// stop that was selected before the run.
#[test]
fn undo_of_a_script_run_selects_the_stop_selected_before_the_run() {
    let (mut s, id) = annotated_four_stops(1);
    let source = "vc.run('paint.editGradient', {stops: [{offset: 0, color: '#ffffff'}, {offset: 0.6, color: '#404040'}, \
                  {offset: 0.8, color: '#808080'}, {offset: 1, color: '#000000'}]}); vc.run('gradient.selectStop', {index: 2});";
    s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#808080", 80.0), "the script moves the 40 % stop to 80 % and selects it");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#808080", 40.0), "undo selects the moved stop back at 40 %");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#808080", 80.0), "redo selects it at 80 % again");
}

/// A batch that fails after undoing a stop move puts back the stop selection it started with, along with the stops.
#[test]
fn a_failed_batch_puts_back_the_selected_stop() {
    let (mut s, id) = annotated_four_stops(0);
    gesture(
        &mut s,
        &[(PointerKind::Down, 140.0, 160.0), (PointerKind::Drag, 160.0, 160.0), (PointerKind::Drag, 180.0, 160.0), (PointerKind::Up, 180.0, 160.0)],
    );
    assert_eq!(selected_stop(&s, id), stop("#808080", 80.0));
    let steps = json!([{"command": "edit.undo", "params": {}}, {"command": "gradient.selectStop", "params": {"index": 99}}]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert_eq!(selected_stop(&s, id), stop("#808080", 80.0), "the moved stop is selected again, at 80 %");
}

/// Undo in another document leaves the stop selected in this one as it is.
#[test]
fn undo_in_another_document_keeps_the_stop_selected_in_this_one() {
    let (mut s, id) = annotated_four_stops(1);
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#ffffff", 0.0), "the 0 % stop stays selected");
}

/// Undo restores the saved stop selection when the current stop belongs to a closed document.
#[test]
fn undo_restores_the_selected_stop_after_another_document_closes() {
    let (mut s, id) = annotated_four_stops(1);
    s.execute("paint.editGradient", &json!({"angle": 45})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"gradient": {}})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.execute("file.close", &json!({"index": 1})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(selected_stop(&s, id), stop("#808080", 40.0), "the saved 40 % stop is selected again");
}

/// Undo of a document step leaves a stop selected on the paint defaults as it is: the step does not put the defaults
/// back.
#[test]
fn undo_of_a_document_step_keeps_a_stop_selected_on_the_paint_defaults() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("select.none", &json!({})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}]);
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let Paint::Gradient(g) = &s.paint.fill else { panic!("the default fill stays a gradient") };
    assert_eq!(g.gradient.stops.len(), 3, "undo leaves the defaults as they are");
    assert_eq!(s.selected_stop(), Some(1), "the defaults' 40 % stop stays selected");
}

/// `gradient.selectMidpoint` selects the midpoint after a stop and clears the selected stop; it refuses an index with
/// no stop after it.
#[test]
fn select_midpoint_selects_the_midpoint_after_a_stop() {
    let (mut s, _) = annotated_four_stops(1);
    assert_eq!(s.execute("gradient.selectMidpoint", &json!({"index": 2})).unwrap()["index"], json!(2));
    assert_eq!((s.selected_stop(), s.selected_gradient_midpoint()), (None, Some(2)));
    let e = s.execute("gradient.selectMidpoint", &json!({"index": 3})).unwrap_err().to_string();
    assert!(e.contains("no midpoint after stop 3"), "{e}");
    s.execute("gradient.selectMidpoint", &json!({"index": null})).unwrap();
    assert_eq!(s.selected_gradient_midpoint(), None);
}

/// Selecting a midpoint or stop in another document preserves the opposite selection in the first document.
#[test]
fn selecting_a_gradient_mark_in_another_document_keeps_the_first_documents_other_mark() {
    for (first, second) in [("gradient.selectStop", "gradient.selectMidpoint"), ("gradient.selectMidpoint", "gradient.selectStop")] {
        let (mut s, _) = annotated_four_stops(1);
        s.execute(first, &json!({"index": 1})).unwrap();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        s.execute("paint.setFill", &json!({"gradient": {}})).unwrap();
        s.execute(second, &json!({"index": 0})).unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        let selected = if first == "gradient.selectStop" { s.selected_stop() } else { s.selected_gradient_midpoint() };
        assert_eq!(selected, Some(1), "{second} in the other document preserves {first} here");
    }
}

/// `gradient.selectMidpoint` refuses an index past the last midpoint, the largest one too, and keeps the selection.
#[test]
fn select_midpoint_refuses_a_huge_index() {
    let (mut s, _) = annotated_four_stops(1);
    let e = s.execute("gradient.selectMidpoint", &json!({"index": u64::MAX})).unwrap_err();
    assert!(matches!(e, EngineError::BadParams { .. }), "{e}");
    assert_eq!((s.selected_stop(), s.selected_gradient_midpoint()), (Some(1), None));
}

/// `gradient.selectStop` with an index clears the selected midpoint; clearing the stop or a refused index leaves it.
#[test]
fn select_stop_clears_the_selected_midpoint_only_with_an_index() {
    let (mut s, _) = annotated_four_stops(1);
    s.execute("gradient.selectMidpoint", &json!({"index": 2})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": null})).unwrap();
    assert_eq!(s.selected_gradient_midpoint(), Some(2));
    assert!(s.execute("gradient.selectStop", &json!({"index": 99})).is_err());
    assert_eq!(s.selected_gradient_midpoint(), Some(2));
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    assert_eq!((s.selected_stop(), s.selected_gradient_midpoint()), (Some(1), None));
}

/// An object's freeform gradient with automatic points refuses a midpoint selection and keeps its selected stop.
#[test]
fn select_midpoint_refuses_freeform_art_with_automatic_points() {
    let (mut s, id) = annotated();
    let mut gradient = fill_gradient(&s, id);
    gradient.gradient.kind = GradientKind::Freeform;
    gradient.freeform = None;
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().appearance.set_fill(Paint::Gradient(Box::new(gradient)));
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    assert!(fill_gradient(&s, id).freeform.is_none());
    let e = s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap_err().to_string();
    assert!(e.contains("a freeform gradient has no midpoints"), "{e}");
    assert_eq!((s.selected_stop(), s.selected_gradient_midpoint()), (Some(0), None));
}

/// A default freeform fill on a regular tool shows point controls instead of midpoint diamonds.
#[test]
fn select_midpoint_refuses_a_default_freeform_fill_on_a_regular_tool() {
    let mut s = session();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    let e = s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap_err().to_string();
    assert!(e.contains("a freeform gradient has no midpoints"), "{e}");
    assert_eq!((s.selected_stop(), s.selected_gradient_midpoint()), (Some(0), None));
}

/// `gradient.selectMidpoint` refuses an object's freeform gradient and selects a midpoint on a tool's default ramp.
#[test]
fn select_midpoint_refuses_freeform_art_and_allows_the_tool_defaults() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    assert!(fill_gradient(&s, id).freeform.is_some());
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    let e = s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap_err().to_string();
    assert!(e.contains("a freeform gradient has no midpoints"), "{e}");
    assert_eq!((s.selected_stop(), s.selected_gradient_midpoint()), (Some(0), None));
    s.execute("gradient.selectMidpoint", &json!({"index": null})).unwrap();
    for tool in ["livePaintBucket", "shapeBuilder"] {
        s.select_tool(tool, crate::ViewInfo::default()).unwrap();
        s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
        s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
        assert_eq!((s.selected_stop(), s.selected_gradient_midpoint()), (None, Some(0)), "{tool}");
        assert!(fill_gradient(&s, id).freeform.is_some(), "the object's freeform fill stays in place");
    }
}

/// Undo of a step that kept a stop selected in one document leaves a stop selected since in another as it is.
#[test]
fn undo_keeps_another_documents_stop_even_when_the_step_saved_a_stop() {
    let (mut s, _) = annotated_four_stops(1);
    s.execute("paint.editGradient", &json!({"angle": 45})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let b = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    let selected = selected_stop(&s, b);
    assert!(selected.is_some());
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    assert_eq!(selected_stop(&s, b), selected, "the stop on B's own art stays selected");
}

/// Undo of a step that kept a stop selected on an object leaves a stop selected since on a tool's default fill as it
/// is, since the step does not put the defaults back.
#[test]
fn undo_keeps_default_marks_even_when_the_step_saved_an_object_mark() {
    let (mut s, _) = annotated_four_stops(1);
    s.execute("paint.editGradient", &json!({"angle": 45})).unwrap();
    s.select_tool("shapeBuilder", crate::ViewInfo::default()).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.selected_stop(), Some(0), "the step does not restore the tool's default fill");
}

/// Undo of a color-mode step restores its object's selected stop when it changes another document's marked default fill.
#[test]
fn undo_restores_an_object_stop_when_another_documents_default_mark_is_invalidated() {
    let (mut s, id) = annotated_four_stops(1);
    let selected = selected_stop(&s, id);
    assert!(selected.is_some());
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    assert_eq!(s.selected_stop(), Some(0));
    let marked_fill = s.paint.fill.clone();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_ne!(s.paint.fill, marked_fill, "Undo replaces the default fill marked in the other document");
    assert_eq!(selected_stop(&s, id), selected, "the object's stop selected before the color-mode step returns");
    assert_eq!(s.selected_gradient_midpoint(), None);
}

/// A color-mode step undone (or redone) after the default fill changed without a step keeps no stop selection on
/// that changed fill for the Redo (or Undo) that puts another fill back.
#[test]
fn reverse_history_discards_default_marks_for_a_different_paint_snapshot() {
    for (command, reverse) in [("edit.undo", "edit.redo"), ("edit.redo", "edit.undo")] {
        let mut s = session();
        let stops = json!([
            {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
        ]);
        s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
        s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
        s.execute("gradient.selectStop", &json!({"index": 2})).unwrap();
        if command == "edit.redo" {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
        s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
        s.execute(command, &json!({})).unwrap();
        assert_eq!(s.selected_stop(), Some(if command == "edit.undo" { 0 } else { 2 }));
        s.execute(reverse, &json!({})).unwrap();
        let Paint::Gradient(g) = &s.paint.fill else { panic!("the snapshot restores a gradient") };
        assert_eq!(g.gradient.stops.len(), 3);
        assert_eq!(s.selected_stop(), None, "{reverse} must not select a stop from the unrelated two-stop ramp");
    }
}

/// Undo and Redo keep a default fill stop for the reverse step when only the default stroke changed.
#[test]
fn reverse_history_keeps_default_fill_marks_when_only_the_stroke_changed() {
    for (command, reverse) in [("edit.undo", "edit.redo"), ("edit.redo", "edit.undo")] {
        let mut s = session();
        let stops = json!([
            {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
        ]);
        s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
        s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
        s.execute("gradient.selectStop", &json!({"index": 2})).unwrap();
        if command == "edit.redo" {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let fill = s.paint.fill.clone();
        s.execute("paint.setStroke", &json!({"color": "#ff0000", "focus": false})).unwrap();
        assert_eq!(s.paint.fill, fill);
        s.execute(command, &json!({})).unwrap();
        assert_eq!(s.selected_stop(), Some(if command == "edit.undo" { 0 } else { 2 }));
        s.execute(reverse, &json!({})).unwrap();
        assert_eq!(s.selected_stop(), Some(if command == "edit.undo" { 2 } else { 0 }), "{reverse} keeps the unchanged fill's stop");
    }
}

/// Undo of a group restores the default ramp and its stop or midpoint from group start, even when the ramp changed
/// before the first document edit. Redo restores the ramp and mark left by the group.
#[test]
fn undo_group_restores_default_gradient_marks_from_group_start() {
    for explicit in [true, false] {
        for command in ["gradient.selectStop", "gradient.selectMidpoint"] {
            let mut s = session();
            let stops = json!([
                {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
            ]);
            s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
            s.execute(command, &json!({"index": 1})).unwrap();
            let before = s.paint.fill.clone();
            if explicit {
                s.execute("edit.undoGroup.begin", &json!({})).unwrap();
            } else {
                s.begin_undo_group();
            }
            let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
            s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
            s.execute(command, &json!({"index": 0})).unwrap();
            s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
            let after = s.paint.fill.clone();
            if explicit {
                s.execute("edit.undoGroup.end", &json!({})).unwrap();
            } else {
                s.end_undo_group(false);
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(s.paint.fill, before);
            let selected = if command == "gradient.selectStop" { s.selected_stop() } else { s.selected_gradient_midpoint() };
            assert_eq!(selected, Some(1), "the mark matches the ramp at group start");
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(s.paint.fill, after);
            let selected = if command == "gradient.selectStop" { s.selected_stop() } else { s.selected_gradient_midpoint() };
            assert_eq!(selected, Some(0), "the mark matches the ramp the group left");
        }
    }
}

/// Undo of a group restores the selected stop on the object selected before its first edit, even when the group opened on another object.
#[test]
fn undo_group_restores_art_marks_from_the_first_edit() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"ids": [a.0, b.0], "stops": stops})).unwrap();
    let before = fill_gradient(&s, b);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.begin_undo_group();
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    let mut moved = stops;
    moved[1]["offset"] = json!(0.7);
    s.execute("paint.editGradient", &json!({"stops": moved})).unwrap();
    s.end_undo_group(false);
    assert_ne!(fill_gradient(&s, b).gradient, before.gradient, "the group moves B's stop");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
    assert_eq!(fill_gradient(&s, b), before);
    assert_eq!(selected_stop(&s, b), stop("#808080", 40.0), "Undo selects B's restored stop");
}

/// Undo of an edit made with a midpoint selected on a lower fill row selects that midpoint again after the selection
/// moved to another object in between.
#[test]
fn undo_selects_a_midpoint_on_a_lower_fill_row_again() {
    let mut s = session();
    let other = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.execute("paint.editGradient", &json!({"item": 0, "angle": 45})).unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![id]);
    assert_eq!(s.selected_gradient_midpoint(), Some(1), "the lower fill's midpoint");
}

/// A group that opens with a midpoint selected on the Shape Builder's default fill, and whose first edit starts with a
/// midpoint selected on the object's stroke, keeps both: Undo puts back the one on the gradient the proxy in front shows.
#[test]
fn undo_group_keeps_a_default_mark_beside_the_first_edits_art_mark() {
    for fill_in_front in [true, false] {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let stops = json!([
            {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
        ]);
        s.execute("paint.editGradient", &json!({"ids": [id.0], "stroke": true, "stops": stops})).unwrap();
        s.select_tool("shapeBuilder", crate::ViewInfo::default()).unwrap();
        s.fill_active = true;
        s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
        s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
        s.begin_undo_group();
        s.fill_active = false;
        s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
        s.end_undo_group(false);
        s.fill_active = fill_in_front;
        s.execute("edit.undo", &json!({})).unwrap();
        let want = if fill_in_front { Some(1) } else { Some(0) };
        assert_eq!(s.selected_gradient_midpoint(), want, "fill in front: {fill_in_front}");
        // Redo and Undo again keep both marks.
        s.execute("edit.redo", &json!({})).unwrap();
        s.fill_active = !fill_in_front;
        s.execute("edit.undo", &json!({})).unwrap();
        let want = if fill_in_front { Some(0) } else { Some(1) };
        assert_eq!(s.selected_gradient_midpoint(), want, "after Redo, fill in front: {}", !fill_in_front);
    }
}

/// Marks made on different Appearance rows put no row back: Undo leaves the top fill in front with its midpoint.
#[test]
fn undo_puts_back_no_row_when_the_marks_were_made_on_different_rows() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.execute("paint.editGradient", &json!({"item": 2, "stops": stops})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.execute("paint.editGradient", &json!({"angle": 45})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), None);
    assert_eq!(s.selected_gradient_midpoint(), Some(1), "the top fill's midpoint");
}

/// A midpoint selected on the Live Paint Bucket's default ramp after an art edit stays selected through its Undo.
#[test]
fn undo_of_a_lower_row_edit_keeps_a_default_midpoint_selected() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
    s.execute("paint.editGradient", &json!({"item": 0, "angle": 45})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.selected_gradient_midpoint(), Some(1), "the bucket's midpoint");
}

/// A midpoint left on the Live Paint Bucket's default ramp by a document that has since closed does not keep Undo in
/// another document from putting back the lower fill row its restored stop was selected on.
#[test]
fn undo_puts_back_a_lower_row_beside_a_closed_documents_default_midpoint() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.execute("paint.editGradient", &json!({"item": 0, "angle": 45})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.execute("file.close", &json!({"index": 1})).unwrap();
    s.select_tool("selection", crate::ViewInfo::default()).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), Some(0), "the lower fill row is active again");
    assert_eq!(s.selected_stop(), Some(1), "the lower fill's stop");
}

/// A midpoint selected on the Live Paint Bucket's default ramp in another open document does not keep Undo in this
/// document from putting back the lower fill row its restored stop was selected on.
#[test]
fn undo_puts_back_a_lower_row_beside_another_open_documents_default_midpoint() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.execute("paint.editGradient", &json!({"item": 0, "angle": 45})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.select_tool("selection", crate::ViewInfo::default()).unwrap();
    assert!(s.set_active(0), "the first document is active again");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), Some(0), "the lower fill row is active again");
    assert_eq!(s.selected_stop(), Some(1), "the lower fill's stop");
}

/// Undo puts back no row when a midpoint it restores on the Live Paint Bucket's default stroke was selected with no
/// row active, so the midpoint still shows when the Stroke proxy comes forward.
#[test]
fn undo_keeps_a_restored_default_stroke_midpoint_instead_of_putting_back_a_row() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.fill_active = false;
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.begin_undo_group();
    s.select_tool("selection", crate::ViewInfo::default()).unwrap();
    s.fill_active = true;
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.end_undo_group(false);
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.fill_active = true;
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), None, "no row is put back");
    s.fill_active = false;
    assert_eq!(s.selected_gradient_midpoint(), Some(1), "the bucket's stroke midpoint");
}

/// A stop on the Live Paint Bucket's default stroke that Undo drops for a restored stop on a lower art fill does not
/// keep that fill's row from coming back.
#[test]
fn undo_puts_back_a_lower_row_over_a_dropped_default_stroke_stop() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.fill_active = false;
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 2})).unwrap();
    s.begin_undo_group();
    s.select_tool("selection", crate::ViewInfo::default()).unwrap();
    s.fill_active = true;
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.end_undo_group(false);
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), Some(0), "the lower fill row is active again");
    assert_eq!(s.selected_stop(), Some(1), "the lower fill's stop");
}

/// Undo of a group that opened with a midpoint selected on the Live Paint Bucket's default ramp, and whose marks on
/// art were made on a lower fill row, puts back no row while the bucket's ramp is in front: its midpoint is selected.
#[test]
fn undo_keeps_a_restored_default_midpoint_instead_of_putting_back_a_row() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.begin_undo_group();
    s.select_tool("selection", crate::ViewInfo::default()).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.end_undo_group(false);
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), None, "no row is put back");
    assert_eq!(s.selected_gradient_midpoint(), Some(1), "the bucket's midpoint");
}

/// Selecting a midpoint while a preview shows a stop as selected replaces that stop, as selecting a stop does.
#[test]
fn selecting_a_midpoint_during_a_preview_clears_the_shown_stop() {
    let mut s = previewing_a_moved_stop();
    assert!(s.preview_stop(Some(1)));
    s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
    assert_eq!(s.shown_stop(), None, "no stop is shown beside the midpoint");
    assert_eq!(s.selected_gradient_midpoint(), Some(0));
}

/// Selecting a midpoint on the stroke's gradient leaves the stop a preview shows on the fill's gradient as it is.
#[test]
fn selecting_a_midpoint_on_another_gradient_keeps_the_shown_stop() {
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 100.0, 100.0);
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#808080"}, {"offset": 1, "color": "#000000"}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
    s.execute("paint.editGradient", &json!({"stroke": true, "stops": stops})).unwrap();
    s.fill_active = true;
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.begin_interaction("Gradient").unwrap();
    let moved = json!([{"offset": 0.5, "color": "#808080"}, {"offset": 0.75, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    s.preview("paint.editGradient", &json!({"stroke": false, "stops": moved})).unwrap();
    assert!(s.preview_stop(Some(1)));
    s.fill_active = false;
    s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
    s.fill_active = true;
    assert_eq!(s.shown_stop(), Some(1), "the fill preview's stop is still shown");
}

/// A midpoint selected on another open document's art stays through Undo, so the restored default-paint midpoint
/// does not keep Undo from putting back the lower fill row its restored stop was selected on.
#[test]
fn undo_puts_back_a_row_when_another_documents_midpoint_stays() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.begin_undo_group();
    s.select_tool("selection", crate::ViewInfo::default()).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.end_undo_group(false);
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.select_tool("selection", crate::ViewInfo::default()).unwrap();
    assert_eq!(s.appearance_item(), Some(0), "the lower fill row is active again");
    assert_eq!(s.selected_stop(), Some(1), "the lower fill's stop");
}

/// Undo that keeps a stop selected on another open document's art puts back no Appearance row for the stop it does
/// not restore.
#[test]
fn undo_puts_back_no_row_for_a_stop_it_does_not_restore() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    s.execute("paint.editGradient", &json!({"item": 0, "angle": 45})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.appearance_item(), None, "the top fill stays the target");
}

/// Redo does not bring a default-paint midpoint back beside a stop selected later on the same default ramp, so the
/// next Undo selects the stop alone.
#[test]
fn redo_does_not_recover_a_default_midpoint_beside_a_newer_stop() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"ids": [id.0], "stroke": true, "stops": stops})).unwrap();
    s.select_tool("shapeBuilder", crate::ViewInfo::default()).unwrap();
    s.fill_active = true;
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.begin_undo_group();
    s.fill_active = false;
    s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    s.end_undo_group(false);
    s.execute("edit.undo", &json!({})).unwrap();
    s.fill_active = true;
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((s.selected_stop(), s.selected_gradient_midpoint()), (Some(0), None), "the stop alone on the default fill");
}

/// A failed batch puts back the Appearance panel's active row that an Undo among its steps put back.
#[test]
fn a_failed_batch_puts_back_the_active_appearance_row() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("appearance.addFill", &json!({})).unwrap();
    let stops = json!([
        {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
    ]);
    s.execute("paint.editGradient", &json!({"item": 2, "stops": stops})).unwrap();
    s.execute("paint.editGradient", &json!({"item": 0, "stops": stops})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 1})).unwrap();
    s.execute("paint.editGradient", &json!({"item": 0, "angle": 45})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
    let steps = json!([{"command": "edit.undo", "params": {}}, {"command": "gradient.selectStop", "params": {"index": 99}}]);
    let e = s.execute("command.batch", &json!({"commands": steps})).unwrap_err().to_string();
    assert!(e.contains("batch step 1 (`gradient.selectStop`) failed: "), "{e}");
    assert_eq!(s.appearance_item(), None, "no row is active, as before the batch");
    assert_eq!(s.selected_gradient_midpoint(), Some(0), "the top fill's midpoint");
}

/// Undo and Redo of a color-mode step put back the stop or midpoint selected on a tool's default ramp with the defaults.
#[test]
fn undo_and_redo_restore_tool_default_gradient_marks_with_the_paints() {
    for tool in ["livePaintBucket", "shapeBuilder"] {
        for command in ["gradient.selectStop", "gradient.selectMidpoint"] {
            let mut s = session();
            rect(&mut s, 0.0, 0.0, 100.0, 100.0);
            s.select_tool(tool, crate::ViewInfo::default()).unwrap();
            let stops = json!([
                {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
            ]);
            s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
            s.execute(command, &json!({"index": 1})).unwrap();
            s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
            s.execute(command, &json!({"index": 0})).unwrap();
            s.execute("edit.undo", &json!({})).unwrap();
            let selected = if command == "gradient.selectStop" { s.selected_stop() } else { s.selected_gradient_midpoint() };
            assert_eq!(selected, Some(1), "{tool}: {command} before the color mode change");
            s.execute("edit.redo", &json!({})).unwrap();
            let selected = if command == "gradient.selectStop" { s.selected_stop() } else { s.selected_gradient_midpoint() };
            assert_eq!(selected, Some(0), "{tool}: {command} before Undo");
        }
    }
}

#[test]
fn the_selected_stop_belongs_to_its_gradient() {
    let (mut s, a) = annotated();
    let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {}})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    let view = crate::ViewInfo::default();
    assert!(s.tool_claims_key(ToolKey::Delete, view));
    // Other art selected: no stop is selected there, so Delete is not the tool's.
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(s.selected_stop(), None);
    assert!(!s.tool_claims_key(ToolKey::Delete, view));
    // Back on the art it was selected on, it is selected again; the other proxy has none.
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(s.selected_stop(), Some(1));
    s.execute("paint.toggleActive", &json!({})).unwrap();
    assert_eq!(s.selected_stop(), None);
}

#[test]
fn swatches_and_new_art_fit_a_placed_gradient_to_themselves() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let mut g = three_stops();
    g.gradient.kind = GradientKind::Radial;
    let mut q = gradient_param(&g);
    s.execute("paint.setFill", &q).unwrap();
    q["name"] = json!("Placed");
    s.execute("swatch.new", &q).unwrap();
    // New art drawn elsewhere fits the gradient to itself rather than to the first rectangle.
    let b = rect(&mut s, 500.0, 300.0, 100.0, 100.0);
    assert_eq!(fill_gradient(&s, b).geom, None);
    // Applying the swatch fits its gradient to each object, keeping the aspect it was saved with.
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Placed"})).unwrap();
    let geom = fill_geom(&s, b);
    assert_eq!(geom.start, Point::new(550.0, 350.0));
    assert!((geom.aspect - 0.5).abs() < 1e-9 && (geom.length() - 50.0).abs() < 1e-9, "{geom:?}");
    // On type, in text space.
    let t = text(&mut s, 100.0, 400.0);
    s.execute("paint.setFill", &json!({"swatch": "Placed"})).unwrap();
    let (_, doc) = node(&s, t).proxy_gradient(false, None).unwrap();
    let tb = node(&s, t).geometric_bounds().unwrap();
    assert!(doc.start.distance(tb.center()) < 1e-9 && (doc.aspect - 0.5).abs() < 1e-9, "{doc:?} on {tb:?}");
}

#[test]
fn an_explicit_fit_gradient_keeps_its_aspect_for_new_art() {
    let mut s = session();
    let mut p = json!({"fitGradient": true, "gradient": {"kind": "radial", "aspect": 65, "angle": 90}});
    s.execute("paint.setFill", &p).unwrap();
    let a = rect(&mut s, 40.0, 60.0, 40.0, 60.0);
    let b = rect(&mut s, 140.0, 60.0, 40.0, 60.0);
    let geom = fill_geom(&s, a);
    assert_eq!(geom.start, Point::new(60.0, 90.0));
    assert!((geom.aspect - 0.65).abs() < 1e-9 && (geom.angle_deg() - 90.0).abs() < 1e-9, "{geom:?}");

    p["span"] = json!("selection");
    p["ids"] = json!([a.0, b.0]);
    let error = s.execute("paint.setFill", &p).unwrap_err().to_string();
    assert!(error.contains("`fitGradient` requires span"), "{error}");
    assert_eq!(fill_geom(&s, a), geom);
    assert_eq!(fill_geom(&s, b).start, Point::new(160.0, 90.0));
}

/// Dither (Illustrator 30's Gradient panel checkbox): set and cleared through the gradient
/// commands, refused on strokes (it applies to fills), kept by swatches, the params and a native
/// save and load.
#[test]
fn dither_is_a_fill_gradient_option_that_saves_and_loads() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    assert!(!fill_gradient(&s, id).gradient.dither, "off by default");
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("paint.editGradient", &json!({"dither": true})).unwrap();
    assert!(fill_gradient(&s, id).gradient.dither);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    // The params carry it, so a swatch and a copied paint keep it.
    let g = fill_gradient(&s, id);
    assert_eq!(vectorcraft_tools::params::gradient_params(&g)["dither"], json!(true));
    let mut q = gradient_param(&g);
    q["name"] = json!("Smooth");
    s.execute("swatch.new", &q).unwrap();
    let Some(Paint::Gradient(sw)) = s.doc().unwrap().doc.swatch("Smooth").map(|w| w.paint.clone()) else { panic!("a gradient swatch") };
    assert!(sw.gradient.dither);
    // Saved and opened again.
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let Paint::Gradient(saved) = back.node(id).unwrap().appearance.fill_paint() else { panic!("a gradient fill") };
    assert!(saved.gradient.dither, "the native file keeps dither");
    // Written only when on, so files without it (older ones) open with it off.
    assert_eq!(serde_json::to_value(&saved.gradient).unwrap()["dither"], json!(true));
    assert!(serde_json::to_value(Gradient::default()).unwrap().get("dither").is_none());
    let old: Gradient = serde_json::from_value(json!({"kind": "Linear", "stops": []})).unwrap();
    assert!(!old.dither);
    s.execute("paint.editGradient", &json!({"dither": false})).unwrap();
    assert!(!fill_gradient(&s, id).gradient.dither);
    // Strokes: refused, nothing changed.
    s.execute("paint.setStroke", &json!({"gradient": {}})).unwrap();
    let before = node(&s, id).appearance.clone();
    assert!(s.execute("paint.editGradient", &json!({"dither": true, "stroke": true})).is_err());
    assert!(s.execute("paint.setStroke", &json!({"gradient": {"dither": true}})).is_err());
    assert!(s.execute("paint.setStroke", &json!({"swatch": null, "gradient": {"dither": true}})).is_err(), "a null swatch names none");
    assert!(s.execute("paint.editGradient", &json!({"dither": "yes"})).is_err());
    assert!(s.execute("paint.setFill", &json!({"gradient": {"dither": 1}})).is_err());
    assert_eq!(node(&s, id).appearance, before);
}

/// A stroke ignores dither, so one that holds it anyway (swapped from a fill) outlines to a fill
/// without it: Outline Stroke keeps the look.
#[test]
fn an_outlined_stroke_leaves_dither_behind() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setStroke", &json!({"gradient": {}})).unwrap();
    s.execute("paint.setFill", &json!({"gradient": {"dither": true}})).unwrap();
    s.execute("paint.swap", &json!({})).unwrap();
    let Paint::Gradient(st) = node(&s, id).appearance.stroke_paint() else { panic!("a gradient stroke") };
    assert!(st.gradient.dither, "the swapped stroke keeps the option");
    s.execute("object.path.outlineStroke", &json!({})).unwrap();
    let mut fills = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let Paint::Gradient(g) = n.appearance.fill_paint() {
            fills.push(g.gradient.dither);
        }
    });
    assert_eq!(fills, [false, false], "the fill and the outline, neither dithered");
}

/// The Gradient panel's Method (Illustrator 30): `method` set and cleared through the gradient
/// commands, on fills and strokes, kept by the params, swatches and a native save and load;
/// anything but the four method names is refused without editing.
#[test]
fn method_is_a_gradient_option_that_saves_and_loads() {
    use vectorcraft_color::GradientMethod;
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let stops = json!([{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
    assert_eq!(fill_gradient(&s, id).gradient.method, GradientMethod::Classic, "classic by default");
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("paint.editGradient", &json!({"method": "perceptual"})).unwrap();
    let g = fill_gradient(&s, id);
    assert_eq!(g.gradient.method, GradientMethod::Perceptual);
    assert_eq!(g.gradient.stops.len(), 2, "the stops stay as they were");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    // The params carry it, so a swatch and a copied paint keep it.
    assert_eq!(vectorcraft_tools::params::gradient_params(&g)["method"], json!("perceptual"));
    let mut q = gradient_param(&g);
    q["name"] = json!("Even");
    s.execute("swatch.new", &q).unwrap();
    let Some(Paint::Gradient(sw)) = s.doc().unwrap().doc.swatch("Even").map(|w| w.paint.clone()) else { panic!("a gradient swatch") };
    assert_eq!(sw.gradient.method, GradientMethod::Perceptual);
    // Saved and opened again.
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let Paint::Gradient(saved) = back.node(id).unwrap().appearance.fill_paint() else { panic!("a gradient fill") };
    assert_eq!(saved.gradient.method, GradientMethod::Perceptual, "the native file keeps the method");
    // Strokes take it too.
    s.execute("paint.setStroke", &json!({"gradient": {"method": "perceptual"}})).unwrap();
    let Paint::Gradient(st) = node(&s, id).appearance.stroke_paint() else { panic!("a gradient stroke") };
    assert_eq!(st.gradient.method, GradientMethod::Perceptual);
    s.execute("paint.editGradient", &json!({"method": "classic", "stroke": true})).unwrap();
    let Paint::Gradient(st) = node(&s, id).appearance.stroke_paint() else { panic!("a gradient stroke") };
    assert_eq!(st.gradient.method, GradientMethod::Classic);
    // Bad values: refused, nothing changed.
    let before = node(&s, id).appearance.clone();
    for bad in [json!("smooth"), json!(1), json!(true)] {
        let e = s.execute("paint.editGradient", &json!({"method": bad})).unwrap_err().to_string();
        assert!(e.contains("`method` must be classic, perceptual, hue-clockwise or hue-counterclockwise"), "{e}");
        assert!(s.execute("paint.setFill", &json!({"gradient": {"method": bad}})).is_err());
    }
    assert_eq!(node(&s, id).appearance, before);
    s.execute("paint.editGradient", &json!({"method": "Classic", "stroke": false})).unwrap();
    assert_eq!(fill_gradient(&s, id).gradient.method, GradientMethod::Classic);
    assert!(vectorcraft_tools::params::gradient_params(&fill_gradient(&s, id)).get("method").is_none());
    // With dither: one edit sets both, and the params carry both back.
    s.execute("paint.editGradient", &json!({"method": "perceptual", "dither": true, "stroke": false})).unwrap();
    let g = fill_gradient(&s, id);
    assert!(g.gradient.dither && g.gradient.method == GradientMethod::Perceptual);
    let p = vectorcraft_tools::params::gradient_params(&g);
    assert_eq!((&p["method"], &p["dither"]), (&json!("perceptual"), &json!(true)));
    s.execute("paint.setFill", &json!({"gradient": p})).unwrap();
    let back = fill_gradient(&s, id);
    assert!(back.gradient.dither && back.gradient.method == GradientMethod::Perceptual);
}

/// The hue methods: `method` hue-clockwise and hue-counterclockwise set through the gradient
/// commands on fills and strokes, as one undo step, kept by the params, a swatch, a saved preset
/// and a native save and load, and written with or without the hyphen.
#[test]
fn the_hue_methods_are_set_saved_and_loaded() {
    use vectorcraft_color::GradientMethod;
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
    for (name, method, middle) in
        [("hue-clockwise", GradientMethod::HueClockwise, "#ff00ff"), ("hue-counterclockwise", GradientMethod::HueCounterclockwise, "#00ff00")]
    {
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("paint.editGradient", &json!({"method": name})).unwrap();
        let g = fill_gradient(&s, id);
        assert_eq!(g.gradient.method, method);
        assert_eq!(g.gradient.stops.len(), 2, "{name}: the stops stay as they were");
        assert_eq!(g.gradient.sample(0.5).0.to_hex(), middle, "{name}: halfway around the wheel");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{name}: one undo step");
        // The params carry it, so a swatch, a preset and a copied paint keep it.
        let p = vectorcraft_tools::params::gradient_params(&g);
        assert_eq!(p["method"], json!(name));
        let mut q = gradient_param(&g);
        q["name"] = json!(format!("Wheel {name}"));
        s.execute("swatch.new", &q).unwrap();
        let Some(Paint::Gradient(sw)) = s.doc().unwrap().doc.swatch(&format!("Wheel {name}")).map(|w| w.paint.clone()) else {
            panic!("a gradient swatch")
        };
        assert_eq!(sw.gradient.method, method, "{name}: the swatch");
        s.execute("gradient.presets.save", &json!({"name": format!("Preset {name}")})).unwrap();
        s.execute("paint.editGradient", &json!({"method": "classic"})).unwrap();
        s.execute("gradient.presets.apply", &json!({"name": format!("Preset {name}")})).unwrap();
        assert_eq!(fill_gradient(&s, id).gradient.method, method, "{name}: the preset");
        // Saved and opened again.
        let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
        let Paint::Gradient(saved) = back.node(id).unwrap().appearance.fill_paint() else { panic!("a gradient fill") };
        assert_eq!(saved.gradient.method, method, "{name}: the native file keeps the method");
    }
    // Strokes take it too, and the name reads without the hyphen and in any case.
    for (name, method) in [("hue-clockwise", GradientMethod::HueClockwise), ("hue-counterclockwise", GradientMethod::HueCounterclockwise)] {
        for written in [name.replace('-', " "), name.replace('-', "").to_uppercase()] {
            s.execute("paint.setStroke", &json!({"gradient": {"method": "classic"}})).unwrap();
            s.execute("paint.editGradient", &json!({"method": written, "stroke": true})).unwrap();
            let Paint::Gradient(st) = node(&s, id).appearance.stroke_paint() else { panic!("a gradient stroke") };
            assert_eq!(st.gradient.method, method, "{written}");
        }
    }
    // Reverse gives the same ramp the other way round: the hue method turns with the stops, so
    // the middle keeps its color, unless the edit names a method too.
    s.execute("paint.editGradient", &json!({"method": "hue-clockwise", "stroke": false})).unwrap();
    let before = fill_gradient(&s, id).gradient;
    s.execute("paint.editGradient", &json!({"reverse": true, "stroke": false})).unwrap();
    let after = fill_gradient(&s, id).gradient;
    assert_eq!(after.method, GradientMethod::HueCounterclockwise);
    assert_eq!((after.stops[0].color.to_hex(), after.stops[1].color.to_hex()), ("#0000ff".to_string(), "#ff0000".to_string()));
    for t in [0.25, 0.5, 0.75] {
        assert_eq!(after.sample(t).0.to_hex(), before.sample(1.0 - t).0.to_hex(), "reversed at {t}");
    }
    s.execute("paint.editGradient", &json!({"reverse": true, "method": "hue-counterclockwise", "stroke": false})).unwrap();
    assert_eq!(fill_gradient(&s, id).gradient.method, GradientMethod::HueCounterclockwise, "a method in the edit wins");
    // Half a name is refused, nothing changed.
    let before = node(&s, id).appearance.clone();
    for bad in ["hue", "clockwise", "hue-clock"] {
        let e = s.execute("paint.editGradient", &json!({"method": bad})).unwrap_err().to_string();
        assert!(e.contains("`method` must be classic, perceptual, hue-clockwise or hue-counterclockwise"), "{bad}: {e}");
    }
    assert_eq!(node(&s, id).appearance, before);
}

/// A conic gradient through `paint.setFill`, the Gradient panel's edits, transforms, the params
/// agents and swatches read, and the native format.
#[test]
fn a_conic_gradient_is_set_edited_transformed_and_saved() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "conic"}})).unwrap();
    let g = fill_gradient(&s, id);
    assert_eq!(g.gradient.kind, GradientKind::Conic);
    // Unplaced, it sweeps from the right about the box's center.
    let geom = g.resolve(node(&s, id).geometric_bounds().unwrap());
    assert_eq!(geom.start, Point::new(200.0, 150.0));
    assert!((geom.param_at(GradientKind::Conic, Point::new(200.0, 190.0)) - 0.25).abs() < 1e-9);
    // `angle` and `conical` name it too.
    for name in ["angle", "conical", "CONICAL"] {
        s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
        s.execute("paint.editGradient", &json!({"kind": name})).unwrap();
        assert_eq!(fill_gradient(&s, id).gradient.kind, GradientKind::Conic, "{name}");
    }
    let e = s.execute("paint.editGradient", &json!({"kind": "spiral"})).unwrap_err().to_string();
    assert!(e.contains("(linear, radial, conic, diamond, freeform, contour)"), "{e}");
    // Placed, an angle turns the vector about the center.
    s.execute("paint.setGradientGeom", &json!({"start": [200, 150], "end": [260, 150], "aspect": 50})).unwrap();
    s.execute("paint.editGradient", &json!({"angle": 90})).unwrap();
    let g = fill_geom(&s, id);
    assert!(g.start.distance(Point::new(200.0, 150.0)) < 1e-9 && g.end.distance(Point::new(200.0, 90.0)) < 1e-9, "{g:?}");
    // A reflection mirrors the sweep (a negative aspect): each point keeps its color.
    let p = Point::new(230.0, 170.0);
    let before = g.param_at(GradientKind::Conic, p);
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    let m = fill_geom(&s, id);
    assert!(m.is_mirrored(), "{m:?}");
    assert!((m.param_at(GradientKind::Conic, Point::new(170.0, 170.0)) - before).abs() < 1e-9);
    // An aspect edit sets what it is given: the Gradient panel sends a mirrored conic's sign.
    s.execute("paint.editGradient", &json!({"aspect": -80})).unwrap();
    assert_eq!(fill_geom(&s, id).aspect, -0.8);
    s.execute("paint.setGradientGeom", &json!({"aspect": 40})).unwrap();
    assert_eq!(fill_geom(&s, id).aspect, 0.4);
    // A rotation carries it along.
    let g = fill_geom(&s, id);
    let before = g.param_at(GradientKind::Conic, p);
    s.execute("object.rotate", &json!({"angle": 30, "origin": [200, 150]})).unwrap();
    let r = craft_geom::Affine::rotate_about(-30f64.to_radians(), Point::new(200.0, 150.0));
    let after = fill_geom(&s, id).param_at(GradientKind::Conic, r * p);
    assert!((after - before).abs() < 1e-9, "{before} vs {after}");
    // The params give it back, and the native format keeps it.
    s.execute("paint.editGradient", &json!({"aspect": -60})).unwrap();
    let want = fill_gradient(&s, id);
    let params = vectorcraft_tools::params::gradient_params(&want);
    assert_eq!((params["kind"].as_str(), params["aspect"].as_f64()), (Some("conic"), Some(-60.0)));
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setFill", &json!({ "gradient": params })).unwrap();
    let got = fill_gradient(&s, id);
    assert_eq!((&got.gradient, got.geom), (&want.gradient, want.geom));
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let Paint::Gradient(g) = back.node(id).unwrap().appearance.fill_paint() else { panic!("the gradient is lost") };
    assert_eq!((g.gradient.kind, g.geom), (GradientKind::Conic, want.geom));
}

/// A free distort that is not affine moves a conic as it moves a radial gradient: by the warp
/// near its center, not near the middle of its vector.
#[test]
fn a_warp_moves_a_conic_by_its_center() {
    let warped = |kind: &str| {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("paint.setFill", &json!({"gradient": {"kind": kind, "start": [20, 30], "end": [90, 30], "aspect": 60}})).unwrap();
        s.execute("object.distort", &json!({"corners": [[0, 0], [100, 0], [140, 130], [-20, 100]]})).unwrap();
        fill_geom(&s, id)
    };
    let (conic, radial, linear) = (warped("conic"), warped("radial"), warped("linear"));
    assert!(conic.start.distance(radial.start) < 1e-9, "{conic:?} vs {radial:?}");
    assert!(conic.start.distance(linear.start) > 0.1, "a linear gradient moves by its middle: {linear:?}");
}

/// A gradient placed past the warp's horizon, on a path or on a layer, and a freeform point there follow
/// the warp at the center of the art. A freeform point in front of the horizon goes where the warp takes it.
#[test]
fn a_gradient_placed_past_the_warps_horizon_goes_with_the_art() {
    // The warp is (x, y) / (1 - x / 200). At the center (50, 10) it gives (200, 40) / 3, and x grows by
    // 16 / 9 and y by 4 / 45 for each point to the right.
    let warp = |s: &mut Session, id: NodeId| {
        s.execute("object.distort", &json!({"ids": [id.0], "from": [0, 0, 100, 100], "corners": [[0, 0], [200, 0], [200, 200], [0, 100]]})).unwrap();
    };
    let want = Point::new(200.0 / 3.0 + 170.0 * 16.0 / 9.0, 40.0 / 3.0 + 170.0 * 4.0 / 45.0);
    let radial = json!({"gradient": {"kind": "radial", "start": [220, 10], "end": [230, 10]}});
    for place in ["a path", "a layer", "a layer of an instance"] {
        let mut s = session();
        let path = rect(&mut s, 40.0, 0.0, 20.0, 20.0);
        s.execute("paint.setFill", &radial).unwrap();
        let mut id = path;
        if place != "a path" {
            let look = node(&s, path).appearance.clone();
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            id = d.layers[0].id;
            d.node_mut(id).unwrap().appearance = look;
            if place == "a layer of an instance" {
                // The art is drawn where the path is. The square that stands for the instance is around
                // (300, 0), past the horizon.
                let art = craft_geom::shapes::rectangle(craft_geom::Rect::new(-260.0, 0.0, -240.0, 20.0));
                let art = std::sync::Arc::new(vectorcraft_doc::Node::path(d.alloc_id(), art, vectorcraft_doc::Appearance::default_art()));
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art });
                let kind = vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Far".into(), xf: craft_geom::Affine::translate((300.0, 0.0)) };
                let instance = std::sync::Arc::new(vectorcraft_doc::Node::new(d.alloc_id(), kind));
                *d.node_mut(id).unwrap().children_mut().unwrap() = vec![instance];
            }
        }
        warp(&mut s, id);
        let start = fill_geom(&s, id).start;
        assert!(start.distance(want) < 1e-6, "on {place}: {start:?}, not {want:?}");
    }
    // All of this path is past the horizon, so its gradient stays.
    let mut s = session();
    let id = rect(&mut s, 210.0, 0.0, 20.0, 20.0);
    s.execute("paint.setFill", &radial).unwrap();
    warp(&mut s, id);
    assert_eq!(fill_geom(&s, id).start, Point::new(220.0, 10.0));
    // At (220, 10), the derivative maps the axes to (100, 5) and (0, -10).
    // For this mirror, the closest counterclockwise angle to zero is -atan(5 / 100).
    let expected_angle = -0.05_f64.atan().to_degrees();
    let angle = node(&s, id).bbox_angle;
    assert!((angle - expected_angle).abs() < 1e-6, "expected {expected_angle} degrees, got {angle}");
    let mut s = session();
    let id = rect(&mut s, 40.0, 0.0, 20.0, 20.0);
    let points = json!([{"at": [40, 10], "color": "#ff0000"}, {"at": [220, 10], "color": "#0000ff"}]);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "freeform", "freeform": {"points": points}}})).unwrap();
    warp(&mut s, id);
    let at: Vec<Point> = fill_gradient(&s, id).freeform.expect("freeform").points.iter().map(|p| p.at).collect();
    assert_eq!(at.len(), 2);
    assert!(at[0].distance(Point::new(50.0, 12.5)) < 1e-6 && at[1].distance(want) < 1e-6, "{at:?}, not {want:?}");
}

#[test]
fn a_placed_linear_gradient_follows_the_derivative_near_the_warps_horizon() {
    let mut s = session();
    let id = rect(&mut s, 198.0, 10.0, 1.75, 10.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear", "start": [199.25, 12], "end": [199.75, 12]}})).unwrap();
    s.execute("object.distort", &json!({"from": [0, 0, 100, 100], "corners": [[0, 0], [200, 0], [200, 200], [0, 100]]})).unwrap();

    // The warp is (x, y) / (1 - x / 200). The midpoint is 0.5 pt before the horizon.
    let (x, y) = (199.5, 12.0);
    let w = 1.0 - x / 200.0;
    let center = Point::new(x / w, y / w);
    let slope = craft_geom::Vec2::new(1.0, y / 200.0) / (w * w);
    let start = center - slope * 0.25;
    // The derivative keeps the isolines vertical, so the gradient vector stays horizontal.
    let end = start + craft_geom::Vec2::new(slope.x * 0.5, 0.0);
    let g = fill_geom(&s, id);
    // The coordinates are near 80,000, so the solved warp gives them less exactly.
    assert!(g.start.distance(start) < 1e-3, "{g:?}, not {start:?}");
    assert!(g.end.distance(end) < 1e-3, "{g:?}, not {end:?}");
}

/// A negative aspect mirrors a conic's sweep where the gradient is given one, and a mirrored
/// conic swatch lands mirrored on other art. Other kinds refuse a negative aspect, and a conic
/// refuses a focal point.
#[test]
fn a_negative_aspect_mirrors_only_a_conic() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "conic", "aspect": -50}})).unwrap();
    assert_eq!(fill_gradient(&s, id).geom.map(|g| g.aspect), Some(-0.5));
    s.execute("paint.setFill", &json!({"gradient": {"kind": "conic", "start": [0, 0], "end": [10, 0], "aspect": -200}})).unwrap();
    assert_eq!(fill_gradient(&s, id).geom.map(|g| g.aspect), Some(-2.0));
    let mut q = gradient_param(&fill_gradient(&s, id));
    q["name"] = json!("Mirrored");
    s.execute("swatch.new", &q).unwrap();
    let b = rect(&mut s, 500.0, 300.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"swatch": "Mirrored"})).unwrap();
    assert_eq!(fill_gradient(&s, b).geom.map(|g| g.aspect), Some(-2.0));
    // Radial (and linear) gradients have no mirror: a negative aspect is an error, whichever
    // command gives it, and the gradient stays as it was.
    let before = fill_gradient(&s, b);
    for kind in ["radial", "linear"] {
        let e = s.execute("paint.setFill", &json!({"gradient": {"kind": kind, "aspect": -50}})).unwrap_err().to_string();
        assert!(e.contains("aspect"), "{kind}: {e}");
        let e = s.execute("paint.setFill", &json!({"gradient": {"kind": kind, "start": [0, 0], "end": [10, 0], "aspect": -50}})).unwrap_err();
        assert!(e.to_string().contains("aspect"), "{kind}: {e}");
    }
    assert_eq!(fill_gradient(&s, b), before);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial", "aspect": 50}})).unwrap();
    let radial = fill_gradient(&s, b);
    assert!(s.execute("paint.editGradient", &json!({"aspect": -50})).is_err());
    assert!(s.execute("paint.setGradientGeom", &json!({"aspect": -50})).is_err());
    assert!(s.execute("paint.editGradient", &json!({"kind": "linear", "aspect": -50})).is_err());
    assert_eq!(fill_gradient(&s, b), radial);
    // Turned conic in the same edit, a negative aspect mirrors it.
    s.execute("paint.editGradient", &json!({"kind": "conic", "aspect": -50})).unwrap();
    assert_eq!(fill_gradient(&s, b).geom.map(|g| g.aspect), Some(-0.5));
    // A conic has no focal point: one given is an error, and null is allowed.
    let e = s.execute("paint.setFill", &json!({"gradient": {"kind": "conic", "start": [500, 300], "end": [550, 300], "focal": [510, 300]}}));
    assert!(e.unwrap_err().to_string().contains("focal"));
    s.execute("paint.setFill", &json!({"gradient": {"kind": "conic", "start": [500, 300], "end": [550, 300], "focal": null}})).unwrap();
    assert_eq!(fill_gradient(&s, b).geom.unwrap().focal, None);
    assert!(s.execute("paint.setGradientGeom", &json!({"focal": [510, 300]})).unwrap_err().to_string().contains("focal"));
    // A selected conic takes a negative aspect while the default paint is linear: the default
    // takes its size.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "conic"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"aspect": -70})).unwrap();
    assert_eq!(fill_gradient(&s, b).geom.map(|g| g.aspect), Some(-0.7));
    // A linear gradient keeps no focal point, as paint.setGradientGeom leaves it.
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear", "start": [500, 300], "end": [550, 300], "focal": [510, 300]}})).unwrap();
    assert_eq!(fill_gradient(&s, b).geom.unwrap().focal, None);
}

/// Saved as `.ai`, as PDF with its editing data and as SVG with its editing data, then opened, a
/// mirrored, squashed conic comes back as it was; a PDF without editing data gives it back from
/// its sweep shading.
#[test]
fn a_conic_survives_saving_as_ai_pdf_and_svg() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "conic", "start": [180, 140], "end": [240, 110], "aspect": -60}})).unwrap();
    let want = fill_gradient(&s, id);
    let reopened = |s: &mut Session, format: &str, p: Value| {
        let mut p = p;
        p["format"] = json!(format);
        let r = s.execute("file.saveCopy", &p).unwrap();
        let mut back = session();
        back.execute("document.open", &json!({"name": format!("t.{format}"), "dataBase64": r["dataBase64"]})).unwrap();
        let mut found = None;
        back.doc().unwrap().doc.walk(|n| {
            if let (None, Paint::Gradient(g)) = (&found, n.appearance.fill_paint()) {
                found = Some(*g.clone());
            }
        });
        found.unwrap_or_else(|| panic!("{format}: the gradient is lost"))
    };
    for (format, p) in [("ai", json!({})), ("pdf", json!({"preserveEditing": true})), ("svg", json!({"preserveEditing": true}))] {
        let got = reopened(&mut s, format, p);
        assert_eq!((got.gradient.kind, got.geom), (GradientKind::Conic, want.geom), "{format}");
    }
    let got = reopened(&mut s, "pdf", json!({"preserveEditing": false}));
    assert_eq!(got.gradient.kind, GradientKind::Conic);
    let (g, w) = (got.geom.unwrap(), want.geom.unwrap());
    assert!(g.is_mirrored() && g.start.distance(w.start) < 0.05, "{g:?}");
    for p in [Point::new(120.0, 120.0), Point::new(280.0, 180.0), Point::new(200.0, 105.0)] {
        assert!((g.param_at(GradientKind::Conic, p) - w.param_at(GradientKind::Conic, p)).abs() < 2e-3, "{p:?}: {g:?}");
    }
}

/// Turning a gradient conic is one undo step, and undoing it gives the gradient back as it was.
#[test]
fn making_a_gradient_conic_is_one_undo_step() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial"}})).unwrap();
    let (before, steps) = (fill_gradient(&s, id), s.doc().unwrap().history.undo.len());
    s.execute("paint.editGradient", &json!({"kind": "conic", "angle": 45})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fill_gradient(&s, id), before);
}

/// A diamond gradient through `paint.setFill`, the Gradient panel's edits, transforms, the params
/// agents and swatches read, and the native format.
#[test]
fn a_diamond_gradient_is_set_edited_transformed_and_saved() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "diamond"}})).unwrap();
    let g = fill_gradient(&s, id);
    assert_eq!(g.gradient.kind, GradientKind::Diamond);
    // Unplaced, it runs from the box's center out to a square whose edges pass through the box's
    // corners.
    let geom = g.resolve(node(&s, id).geometric_bounds().unwrap());
    assert_eq!((geom.start, geom.end), (Point::new(200.0, 150.0), Point::new(350.0, 150.0)));
    for (p, t) in [
        (Point::new(300.0, 200.0), 1.0),
        (Point::new(100.0, 100.0), 1.0),
        (Point::new(250.0, 150.0), 1.0 / 3.0),
        (Point::new(200.0, 175.0), 1.0 / 6.0),
    ] {
        assert!((geom.param_at(GradientKind::Diamond, p) - t).abs() < 1e-9, "{p:?}");
    }
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "DIAMOND"})).unwrap();
    assert_eq!(fill_gradient(&s, id).gradient.kind, GradientKind::Diamond);
    let e = s.execute("paint.editGradient", &json!({"kind": "spiral"})).unwrap_err().to_string();
    assert!(e.contains("(linear, radial, conic, diamond, freeform, contour)"), "{e}");
    // Placed, an angle turns the vector about the center.
    s.execute("paint.setGradientGeom", &json!({"start": [200, 150], "end": [260, 150], "aspect": 50})).unwrap();
    s.execute("paint.editGradient", &json!({"angle": 90})).unwrap();
    let g = fill_geom(&s, id);
    assert!(g.start.distance(Point::new(200.0, 150.0)) < 1e-9 && g.end.distance(Point::new(200.0, 90.0)) < 1e-9, "{g:?}");
    // A reflection keeps each point's color.
    let p = Point::new(230.0, 170.0);
    let before = g.param_at(GradientKind::Diamond, p);
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    let m = fill_geom(&s, id);
    assert!(m.aspect > 0.0, "{m:?}");
    assert!((m.param_at(GradientKind::Diamond, Point::new(170.0, 170.0)) - before).abs() < 1e-9);
    // A rotation carries it along.
    let before = m.param_at(GradientKind::Diamond, p);
    s.execute("object.rotate", &json!({"angle": 30, "origin": [200, 150]})).unwrap();
    let r = craft_geom::Affine::rotate_about(-30f64.to_radians(), Point::new(200.0, 150.0));
    let after = fill_geom(&s, id).param_at(GradientKind::Diamond, r * p);
    assert!((after - before).abs() < 1e-9, "{before} vs {after}");
    // The params give it back, and the native format keeps it.
    s.execute("paint.editGradient", &json!({"aspect": 60})).unwrap();
    let want = fill_gradient(&s, id);
    let params = vectorcraft_tools::params::gradient_params(&want);
    assert_eq!((params["kind"].as_str(), params["aspect"].as_f64()), (Some("diamond"), Some(60.0)));
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setFill", &json!({ "gradient": params })).unwrap();
    let got = fill_gradient(&s, id);
    assert_eq!((&got.gradient, got.geom), (&want.gradient, want.geom));
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let Paint::Gradient(g) = back.node(id).unwrap().appearance.fill_paint() else { panic!("the gradient is lost") };
    assert_eq!((g.gradient.kind, g.geom), (GradientKind::Diamond, want.geom));
}

/// A diamond refuses a negative aspect and a focal point, from every command that gives one, and
/// the gradient stays as it was; a null focal point is allowed.
#[test]
fn a_diamond_refuses_a_negative_aspect_and_a_focal_point() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "diamond", "start": [200, 150], "end": [260, 150], "aspect": 50}})).unwrap();
    let before = fill_gradient(&s, id);
    for p in [
        json!({"gradient": {"kind": "diamond", "aspect": -50}}),
        json!({"gradient": {"kind": "diamond", "start": [0, 0], "end": [10, 0], "aspect": -50}}),
    ] {
        assert!(s.execute("paint.setFill", &p).unwrap_err().to_string().contains("aspect"), "{p}");
    }
    assert!(s.execute("paint.editGradient", &json!({"aspect": -50})).is_err());
    assert!(s.execute("paint.setGradientGeom", &json!({"aspect": -50})).is_err());
    assert!(s.execute("paint.editGradient", &json!({"kind": "radial", "aspect": -50})).is_err());
    let e = s.execute("paint.setFill", &json!({"gradient": {"kind": "diamond", "start": [200, 150], "end": [260, 150], "focal": [210, 150]}}));
    assert!(e.unwrap_err().to_string().contains("focal"));
    assert!(s.execute("paint.setGradientGeom", &json!({"focal": [210, 150]})).unwrap_err().to_string().contains("focal"));
    assert_eq!(fill_gradient(&s, id), before);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "diamond", "start": [200, 150], "end": [260, 150], "focal": null}})).unwrap();
    assert_eq!(fill_gradient(&s, id).geom.unwrap().focal, None);
}

/// A free distort that is not affine moves a diamond by the warp near its center, as it moves a
/// radial gradient.
#[test]
fn a_warp_moves_a_diamond_by_its_center() {
    let warped = |kind: &str| {
        let mut s = session();
        let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        s.execute("paint.setFill", &json!({"gradient": {"kind": kind, "start": [20, 30], "end": [90, 30], "aspect": 60}})).unwrap();
        s.execute("object.distort", &json!({"corners": [[0, 0], [100, 0], [140, 130], [-20, 100]]})).unwrap();
        fill_geom(&s, id)
    };
    let (diamond, radial) = (warped("diamond"), warped("radial"));
    assert!(diamond.start.distance(radial.start) < 1e-9, "{diamond:?} vs {radial:?}");
}

/// Saved as `.ai`, as PDF with its editing data and as SVG with its editing data, then opened, a
/// turned, squashed diamond comes back as it was.
#[test]
fn a_diamond_survives_saving_as_ai_pdf_and_svg() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "diamond", "start": [180, 140], "end": [240, 110], "aspect": 60}})).unwrap();
    let want = fill_gradient(&s, id);
    for format in ["ai", "pdf", "svg"] {
        let r = s.execute("file.saveCopy", &json!({"format": format, "preserveEditing": true})).unwrap();
        let mut back = session();
        back.execute("document.open", &json!({"name": format!("t.{format}"), "dataBase64": r["dataBase64"]})).unwrap();
        let mut found = None;
        back.doc().unwrap().doc.walk(|n| {
            if let (None, Paint::Gradient(g)) = (&found, n.appearance.fill_paint()) {
                found = Some(*g.clone());
            }
        });
        let got = found.unwrap_or_else(|| panic!("{format}: the gradient is lost"));
        assert_eq!((got.gradient.kind, got.geom), (GradientKind::Diamond, want.geom), "{format}");
    }
}

/// Turning a gradient diamond is one undo step, and undoing it gives the gradient back as it was.
#[test]
fn making_a_gradient_diamond_is_one_undo_step() {
    let mut s = session();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial"}})).unwrap();
    let (before, steps) = (fill_gradient(&s, id), s.doc().unwrap().history.undo.len());
    s.execute("paint.editGradient", &json!({"kind": "diamond", "angle": 45})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fill_gradient(&s, id), before);
}

/// `paint.setFill` and `paint.editGradient` take a spread and a count for each kind of gradient
/// that has ends; the params give them back, the native format keeps them, and a change is one
/// undo step while an edit that changes nothing records none.
#[test]
fn a_gradient_takes_a_spread_and_a_count() {
    use vectorcraft_color::GradientSpread;
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    for kind in ["linear", "radial", "conic", "diamond"] {
        s.execute("paint.setFill", &json!({"gradient": {"kind": kind, "spread": "Reflect", "repeats": 4}})).unwrap();
        let g = fill_gradient(&s, id);
        assert_eq!((g.gradient.spread, g.gradient.repeats), (GradientSpread::Reflect, 4), "{kind}");
        let params = vectorcraft_tools::params::gradient_params(&g);
        assert_eq!((params["spread"].as_str(), params["repeats"].as_u64()), (Some("reflect"), Some(4)), "{kind}");
        s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
        assert_eq!(fill_gradient(&s, id).gradient.spread, GradientSpread::Pad, "a new gradient pads");
        s.execute("paint.setFill", &json!({ "gradient": params })).unwrap();
        assert_eq!(fill_gradient(&s, id).gradient, g.gradient, "{kind}");
    }
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("paint.editGradient", &json!({"spread": "repeat", "repeats": 2})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "one step");
    let g = fill_gradient(&s, id);
    assert_eq!((g.gradient.spread, g.gradient.repeats), (GradientSpread::Repeat, 2));
    s.execute("paint.editGradient", &json!({"spread": "repeat", "repeats": 2})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "nothing changed: no step");
    s.execute("paint.editGradient", &json!({"spread": "pad"})).unwrap();
    assert_eq!(fill_gradient(&s, id).gradient.repeats, 2, "Pad keeps the count for later");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(fill_gradient(&s, id), g);
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let Paint::Gradient(saved) = back.node(id).unwrap().appearance.fill_paint() else { panic!("the gradient is lost") };
    assert_eq!((saved.gradient.spread, saved.gradient.repeats), (GradientSpread::Repeat, 2));
    // The params of a gradient that pads give back the count it keeps.
    s.execute("paint.editGradient", &json!({"spread": "pad"})).unwrap();
    let params = vectorcraft_tools::params::gradient_params(&fill_gradient(&s, id));
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setFill", &json!({ "gradient": params })).unwrap();
    assert_eq!((fill_gradient(&s, id).gradient.spread, fill_gradient(&s, id).gradient.repeats), (GradientSpread::Pad, 2), "{params}");
}

/// A spread or count a gradient can't take is an error, from every command that sets one, and the
/// gradient stays as it was: an unknown spread, a count that is not a whole number from 1 to 100,
/// and a spread other than pad on a freeform gradient.
#[test]
fn a_bad_spread_or_count_is_refused() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "radial", "spread": "repeat", "repeats": 3}})).unwrap();
    let before = fill_gradient(&s, id);
    let steps = s.doc().unwrap().history.undo.len();
    for bad in [json!({"spread": "mirror"}), json!({"spread": 1}), json!({"spread": true})] {
        let e = s.execute("paint.editGradient", &bad).unwrap_err().to_string();
        assert!(e.contains("`spread` must be pad, repeat or reflect"), "{bad}: {e}");
    }
    for n in [json!(0), json!(-2), json!(1.5), json!(101), json!(1e9), json!("3"), json!(f64::MAX)] {
        let e = s.execute("paint.editGradient", &json!({ "repeats": n })).unwrap_err().to_string();
        assert!(e.contains("`repeats` must be a whole number from 1 to 100"), "{n}: {e}");
        let e = s.execute("paint.setFill", &json!({"gradient": {"kind": "linear", "repeats": n}})).unwrap_err().to_string();
        assert!(e.contains("`repeats`"), "{n}: {e}");
    }
    let freeform = json!({"kind": "freeform", "spread": "reflect"});
    let e = s.execute("paint.editGradient", &freeform).unwrap_err().to_string();
    assert!(e.contains("`spread` applies to linear, radial, conic and diamond gradients"), "{e}");
    let e = s.execute("paint.setFill", &json!({ "gradient": freeform })).unwrap_err().to_string();
    assert!(e.contains("`spread` applies to"), "{e}");
    assert_eq!(fill_gradient(&s, id), before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    // Pad on a freeform gradient is allowed (it has nothing to spread), and 100 is the most.
    s.execute("paint.editGradient", &json!({"repeats": 100})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform", "spread": "pad"})).unwrap();
    // A repeating gradient turned freeform: its params, which carry no spread, set it again.
    s.execute("paint.editGradient", &json!({"kind": "radial", "spread": "reflect"})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    let params = vectorcraft_tools::params::gradient_params(&fill_gradient(&s, id));
    assert!(params.get("spread").is_none(), "{params}");
    s.execute("paint.setFill", &json!({ "gradient": params })).unwrap();
}

/// A spread for a selected gradient applies while the gradient used last, the default, is a
/// freeform one, which keeps no spread.
#[test]
fn a_spread_for_a_selected_gradient_leaves_a_freeform_default_alone() {
    use vectorcraft_color::GradientSpread;
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "freeform"}})).unwrap();
    s.execute("paint.editGradient", &json!({"ids": [a.0], "spread": "repeat", "repeats": 3})).unwrap();
    let g = fill_gradient(&s, a);
    assert_eq!((g.gradient.spread, g.gradient.repeats), (GradientSpread::Repeat, 3));
}

/// A preset keeps its spread and count: saved from a gradient, applied to another object.
#[test]
fn a_gradient_preset_keeps_its_spread() {
    use vectorcraft_color::GradientSpread;
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "conic", "spread": "reflect", "repeats": 5}})).unwrap();
    s.execute("gradient.presets.save", &json!({"name": "Fan"})).unwrap();
    let b = rect(&mut s, 200.0, 0.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("gradient.presets.apply", &json!({"name": "Fan"})).unwrap();
    let g = fill_gradient(&s, b);
    assert_eq!((g.gradient.kind, g.gradient.spread, g.gradient.repeats), (GradientKind::Conic, GradientSpread::Reflect, 5));
    assert_eq!(fill_gradient(&s, a).gradient.repeats, 5);
}

/// A gradient set back to Pad keeps its count for later, and still matches a saved preset and a
/// swatch of the same gradient; while it repeats, the spread tells them apart.
#[test]
fn a_padding_gradient_matches_whatever_count_it_keeps() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let ramp = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    s.execute("paint.setFill", &json!({ "gradient": ramp })).unwrap();
    s.execute("gradient.presets.save", &json!({"name": "Plain"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Plain", "paint": {"gradient": ramp}})).unwrap();
    let unused = |s: &mut Session| s.execute("swatch.unused", &json!({})).unwrap()["names"].as_array().unwrap().contains(&json!("Plain"));
    assert!(!unused(&mut s));
    s.execute("paint.editGradient", &json!({"spread": "repeat", "repeats": 5})).unwrap();
    assert_eq!(s.active_saved_gradient_preset(), None, "a repeating gradient is another ramp");
    assert!(unused(&mut s), "nothing paints the swatch's gradient");
    s.execute("paint.editGradient", &json!({"spread": "pad"})).unwrap();
    assert_eq!(fill_gradient(&s, a).gradient.repeats, 5);
    assert_eq!(s.active_saved_gradient_preset(), Some("Plain"));
    assert!(!unused(&mut s), "the gradient paints as the swatch does");
}

/// Restoring defaults through Undo, Redo or group cancellation keeps another tab's default stop or midpoint only
/// when its own fill or stroke stays the same, including tool defaults while art is selected.
#[test]
fn restoring_defaults_checks_other_documents_default_marks() {
    for restore in ["edit.undo", "edit.redo", "cancel"] {
        for tool in [None, Some("livePaintBucket")] {
            for stroke in [false, true] {
                for command in ["gradient.selectStop", "gradient.selectMidpoint"] {
                    for unchanged in [false, true] {
                        let mut s = session();
                        let ramp = json!({"gradient": {"stops": [
                            {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#808080"}, {"offset": 1, "color": "#000000"}
                        ]}, "focus": false});
                        s.execute("paint.setFill", &ramp).unwrap();
                        s.execute("paint.setStroke", &ramp).unwrap();
                        let before = s.paint.clone();
                        if restore == "cancel" {
                            s.begin_undo_group();
                        }
                        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
                        let after = s.paint.clone();
                        if restore == "edit.redo" {
                            s.execute("edit.undo", &json!({})).unwrap();
                        }
                        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
                        if let Some(tool) = tool {
                            rect(&mut s, 0.0, 0.0, 100.0, 100.0);
                            s.select_tool(tool, crate::ViewInfo::default()).unwrap();
                        }
                        let target = if restore == "edit.redo" { &after } else { &before };
                        s.paint = target.clone();
                        let change_fill = if unchanged { stroke } else { !stroke };
                        let change = if change_fill { "paint.setFill" } else { "paint.setStroke" };
                        s.execute(
                            change,
                            &json!({"gradient": {"stops": [
                            {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}
                        ]}, "focus": false}),
                        )
                        .unwrap();
                        if s.fill_active == stroke {
                            s.execute("paint.toggleActive", &json!({})).unwrap();
                        }
                        s.execute(command, &json!({"index": 0})).unwrap();
                        s.execute("document.activate", &json!({"index": 0})).unwrap();
                        let same = if stroke { s.paint.stroke == target.stroke } else { s.paint.fill == target.fill };
                        assert_eq!(same, unchanged, "the marked paint matches the restore target only in the unchanged case");
                        if restore == "cancel" {
                            s.end_undo_group(true);
                        } else {
                            s.execute(restore, &json!({})).unwrap();
                        }
                        assert_eq!(s.paint.fill, target.fill, "the restore puts back the target fill");
                        assert_eq!(s.paint.stroke, target.stroke, "the restore puts back the target stroke");
                        s.execute("document.activate", &json!({"index": 1})).unwrap();
                        let selected = if command == "gradient.selectStop" { s.selected_stop() } else { s.selected_gradient_midpoint() };
                        assert_eq!(selected, unchanged.then_some(0), "{restore}, {tool:?}, stroke: {stroke}, {command}");
                    }
                }
            }
        }
    }
}

/// Canceling groups in several documents keeps another document's default mark when the final paint matches the paint before cancellation.
#[test]
fn canceling_multiple_groups_compares_default_marks_with_the_final_paints() {
    for command in ["gradient.selectStop", "gradient.selectMidpoint"] {
        let mut s = session();
        s.execute("paint.setFill", &json!({"gradient": {"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}})).unwrap();
        let intermediate = s.paint.clone();
        s.begin_undo_group();
        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        s.execute("paint.setFill", &json!({"gradient": {"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}})).unwrap();
        let restored = s.paint.clone();
        assert_ne!(intermediate.fill, restored.fill, "the groups restore different default fills");
        s.begin_undo_group();
        s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        s.paint = restored.clone();
        s.execute(command, &json!({"index": 0})).unwrap();
        s.end_undo_group(true);
        assert_eq!(s.paint.fill, restored.fill, "the final default fill matches the one selected before cancellation");
        let selected = if command == "gradient.selectStop" { s.selected_stop() } else { s.selected_gradient_midpoint() };
        assert_eq!(selected, Some(0), "{command} survives the intermediate paint restored by the first group");
    }
}

/// Canceling groups restores a saved art stop even when a later document has a stop selected after its group edit.
#[test]
fn canceling_multiple_groups_restores_an_art_stop_before_clearing_another_documents_stop() {
    let (mut s, a) = annotated_four_stops(1);
    let selected = selected_stop(&s, a);
    assert!(selected.is_some());
    s.begin_undo_group();
    s.execute("paint.editGradient", &json!({"angle": 45})).unwrap();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let b = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": null})).unwrap();
    let b_before = fill_gradient(&s, b);
    s.begin_undo_group();
    s.execute("paint.editGradient", &json!({"angle": 90})).unwrap();
    assert_ne!(fill_gradient(&s, b), b_before, "B's group records an edit");
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    assert!(selected_stop(&s, b).is_some());
    s.end_undo_group(true);
    assert_eq!(fill_gradient(&s, b), b_before, "the cancel puts B's gradient back");
    assert_eq!(s.selected_stop(), None, "B has no saved stop to restore");
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(selected_stop(&s, a), selected, "A's saved stop is restored after both groups are canceled");
}

/// Canceling an art-only group in another document keeps the default stop restored by the first canceled group.
#[test]
fn canceling_multiple_groups_keeps_a_restored_default_stop() {
    let mut s = session();
    s.execute("paint.setFill", &json!({"gradient": {"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    let fill = s.paint.fill.clone();
    s.begin_undo_group();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert_ne!(s.paint.fill, fill, "the first group changes the default fill");
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.execute("gradient.selectStop", &json!({"index": null})).unwrap();
    let opacity = node(&s, id).opacity;
    s.begin_undo_group();
    s.execute("object.setProps", &json!({"ids": [id.0], "opacity": 50})).unwrap();
    assert_ne!(s.paint.fill, fill, "canceling restores a different default fill");
    s.end_undo_group(true);
    assert_eq!(node(&s, id).opacity, opacity, "the second group's art edit is canceled");
    assert_eq!(s.paint.fill, fill, "the first group's default fill is restored");
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(s.selected_stop(), Some(1), "the second group's restore keeps the first document's restored stop");
}

/// Canceling a color-mode group and an art-only group keeps a default midpoint selected after the art-only group began.
#[test]
fn canceling_an_art_only_group_keeps_its_current_default_midpoint() {
    let mut s = session();
    s.execute("paint.setFill", &json!({"gradient": {"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}})).unwrap();
    let restored = s.paint.clone();
    s.begin_undo_group();
    s.execute("file.documentColorMode", &json!({"mode": "cmyk"})).unwrap();
    assert_ne!(s.paint.fill, restored.fill, "the first group changes default paints");
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
    s.paint = restored.clone();
    s.execute("gradient.selectMidpoint", &json!({"index": null})).unwrap();
    let opacity = node(&s, id).opacity;
    s.begin_undo_group();
    s.execute("object.setProps", &json!({"ids": [id.0], "opacity": 50})).unwrap();
    s.execute("gradient.selectMidpoint", &json!({"index": 0})).unwrap();
    assert_eq!(s.selected_gradient_midpoint(), Some(0));
    assert_eq!(s.paint.fill, restored.fill, "the selected default fill matches the final restored fill");
    s.end_undo_group(true);
    assert_eq!(node(&s, id).opacity, opacity, "the art-only edit is canceled");
    assert_eq!(s.paint.fill, restored.fill);
    assert_eq!(s.selected_gradient_midpoint(), Some(0), "the art-only group keeps the current default midpoint");
}

#[test]
fn contour_drawing_default_allows_freeform_mode_edits() {
    let mut s = session();
    let id = rect(&mut s, 60.0, 60.0, 90.0, 90.0);
    s.execute("paint.editGradient", &json!({"kind": "freeform", "mode": "points"})).unwrap();
    s.execute("paint.setFill", &json!({"defaultsOnly": true, "gradient": {"kind": "contour"}})).unwrap();
    let default = s.paint.fill.clone();
    s.execute("paint.editGradient", &json!({"id": id.0, "mode": "lines"})).unwrap();
    let edited = fill_gradient(&s, id);
    assert_eq!(vectorcraft_tools::params::gradient_params(&edited)["freeform"]["mode"], "lines");
    assert!(s.execute("paint.editGradient", &json!({"id": id.0, "mode": "invalid"})).is_err());
    assert_eq!(fill_gradient(&s, id), edited);
    assert_eq!(s.paint.fill, default);
}

#[test]
fn contour_paint_refuses_selection_spanning_for_fill_and_stroke() {
    let mut s = session();
    let a = rect(&mut s, 60.0, 60.0, 90.0, 90.0);
    let b = rect(&mut s, 260.0, 60.0, 90.0, 90.0);
    for command in ["paint.setFill", "paint.setStroke"] {
        let mut params = json!({"ids": [a.0, b.0], "gradient": {"kind": "contour"}, "span": "selection"});
        let before = node(&s, a).appearance.clone();
        let e = s.execute(command, &params).unwrap_err();
        assert!(e.to_string().contains("span"), "{e}");
        assert_eq!(node(&s, a).appearance, before);
        params["span"] = json!("object");
        s.execute(command, &params).unwrap();
        params["span"] = json!("selection");
        params["gradient"]["kind"] = json!("linear");
        s.execute(command, &params).unwrap();
    }
}

#[test]
fn contour_character_stroke_bounds_follow_anisotropic_text_scaling() {
    use craft_geom::Affine;
    use vectorcraft_color::{ContourDirection, ContourGradient};
    use vectorcraft_doc::{CharStyle, StrokeAlign, TextObject};

    let g = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
    let contour = Some(ContourGradient { direction: ContourDirection::Outward, distance: 20.0, ..Default::default() });
    let paint = GradientPaint { contour, ..GradientPaint::new(g) };
    let style = CharStyle { stroke: Paint::Gradient(Box::new(paint)), stroke_width: 2.0, stroke_align: StrokeAlign::Inside, ..Default::default() };
    let mut text = TextObject::point(Point::ORIGIN, "A", style);
    let initial = text.char_stroke_outset();
    text.transform(Affine::scale_non_uniform(4.0, 1.0));
    assert!(text.char_stroke_outset() >= 4.0 * initial, "the bounds include the longer axis of the stroke contour");
    text.runs[0].style.stroke = Paint::solid(Color::BLACK);
    assert_eq!(text.char_stroke_outset(), 0.0, "an ordinary inside stroke has no outset");
}
