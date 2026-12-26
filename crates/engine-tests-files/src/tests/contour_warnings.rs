//! What exports, print jobs and commands say about a contour gradient that a raster effect draws at a
//! lower resolution.

use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId};
use vectorcraft_render::effects::contour::ContourRaster;
use vectorcraft_render::with_contour_work_limit;

use crate::Session;

/// A 200 pt artboard and a square, from `x` across, that Rasterize turns into an image of a contour
/// gradient that runs to its middle.
fn add_square(d: &mut Document, x: f64) -> NodeId {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let contour = Some(ContourGradient { distance: 80.0, ..Default::default() });
    let paint = GradientPaint { contour, ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) };
    let square = shapes::rectangle(Rect::new(x, 20.0, x + 160.0, 180.0));
    let mut node = Node::path(d.alloc_id(), square, Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0));
    let params = json!({"useDocumentResolution": false, "resolution": 72});
    node.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, node).unwrap()
}

/// A session with such a square, and its id.
fn session(x: f64) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = s.edit("square", |d, _| Ok(add_square(d, x))).unwrap();
    (s, id)
}

/// How many of `warnings` say that a contour gradient has a lower resolution.
fn told<'a>(warnings: impl IntoIterator<Item = &'a str>) -> usize {
    warnings.into_iter().filter(|w| *w == ContourRaster::REDUCED_WARNING).count()
}

fn list<'a>(reply: &'a Value, key: &str) -> Vec<&'a str> {
    reply[key].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

/// Each file says once that the gradient in it has a lower resolution, but not when the art is off its
/// page or the gradient has the resolution asked for.
#[test]
fn files_say_that_the_contour_in_an_effects_image_has_a_lower_resolution() {
    let export = |x: f64, format: &str| {
        let mut d = Document::new(200.0, 200.0);
        add_square(&mut d, x);
        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&d, format, &json!({"artboard": 0})).unwrap();
        told(warnings.iter().map(String::as_str))
    };
    for format in ["png", "pdf", "svg", "eps", "emf"] {
        let limited = |x: f64| with_contour_work_limit(1 << 14, || export(x, format));
        assert_eq!([limited(20.0), limited(600.0)], [1, 0], "{format}: on the page, off it");
        assert_eq!(export(20.0, format), 0, "{format}: at the resolution asked for");
    }
}

/// So does a print job.
#[test]
fn a_print_job_says_that_the_contour_in_an_effects_image_has_a_lower_resolution() {
    let print = |x: f64, format: &str| {
        let (mut s, _) = session(x);
        let reply = s.execute("file.print", &json!({"settings": {}, "format": format})).unwrap();
        told(list(&reply, "warnings"))
    };
    for format in ["pdf", "postscript"] {
        let limited = |x: f64| with_contour_work_limit(1 << 14, || print(x, format));
        assert_eq!([limited(20.0), limited(600.0)], [1, 0], "{format}: on the page, off it");
        assert_eq!(print(20.0, format), 0, "{format}: at the resolution asked for");
    }
}

/// So do the commands that turn the art into images.
#[test]
fn commands_say_that_the_contour_they_rasterize_has_a_lower_resolution() {
    for (command, params) in [("object.rasterize", json!({"ppi": 72})), ("effect.expandAppearance", json!({}))] {
        let run = || {
            let (mut s, id) = session(20.0);
            let mut params = params.clone();
            params["ids"] = json!([id.0]);
            let reply = s.execute(command, &params).unwrap();
            told(list(&reply, "warningDetails"))
        };
        assert_eq!([with_contour_work_limit(1 << 14, run), run()], [1, 0], "{command}");
    }
}
