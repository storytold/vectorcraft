//! Pathfinder effects on type and on other single objects: the canvas, SVG and PDF files, Expand
//! Appearance and Create Outlines show the same art.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, EnvelopeKind, ImageBlob, ImageObject, Node, NodeId, NodeKind, TextRun};
use vectorcraft_render::{RenderOptions, Renderer};
use vectorcraft_text::test_fonts::wedge_type;

use crate::*;

const BLUE: [u8; 3] = [0, 0, 255];
const RED: [u8; 3] = [255, 0, 0];
const WHITE: [u8; 3] = [255; 3];

/// The page of `doc`, 160 pt wide and high, on white at 2 pixels a point.
fn page(doc: &Document) -> Vec<[u8; 3]> {
    let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
    let image = Renderer::new().render(doc, 320, 320, Affine::scale(2.0), &opts);
    image.pixels.as_chunks::<4>().0.iter().map(|&[r, g, b, _]| [r, g, b]).collect()
}

/// The color of `page` at `(x, y)` in points.
fn at(page: &[[u8; 3]], x: usize, y: usize) -> [u8; 3] {
    page[y * 2 * 320 + x * 2]
}

/// How many pixels differ clearly between two pages.
fn differing(a: &[[u8; 3]], b: &[[u8; 3]]) -> usize {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 96)).count()
}

/// A session with `node` alone on the page, selected. Its id is `NodeId(900)`.
fn session_with(node: Node) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 160, "height": 160})).unwrap();
    s.edit("Art", |d, _| {
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, node).unwrap();
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [900]})).unwrap();
    s
}

/// The pages that the document of `s` gives when written as SVG and as PDF, read back.
fn exported(s: &Session) -> [(&'static str, Vec<[u8; 3]>); 2] {
    let doc = &s.doc().unwrap().doc;
    let svg = vectorcraft_svg::export(doc, &vectorcraft_svg::ExportOptions::default());
    let pdf = vectorcraft_pdf::export(doc, &vectorcraft_pdf::PdfOptions::default()).unwrap();
    [("SVG", page(&vectorcraft_svg::import(&svg).unwrap())), ("PDF", page(&vectorcraft_pdf::import(&pdf).unwrap()))]
}

/// Type with a blue wedge from (10, 100) to its tip at (80, 90) and a red one over it, 20 pt to the
/// right, with the visible `effect`.
fn wedges(effect: &str) -> Node {
    let style = CharStyle { fill: Paint::solid(Color::rgb(0.0, 0.0, 1.0)), tracking: -500.0, ..CharStyle::default() };
    let mut t = wedge_type(Point::new(10.0, 100.0), style).expect("the test font builds");
    let front = CharStyle { fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), ..t.runs[0].style.clone() };
    t.runs.push(TextRun::new("V", front));
    t.cached_bounds = None;
    let mut n = Node::new(NodeId(900), NodeKind::Text(Box::new(t)));
    n.appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
    n
}

/// The canvas combines the letters: the left end of the blue wedge, the area both cover and the tip of
/// the red one have the colors that the operation gives them. SVG and PDF files, Expand Appearance and
/// Create Outlines show the same page, and undoing the command brings the type back.
#[test]
fn a_pathfinder_effect_on_type_draws_the_same_everywhere() {
    for (effect, want) in [
        ("pathfinder.add", [RED, RED, RED]),
        ("pathfinder.exclude", [RED, WHITE, RED]),
        ("pathfinder.subtract", [BLUE, WHITE, WHITE]),
        ("pathfinder.intersect", [WHITE, RED, WHITE]),
    ] {
        let s = session_with(wedges(effect));
        let canvas = page(&s.doc().unwrap().doc);
        assert_eq!([at(&canvas, 20, 90), at(&canvas, 40, 90), at(&canvas, 86, 90)], want, "{effect}");
        for (what, file) in exported(&s) {
            let differ = differing(&canvas, &file);
            assert!(differ < 30, "{effect}, {what}: {differ} pixels");
        }
        for command in ["effect.expandAppearance", "type.createOutlines"] {
            let mut s = session_with(wedges(effect));
            s.execute(command, &json!({})).unwrap();
            let doc = &s.doc().unwrap().doc;
            let (mut type_objects, mut effects) = (0, 0);
            for layer in &doc.layers {
                layer.walk(&mut |n| {
                    type_objects += usize::from(matches!(n.kind, NodeKind::Text(_)));
                    effects += n.appearance.effects.len();
                });
            }
            assert_eq!((type_objects, effects), (0, 0), "{effect}, {command}");
            let differ = differing(&canvas, &page(doc));
            assert!(differ < 30, "{effect}, {command}: {differ} pixels");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(differing(&canvas, &page(&s.doc().unwrap().doc)), 0, "{effect}, {command} undone");
        }
    }
}

