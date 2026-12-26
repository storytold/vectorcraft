//! The stroke of a letter whose contours overlap follows the outside of the letter on the canvas,
//! in outlined type and in the files that hold outlined type.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, FillLayer, Node, NodeKind, StrokeLayer};
use vectorcraft_engine_test_support::adding_fonts;
use vectorcraft_testkit::raster::render_artboard;

use crate::*;

/// Where a type's stroke comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
enum StrokeOf {
    Characters,
    Object,
}

fn fill() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.8, 0.2))
}

/// A session with the selected letter H of [`vectorcraft_text::test_fonts::overlap_type`] over a
/// white page, 120 pt in size, `stretch` times as wide, with an orange fill and a black stroke 3 pt
/// wide.
fn letter(stroke_of: StrokeOf, stretch: f64) -> Session {
    let characters = stroke_of == StrokeOf::Characters;
    let style = CharStyle { size: 120.0, stroke_width: 3.0, ..CharStyle::default() };
    let style = if characters {
        CharStyle { fill: fill(), stroke: Paint::solid(Color::BLACK), ..style }
    } else {
        CharStyle { fill: Paint::None, ..style }
    };
    let mut text = vectorcraft_text::test_fonts::overlap_type(Point::new(40.0, 150.0), "H", style).unwrap();
    text.xf *= Affine::scale_non_uniform(stretch, 1.0);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    let page = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), white);
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    if !characters {
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 3.0);
        n.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(fill())), AppearanceItem::Stroke(stroke)];
    }
    let (id, layer) = (n.id, d.layers[0].id);
    d.insert(Some(layer), 0, page).unwrap();
    d.insert(Some(layer), 1, n).unwrap();
    s.doc_mut().unwrap().selection.objects = vec![id];
    s
}

/// `d` written with its type as outlines to SVG, PDF and EPS, and read back.
fn files(d: &Document) -> [(&'static str, Document); 3] {
    let svg = vectorcraft_svg::export(d, &vectorcraft_svg::ExportOptions { outline_text: true, ..Default::default() });
    let mut o = vectorcraft_pdf::PdfOptions::default();
    o.settings.advanced.outline_text = true;
    let pdf = vectorcraft_pdf::export(d, &o).unwrap();
    let region = d.artboards[0].rect;
    let preview = vectorcraft_eps::Preview::None;
    let o = vectorcraft_eps::EpsOptions { region, origin: Point::new(region.x0, region.y1), preview, ..Default::default() };
    let eps = vectorcraft_eps::export(d, &o, None, None).unwrap().bytes;
    [
        ("SVG", vectorcraft_svg::import(&svg).unwrap()),
        ("PDF", vectorcraft_pdf::import(&pdf).unwrap()),
        ("EPS", vectorcraft_eps::import(&eps).unwrap().document),
    ]
}

/// `d` written with its type as outlines to a legacy `.ai`, and read back.
fn legacy_ai(d: &Document) -> Document {
    let o = vectorcraft_eps::LegacyAiOptions { outline_text: true, ..Default::default() };
    let ai = vectorcraft_eps::export_legacy_ai(d, &o).unwrap().bytes;
    vectorcraft_eps::import_ai(&ai, true, false, Default::default()).unwrap().document
}

/// Fails unless `d` shows the fill at `inside` and the stroke at `edge`.
#[track_caller]
fn assert_shows(d: &Document, inside: [u32; 2], edge: u32, what: &str) {
    let image = render_artboard(d);
    for x in inside {
        // The fill is light orange, the page white and the stroke black.
        let [red, _, blue] = image.over_white(x, 108);
        assert!(red > 200 && blue < 150, "{what}: the letter shows its fill at {x}: red {red}, blue {blue}");
    }
    let red = image.over_white(edge, 108)[0];
    assert!(red < 60, "{what}: no stroke outside the letter at {edge}: {red}");
}

/// The pixels where the crossbar's end lies in the left stem and where the stem's side lies in the
/// crossbar show the fill, with the type live, outlined by each command and written to each format.
#[test]
fn outlined_type_is_stroked_around_the_outside_of_overlapping_contours() {
    let _adding = adding_fonts();
    for stroke_of in [StrokeOf::Characters, StrokeOf::Object] {
        // The end of the crossbar, the right side of the left stem and its left side, at the
        // height of the crossbar's middle.
        for (stretch, inside, edge) in [(1.0, [60, 65], 49), (1.2, [64, 70], 51)] {
            let what = |route: &str| format!("{stroke_of:?}, {stretch}, {route}");
            let live = letter(stroke_of, stretch).doc().unwrap().doc.clone();
            assert_shows(&live, inside, edge, &what("the canvas"));
            for (format, read) in files(&live) {
                assert_shows(&read, inside, edge, &what(format));
            }
            let mut commands = vec![("type.createOutlines", json!({})), ("object.flattenTransparency", json!({"textToOutlines": true}))];
            // Expand Appearance leaves type whose characters alone are painted as it is. The writer of
            // the legacy format takes type without fills and strokes of its own.
            if stroke_of == StrokeOf::Object {
                commands.push(("effect.expandAppearance", json!({})));
            } else {
                assert_shows(&legacy_ai(&live), inside, edge, &what("legacy .ai"));
            }
            for (command, params) in commands {
                let mut s = letter(stroke_of, stretch);
                s.execute(command, &params).unwrap();
                let d = &s.doc().unwrap().doc;
                let mut types = 0;
                d.walk(|n| types += usize::from(matches!(n.kind, NodeKind::Text(_))));
                assert_eq!(types, 0, "{}", what(command));
                assert_shows(d, inside, edge, &what(command));
            }
        }
    }
}
