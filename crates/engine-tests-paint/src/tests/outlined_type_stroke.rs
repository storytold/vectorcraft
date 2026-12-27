//! The stroke of a letter whose contours overlap follows the outside of the letter on the canvas,
//! in outlined type and in the files that hold outlined type.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, Effect, FillLayer, Node, NodeKind, StrokeLayer, TextObject};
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

/// Where the type of the tests starts.
const ORIGIN: Point = Point::new(40.0, 150.0);

/// Characters of 120 pt, with the paint of [`placed`] when `stroke_of` is the characters.
fn style(stroke_of: StrokeOf) -> CharStyle {
    let style = CharStyle { size: 120.0, stroke_width: 3.0, ..CharStyle::default() };
    match stroke_of {
        StrokeOf::Characters => CharStyle { fill: fill(), stroke: Paint::solid(Color::BLACK), ..style },
        StrokeOf::Object => CharStyle { fill: Paint::None, ..style },
    }
}

/// A session with the selected letter H of [`vectorcraft_text::test_fonts::overlap_type`],
/// [`placed`].
fn letter(stroke_of: StrokeOf, stretch: f64) -> Session {
    placed(vectorcraft_text::test_fonts::overlap_type(ORIGIN, "H", style(stroke_of)).unwrap(), stroke_of, stretch)
}

/// A session with the selected type of [`vectorcraft_text::test_fonts::crossed_type`], [`placed`]:
/// in one font when its characters are painted, and in two under paint of the object's own.
fn crossed(stroke_of: StrokeOf, stretch: f64) -> Session {
    let text = vectorcraft_text::test_fonts::crossed_type(ORIGIN, stroke_of == StrokeOf::Object, style(stroke_of)).unwrap();
    placed(text, stroke_of, stretch)
}

/// A session with `text` selected over a white page, `stretch` times as wide, with an orange fill
/// and a black stroke 3 pt wide.
fn placed(mut text: TextObject, stroke_of: StrokeOf, stretch: f64) -> Session {
    text.xf *= Affine::scale_non_uniform(stretch, 1.0);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    let page = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), white);
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    if stroke_of == StrokeOf::Object {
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

/// Fails unless `d` shows the fill at `filled` and the white page at `open`.
#[track_caller]
fn assert_crossed(d: &Document, filled: u32, open: u32, what: &str) {
    let image = render_artboard(d);
    let [red, _, blue] = image.over_white(filled, 108);
    assert!(red > 200 && blue < 150, "{what}: two contours of the letter show the fill at {filled}: red {red}, blue {blue}");
    let blue = image.over_white(open, 108)[2];
    assert!(blue > 200, "{what}: one contour of the letter shows the page at {open}: blue {blue}");
}

/// A bar that runs against the letter crosses its left stem and its crossbar. On the canvas, a
/// nonzero fill of the two shows where both contours of the letter lie under the bar, and is open
/// where one does. Files and outlined type show the same.
#[test]
fn a_letter_crossed_by_one_that_runs_against_it_fills_as_on_the_canvas() {
    let _adding = adding_fonts();
    for stroke_of in [StrokeOf::Characters, StrokeOf::Object] {
        // The end of the crossbar in the stem, and the crossbar beside the stem.
        for (stretch, filled, open) in [(1.0, 63, 73), (1.2, 67, 80)] {
            let what = |route: &str| format!("{stroke_of:?}, {stretch}, {route}");
            let live = crossed(stroke_of, stretch).doc().unwrap().doc.clone();
            assert_crossed(&live, filled, open, &what("the canvas"));
            for (format, read) in files(&live) {
                assert_crossed(&read, filled, open, &what(format));
            }
            if stroke_of == StrokeOf::Characters {
                assert_crossed(&legacy_ai(&live), filled, open, &what("legacy .ai"));
                continue;
            }
            for (command, params) in [
                ("type.createOutlines", json!({})),
                ("object.flattenTransparency", json!({"textToOutlines": true})),
                ("effect.expandAppearance", json!({})),
            ] {
                let mut s = crossed(stroke_of, stretch);
                s.execute(command, &params).unwrap();
                assert_crossed(&s.doc().unwrap().doc, filled, open, &what(command));
            }
        }
    }
}

/// Unite gives the result the fill and the stroke of the front object, the type.
#[test]
fn uniting_a_page_with_crossed_type_keeps_the_fill_and_the_stroke() {
    let _adding = adding_fonts();
    for stroke_of in [StrokeOf::Characters, StrokeOf::Object] {
        let mut s = crossed(stroke_of, 1.0);
        let ids: Vec<_> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), 2, "the page and the type");
        s.doc_mut().unwrap().selection.objects = ids;
        s.execute("object.pathfinder.unite", &json!({})).unwrap();
        // The type lies in the page, whose left side the stroke follows.
        assert_shows(&s.doc().unwrap().doc, [20, 180], 0, &format!("{stroke_of:?}"));
    }
}

/// Type in a group with a Pathfinder effect shows its fill and its stroke, live and outlined: the
/// effect takes both from one shape.
#[test]
fn crossed_type_under_a_pathfinder_effect_keeps_its_fill_and_stroke() {
    let _adding = adding_fonts();
    for stroke_of in [StrokeOf::Characters, StrokeOf::Object] {
        let mut s = crossed(stroke_of, 1.0);
        let open = s.doc_mut().unwrap();
        let d = Arc::make_mut(&mut open.doc);
        let group = d.alloc_id();
        let text = d.node_mut(open.selection.objects[0]).unwrap();
        let mut holder = Node::group(group, vec![Arc::new(text.clone())]);
        holder.appearance.effects = vec![Effect { id: "pathfinder.add".into(), params: json!({}), visible: true }];
        *text = holder;
        open.selection.objects = vec![group];
        // The right stem of the letter, which the bar does not cross, and its right side.
        let (inside, edge) = ([105, 108], 114);
        assert_shows(&s.doc().unwrap().doc, inside, edge, &format!("{stroke_of:?}, live"));
        s.execute("type.createOutlines", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        let mut types = 0;
        d.walk(|n| types += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(types, 0, "{stroke_of:?}");
        assert_shows(d, inside, edge, &format!("{stroke_of:?}, outlined"));
    }
}