/// Vector Bevel on type with Add shades the one shape that the letters leave, with either effect listed
/// first: the page is red where the blue wedge and the edge of the red one were, and files, Expand
/// Appearance and Create Outlines show the same page. The outlines keep the bevel as their live effect.
#[test]
fn a_vector_bevel_on_combined_type_draws_the_same_everywhere() {
    let beveled = |first: bool| {
        let mut n = wedges("pathfinder.add");
        let at = if first { 0 } else { 1 };
        n.appearance.effects.insert(at, Effect { id: "stylize.vectorBevel".into(), params: json!({"size": 2}), visible: true });
        n
    };
    for first in [true, false] {
        let s = session_with(beveled(first));
        let canvas = page(&s.doc().unwrap().doc);
        assert_eq!([at(&canvas, 20, 90), at(&canvas, 31, 90), at(&canvas, 60, 90)], [RED; 3], "bevel first: {first}");
        for (what, file) in exported(&s) {
            let differ = differing(&canvas, &file);
            assert!(differ < 100, "bevel first: {first}, {what}: {differ} pixels");
        }
        for (command, effects_left) in [("effect.expandAppearance", 0), ("type.createOutlines", 1)] {
            let mut s = session_with(beveled(first));
            s.execute(command, &json!({})).unwrap();
            let doc = &s.doc().unwrap().doc;
            let (mut type_objects, mut effects) = (0, 0);
            for layer in &doc.layers {
                layer.walk(&mut |n| {
                    type_objects += usize::from(matches!(n.kind, NodeKind::Text(_)));
                    effects += n.appearance.effects.len();
                });
            }
            assert_eq!((type_objects, effects), (0, effects_left), "bevel first: {first}, {command}");
            let differ = differing(&canvas, &page(doc));
            assert!(differ < 100, "bevel first: {first}, {command}: {differ} pixels");
        }
    }
}

/// The Pathfinder panel takes type as the shapes its effect leaves: Intersect with a square around it
/// gives the area that both wedges cover, 2500 / 7 square points, and letters that the effect removed
/// do not come back.
#[test]
fn the_pathfinder_panel_takes_the_combined_letters_of_type() {
    let with_square = |tracking: f64| {
        let mut n = wedges("pathfinder.intersect");
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.runs[0].style.tracking = tracking;
        let mut s = session_with(n);
        let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 160, "height": 160})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [900, square]})).unwrap();
        s
    };
    let mut s = with_square(-500.0);
    let made = s.execute("object.pathfinder.intersect", &json!({})).unwrap();
    let id = NodeId(made["ids"][0].as_u64().unwrap());
    let result = s.doc().unwrap().doc.node(id).cloned().unwrap();
    let b = result.geometric_bounds().unwrap();
    let edges = [b.x0 - 30.0, b.x1 - 80.0, b.height() - 100.0 / 7.0];
    assert!(edges.iter().all(|e| e.abs() < 0.05), "{b:?}");

    // The wedges are apart, so the live Intersect leaves nothing of them.
    let mut s = with_square(500.0);
    let before = s.doc().unwrap().doc.clone();
    s.execute("object.pathfinder.intersect", &json!({})).unwrap_err();
    assert!(*s.doc().unwrap().doc == *before, "the art stays as it is");
}

#[test]
fn the_pathfinder_panel_keeps_the_paint_of_the_combined_letters() {
    let mut s = session_with(wedges("pathfinder.add"));
    s.edit("Square behind type", |d, _| {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 160.0));
        d.insert(Some(d.default_layer().unwrap()), 0, Node::path(NodeId(901), square, Appearance::default_art())).unwrap();
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [901, 900]})).unwrap();
    s.execute("object.pathfinder.unite", &json!({})).unwrap();
    let canvas = page(&s.doc().unwrap().doc);
    assert_eq!([at(&canvas, 20, 90), at(&canvas, 40, 90), at(&canvas, 120, 120)], [RED; 3]);
}

/// Create Outlines returns an error and leaves the type as it is when more letters overlap than the
/// effect combines: 200 letters on one another overlap in 19,900 pairs.
#[test]
fn create_outlines_refuses_type_past_the_limits_of_its_pathfinder_effect() {
    let mut n = wedges("pathfinder.add");
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    t.runs.truncate(1);
    t.runs[0].text = "V".repeat(200);
    t.runs[0].style.tracking = -700.0;
    let mut s = session_with(n);
    let before = s.doc().unwrap().doc.clone();
    let steps = s.doc().unwrap().history.undo.len();
    let error = s.execute("type.createOutlines", &json!({})).unwrap_err().to_string();
    assert!(error.contains("too many or too complex for the Pathfinder effect"), "{error}");
    assert!(*s.doc().unwrap().doc == *before);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps, "no undo step");
}

/// A Pathfinder effect on a path, an image or an envelope draws nothing: the page is that of the object
/// without the effect on the canvas, in SVG and PDF files and after Expand Appearance.
#[test]
fn a_pathfinder_effect_on_a_path_an_image_or_an_envelope_changes_no_page() {
    let square = |id: u64, x: f64, color: Color, stroke: f64| {
        let look = Appearance::basic(Paint::solid(color), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), stroke);
        Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 40.0, x + 50.0, 90.0)), look)
    };
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(square(901, 30.0, blue, 6.0)), Arc::new(square(902, 60.0, Color::rgb(0.0, 1.0, 0.0), 6.0))],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        fidelity: 50.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(Affine::IDENTITY),
    };
    let image = ImageObject {
        key: "photo".into(),
        width: 2,
        height: 1,
        xf: Affine::translate((40.0, 40.0)) * Affine::scale_non_uniform(30.0, 60.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    for (what, object) in [
        ("a path", square(900, 40.0, blue, 10.0)),
        ("an envelope", Node::new(NodeId(900), envelope)),
        ("an image", Node::new(NodeId(900), NodeKind::Image(Box::new(image)))),
    ] {
        let session = |effect: Option<&str>| {
            let mut n = object.clone();
            n.appearance.effects.extend(effect.map(|id| Effect { id: id.into(), params: json!({}), visible: true }));
            let mut s = session_with(n);
            let photo = vectorcraft_trace::Raster::from_fn(2, 1, |x, _| if x == 0 { [0, 0, 255, 255] } else { [255, 0, 0, 255] }).encode_png();
            s.edit("Pixels", |d, _| {
                d.images.insert("photo".into(), ImageBlob::new("image/png", photo));
                Ok(())
            })
            .unwrap();
            s
        };
        let plain = session(None);
        let canvas = page(&plain.doc().unwrap().doc);
        assert!(canvas.iter().filter(|c| **c != WHITE).count() > 5000, "{what} is on the page");
        for effect in ["pathfinder.add", "pathfinder.exclude"] {
            let mut s = session(Some(effect));
            assert_eq!(differing(&canvas, &page(&s.doc().unwrap().doc)), 0, "{what}, {effect}");
            for ((file, with), (_, without)) in exported(&s).into_iter().zip(exported(&plain)) {
                assert_eq!(differing(&with, &without), 0, "{what}, {effect}, {file}");
            }
            s.execute("effect.expandAppearance", &json!({})).unwrap();
            let differ = differing(&canvas, &page(&s.doc().unwrap().doc));
            assert!(differ < 60, "{what}, {effect}, expanded: {differ} pixels");
        }
    }
}
