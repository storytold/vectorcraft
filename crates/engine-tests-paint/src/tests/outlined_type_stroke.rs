//! The stroke of a letter whose contours overlap follows the outside of the letter on the canvas,
//! in outlined type and in the files that hold outlined type.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, Effect, FillLayer, LineCap, Node, NodeKind, StrokeLayer, TextObject};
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

/// How many type objects `d` holds.
fn types(d: &Document) -> usize {
    let mut types = 0;
    d.walk(|n| types += usize::from(matches!(n.kind, NodeKind::Text(_))));
    types
}

/// Give the selected object of `s` a Transform effect that moves it 20 pt to the right.
fn move_live(s: &mut Session) {
    let open = s.doc_mut().unwrap();
    let id = open.selection.objects[0];
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 20.0}), visible: true };
    Arc::make_mut(&mut open.doc).node_mut(id).unwrap().appearance.effects.push(moved);
}

/// Crossed type that a Transform effect moves fills as it does without the effect, in its new place.
#[test]
fn crossed_type_that_an_effect_moves_fills_as_on_the_canvas() {
    let _adding = adding_fonts();
    let (filled, open) = (83, 93);
    for stroke_of in [StrokeOf::Characters, StrokeOf::Object] {
        let moved = || {
            let mut s = crossed(stroke_of, 1.0);
            move_live(&mut s);
            s
        };
        let live = moved().doc().unwrap().doc.clone();
        assert_crossed(&live, filled, open, &format!("{stroke_of:?}, the canvas"));
        for (format, read) in files(&live) {
            assert_crossed(&read, filled, open, &format!("{stroke_of:?}, {format}"));
        }
        let mut s = moved();
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        assert_crossed(&s.doc().unwrap().doc, filled, open, &format!("{stroke_of:?}, expanded"));
    }
    let mut s = crossed(StrokeOf::Object, 1.0);
    move_live(&mut s);
    s.execute("type.createOutlines", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(types(d), 0);
    assert_crossed(d, filled, open, "outlined");
}

/// Put the selected type of `s` in a group with `items` and `effects` of its own, and select the group.
fn group_type(s: &mut Session, items: Vec<AppearanceItem>, effects: Vec<Effect>) {
    let open = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut open.doc);
    let group = d.alloc_id();
    let text = d.node_mut(open.selection.objects[0]).unwrap();
    let mut holder = Node::group(group, vec![Arc::new(text.clone())]);
    holder.appearance.items = items;
    holder.appearance.effects = effects;
    *text = holder;
    open.selection.objects = vec![group];
}

/// Crossed type in a group that a Transform effect moves fills as it does without the effect, in its
/// new place.
#[test]
fn crossed_type_in_a_moved_group_fills_as_on_the_canvas() {
    let _adding = adding_fonts();
    let (filled, open) = (83, 93);
    for stroke_of in [StrokeOf::Characters, StrokeOf::Object] {
        let moved = || {
            let mut s = crossed(stroke_of, 1.0);
            group_type(&mut s, vec![], vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 20.0}), visible: true }]);
            s
        };
        let live = moved().doc().unwrap().doc.clone();
        assert_crossed(&live, filled, open, &format!("{stroke_of:?}, the canvas"));
        for (format, read) in files(&live) {
            assert_crossed(&read, filled, open, &format!("{stroke_of:?}, {format}"));
        }
        let mut commands = vec!["effect.expandAppearance"];
        // Create Outlines makes a path for each letter of type whose characters are painted, and each
        // of those fills alone.
        if stroke_of == StrokeOf::Object {
            commands.push("type.createOutlines");
        }
        for command in commands {
            let mut s = moved();
            s.execute(command, &json!({})).unwrap();
            assert_crossed(&s.doc().unwrap().doc, filled, open, &format!("{stroke_of:?}, {command}"));
        }
    }
}

/// Crossed type with a stroke in a moved group that has a fill, a stroke or both of its own fills as it
/// does without the Transform effect.
#[test]
fn crossed_type_in_a_moved_group_with_own_paint_fills_as_on_the_canvas() {
    let _adding = adding_fonts();
    let own_fill = AppearanceItem::Fill(FillLayer::new(fill()));
    let own_stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 3.0));
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 20.0}), visible: true };
    for (what, items) in [("fill", vec![own_fill.clone()]), ("stroke", vec![own_stroke.clone()]), ("fill and stroke", vec![own_fill, own_stroke])] {
        for (effects, filled, open) in [(vec![], 63, 73), (vec![moved.clone()], 83, 93)] {
            let mut s = crossed(StrokeOf::Characters, 1.0);
            group_type(&mut s, items.clone(), effects);
            let live = s.doc().unwrap().doc.clone();
            assert_crossed(&live, filled, open, &format!("{what}, the canvas, {filled}"));
            if filled == 63 {
                continue;
            }
            for (format, read) in files(&live) {
                assert_crossed(&read, filled, open, &format!("{what}, {format}"));
            }
            s.execute("effect.expandAppearance", &json!({})).unwrap();
            assert_crossed(&s.doc().unwrap().doc, filled, open, &format!("{what}, expanded"));
        }
    }
}

/// Crossed type with a stroke in a group that has a fill and a stroke of its own fills as on the canvas when a
/// Transform effect moves a group around that one.
#[test]
fn crossed_type_in_a_painted_group_in_a_moved_group_fills_as_on_the_canvas() {
    let _adding = adding_fonts();
    let mut s = crossed(StrokeOf::Characters, 1.0);
    let own_stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 3.0);
    group_type(&mut s, vec![AppearanceItem::Fill(FillLayer::new(fill())), AppearanceItem::Stroke(own_stroke)], vec![]);
    assert_crossed(&s.doc().unwrap().doc, 63, 73, "the canvas, in place");
    group_type(&mut s, vec![], vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 20.0}), visible: true }]);
    let live = s.doc().unwrap().doc.clone();
    assert_crossed(&live, 83, 93, "the canvas, moved");
    for (format, read) in files(&live) {
        assert_crossed(&read, 83, 93, format);
    }
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    assert_crossed(&s.doc().unwrap().doc, 83, 93, "expanded");
}

/// The own stroke of a group goes around the outside of a letter in it: the end of the crossbar, which
/// lies in the left stem, shows the fill of the group.
#[test]
fn the_stroke_of_a_group_goes_around_the_outside_of_its_letters() {
    let _adding = adding_fonts();
    let stroked = |effects: Vec<Effect>| {
        let bare = CharStyle { stroke: Paint::None, ..style(StrokeOf::Characters) };
        let mut s = placed(vectorcraft_text::test_fonts::overlap_type(ORIGIN, "H", bare).unwrap(), StrokeOf::Characters, 1.0);
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 3.0);
        group_type(&mut s, vec![AppearanceItem::Fill(FillLayer::new(fill())), AppearanceItem::Stroke(stroke)], effects);
        s
    };
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 20.0}), visible: true };
    for (effects, inside, edge) in [(vec![], [60, 65], 49), (vec![moved], [80, 85], 69)] {
        let live = stroked(effects.clone()).doc().unwrap().doc.clone();
        assert_shows(&live, inside, edge, &format!("the canvas, {edge}"));
        for (format, read) in files(&live) {
            assert_shows(&read, inside, edge, &format!("{format}, {edge}"));
        }
        for command in ["effect.expandAppearance", "type.createOutlines"] {
            let mut s = stroked(effects.clone());
            s.execute(command, &json!({})).unwrap();
            assert_shows(&s.doc().unwrap().doc, inside, edge, &format!("{command}, {edge}"));
        }
    }
}

/// Stroked clipping type that a Transform effect moves shows the art where its fonts' contours fill
/// and hides it where they do not.
#[test]
fn crossed_clipping_type_that_an_effect_moves_clips_by_its_contours() {
    let _adding = adding_fonts();
    let mut stroked = style(StrokeOf::Characters);
    stroked.fill = Paint::None;
    let text = vectorcraft_text::test_fonts::crossed_type(ORIGIN, false, stroked).unwrap();
    let mut s = placed(text, StrokeOf::Characters, 1.0);
    move_live(&mut s);
    let open = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut open.doc);
    let (group, art) = (d.alloc_id(), d.alloc_id());
    let art = Node::path(art, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(fill(), Paint::None, 0.0));
    let text = d.node_mut(open.selection.objects[0]).unwrap();
    *text = Node::new(group, NodeKind::Group { children: vec![Arc::new(text.clone()), Arc::new(art)], clip: true });
    open.selection.objects = vec![group];
    let (filled, open) = (83, 93);
    let live = s.doc().unwrap().doc.clone();
    assert_crossed(&live, filled, open, "the canvas");
    for (format, read) in files(&live) {
        assert_crossed(&read, filled, open, format);
    }
    s.execute("type.createOutlines", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(types(d), 0);
    assert_crossed(d, filled, open, "outlined");
}

/// Make the selected type of `s` clip a rectangle that covers the page, with `wrap` around the type,
/// and select the clip group.
fn clip_page(s: &mut Session, wrap: impl FnOnce(&mut Document, Node) -> Node) {
    let open = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut open.doc);
    let (group, art) = (d.alloc_id(), d.alloc_id());
    let art = Node::path(art, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(fill(), Paint::None, 0.0));
    let text = open.selection.objects[0];
    let clip = d.node(text).unwrap().clone();
    let clip = wrap(d, clip);
    *d.node_mut(text).unwrap() = Node::new(group, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    open.selection.objects = vec![group];
}

/// Clipping type whose letters run against each other keeps the spots open that it leaves open live.
#[test]
fn outlined_clipping_type_stays_open_where_opposite_letters_cross() {
    let _adding = adding_fonts();
    let bare = || CharStyle { fill: Paint::None, stroke: Paint::None, ..style(StrokeOf::Characters) };
    let stroked = CharStyle { fill: Paint::None, ..style(StrokeOf::Characters) };
    for (what, two_fonts, style) in [("one font", false, bare()), ("two fonts", true, bare()), ("stroked", false, stroked)] {
        let text = vectorcraft_text::test_fonts::crossed_type(ORIGIN, two_fonts, style).unwrap();
        let mut s = placed(text, StrokeOf::Characters, 1.0);
        clip_page(&mut s, |_, text| text);
        assert_crossed(&s.doc().unwrap().doc, 63, 73, &format!("{what}, the canvas"));
        s.execute("type.createOutlines", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(types(d), 0, "{what}");
        assert_crossed(d, 63, 73, &format!("{what}, outlined"));
    }

    // In a group that clips by the overlap of its members and moves it.
    let text = vectorcraft_text::test_fonts::crossed_type(ORIGIN, false, bare()).unwrap();
    let mut s = placed(text, StrokeOf::Characters, 1.0);
    clip_page(&mut s, |d, text| {
        let page = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default());
        let mut overlap = Node::group(d.alloc_id(), vec![Arc::new(text), Arc::new(page)]);
        overlap.extras_mut().clip_intersect = true;
        overlap.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 20.0}), visible: true });
        overlap
    });
    assert_crossed(&s.doc().unwrap().doc, 83, 93, "an overlap group, the canvas");
    s.execute("type.createOutlines", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(types(d), 0);
    assert_crossed(d, 83, 93, "an overlap group, outlined");
}

/// Letters of one font that overlap run one way, so clipping type keeps a path for each.
#[test]
fn overlapping_letters_of_clipping_type_stay_a_path_each() {
    let _adding = adding_fonts();
    let tight = CharStyle { tracking: -600.0, fill: Paint::None, stroke: Paint::None, ..style(StrokeOf::Characters) };
    let text = vectorcraft_text::test_fonts::overlap_type(ORIGIN, "HH", tight).unwrap();
    let mut s = placed(text, StrokeOf::Characters, 1.0);
    clip_page(&mut s, |_, text| text);
    s.execute("type.createOutlines", &json!({})).unwrap();
    let mut letters = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if n.clips() {
            letters.extend(n.clipping_path().and_then(|clip| clip.children()).map(Vec::len));
        }
    });
    assert_eq!(letters, [2]);
}

/// A stroke at 0% opacity shows nothing, so the outlined fill keeps the contours of the font, unless an
/// Outline Stroke effect around the type takes the stroke's settings.
#[test]
fn outlined_type_with_a_clear_stroke_follows_it_only_for_outline_stroke() {
    let _adding = adding_fonts();
    for (id, want) in [("path.offsetPath", 3), ("path.outlineStroke", 1)] {
        let mut s = letter(StrokeOf::Object, 1.0);
        let open = s.doc_mut().unwrap();
        let d = Arc::make_mut(&mut open.doc);
        let group = d.alloc_id();
        let text = d.node_mut(open.selection.objects[0]).unwrap();
        for item in &mut text.appearance.items {
            if let AppearanceItem::Stroke(stroke) = item {
                stroke.opacity = 0.0;
            }
        }
        let mut around = Node::group(group, vec![Arc::new(text.clone())]);
        around.appearance.effects.push(Effect { id: id.into(), params: json!({}), visible: true });
        *text = around;
        open.selection.objects = vec![group];
        s.execute("type.createOutlines", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(types(d), 0, "{id}");
        let mut contours = vec![];
        d.walk(|n| {
            if n.appearance.fill().is_some_and(|row| row.paint == fill()) {
                contours.extend(n.stroke_path().map(|path| path.elements().iter().filter(|el| matches!(el, kurbo::PathEl::MoveTo(_))).count()));
            }
        });
        assert_eq!(contours, [want], "{id}");
    }
}

/// Outline Stroke on the group that forms the clipping path follows the moved letters' outer
/// edges at the type's stroke width, live and after Create Outlines.
#[test]
fn moved_crossed_type_clips_by_its_stroke_under_a_group_outline_stroke() {
    let _adding = adding_fonts();
    let stroked = CharStyle { stroke_width: 6.0, ..style(StrokeOf::Characters) };
    let text = vectorcraft_text::test_fonts::crossed_type(ORIGIN, false, stroked).unwrap();
    let mut s = placed(text, StrokeOf::Characters, 1.0);
    move_live(&mut s);
    let open = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut open.doc);
    let (group, mask, art) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let art = Node::path(art, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(fill(), Paint::None, 0.0));
    let text = d.node_mut(open.selection.objects[0]).unwrap();
    let mut mask = Node::group(mask, vec![Arc::new(text.clone())]);
    mask.appearance.effects.push(Effect { id: "path.outlineStroke".into(), params: json!({}), visible: true });
    *text = Node::new(group, NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
    open.selection.objects = vec![group];

    let check = |d: &Document, what: &str| {
        let image = render_artboard(d);
        // The right edge of the moved left stem is at x = 85.2 above the crossing bar.
        let [red, _, blue] = image.over_white(87, 80);
        assert!(red > 200 && blue < 150, "{what}: the full stroke width reveals the art at the moved stem");
        // The crossbar's end inside the stem and the stem's original position show the page.
        assert!(image.over_white(80, 108)[2] > 240, "{what}: the crossbar's end stays open");
        assert!(image.over_white(48, 80)[2] > 240, "{what}: the original position stays open");
    };
    check(&s.doc().unwrap().doc, "live");
    s.execute("type.createOutlines", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(types(d), 0);
    check(d, "outlined");
}

/// Type in a group that clips by the overlap of its members clips the same live and outlined, with
/// Outline Stroke on that group, on the clip group and on a group around it. The effect of the overlap
/// group follows the edges of the overlap, which has the contours of the fonts. The other two follow
/// the outside of the letters, unless the overlap group has effects of its own. Each shows the same
/// region as the clipping path of another clip group (`nested`).
#[test]
fn crossed_type_in_an_overlap_group_clips_the_same_under_each_outline_stroke() {
    /// Outline Stroke on the overlap group, the clip group and the group around it, whether the type is
    /// moved by 20 pt, and a pixel that shows the clipped art and one that does not.
    type Case = ([bool; 3], bool, (u32, u32), (u32, u32));

    let _adding = adding_fonts();
    // Before a move, the crossbar ends in the left stem at x = 60.4, and the stem ends at x = 65.2.
    let cases: [Case; 6] = [
        // The 4 pt stroke around the crossbar's end covers 78.4 to 82.4.
        ([true, false, false], true, (80, 108), (90, 108)),
        // A 1 pt stroke follows both sides of that stroke.
        ([true, true, false], true, (82, 108), (80, 108)),
        ([false, true, false], false, (65, 80), (60, 108)),
        ([false, true, false], true, (85, 80), (80, 108)),
        ([false, false, true], false, (65, 80), (60, 108)),
        ([false, false, true], true, (85, 80), (80, 108)),
    ];
    let orange = || Appearance::basic(fill(), fill(), 200.0);
    for ((on, moved, shown, open), nested) in cases.into_iter().flat_map(|case| [(case, false), (case, true)]) {
        let stroked = CharStyle { stroke_width: 6.0, ..style(StrokeOf::Characters) };
        let text = vectorcraft_text::test_fonts::crossed_type(ORIGIN, false, stroked).unwrap();
        let mut s = placed(text, StrokeOf::Characters, 1.0);
        if moved {
            move_live(&mut s);
        }
        let file = s.doc_mut().unwrap();
        let d = Arc::make_mut(&mut file.doc);
        let ids = [d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id()];
        let outline = |params| Effect { id: "path.outlineStroke".into(), params, visible: true };
        // The outline of the stroke of this line covers the page.
        let mut line = craft_geom::BezPath::new();
        line.move_to((0.0, 100.0));
        line.line_to((200.0, 100.0));
        let line = craft_geom::PathData::from_bezpath(&line);
        // An overlap group with the effect measures the other member before any stroke is outlined.
        let page = if on[0] { shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)) } else { line.clone() };
        let text = d.node_mut(file.selection.objects[0]).unwrap();
        let mut overlap = Node::group(ids[0], vec![Arc::new(text.clone()), Arc::new(Node::path(ids[1], page, orange()))]);
        overlap.extras_mut().clip_intersect = true;
        overlap.appearance.effects.extend(on[0].then(|| outline(json!({"width": 4.0}))));
        // Without an Outline Stroke effect on it, the art fills the page as a rectangle.
        let art = if on[1] || on[2] { line } else { shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)) };
        let art = Node::path(ids[2], art, orange());
        let mut clip = Node::new(ids[3], NodeKind::Group { children: vec![Arc::new(overlap), Arc::new(art)], clip: true });
        clip.appearance.effects.extend(on[1].then(|| outline(json!({}))));
        let mut around = Node::group(ids[4], vec![Arc::new(clip)]);
        around.appearance.effects.extend(on[2].then(|| outline(json!({}))));
        *text = around;
        file.selection.objects = vec![ids[4]];
        if nested {
            let page = Node::path(ids[5], shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), orange());
            *text = Node::new(ids[6], NodeKind::Group { children: vec![Arc::new(text.clone()), Arc::new(page)], clip: true });
            file.selection.objects = vec![ids[6]];
        }

        let check = |d: &Document, what: &str| {
            let image = render_artboard(d);
            let [red, _, blue] = image.over_white(shown.0, shown.1);
            assert!(red > 200 && blue < 150, "{on:?}, moved {moved}, nested {nested}, {what}: the art shows at {shown:?}: red {red}, blue {blue}");
            let blue = image.over_white(open.0, open.1)[2];
            assert!(blue > 200, "{on:?}, moved {moved}, nested {nested}, {what}: the page shows at {open:?}: blue {blue}");
        };
        check(&s.doc().unwrap().doc, "live");
        s.execute("type.createOutlines", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(types(d), 0);
        check(d, "outlined");
    }
}

/// Outline Stroke on a clip group uses a 1 pt stroke for its painted type's clipping region.
#[test]
fn moved_painted_type_clips_at_the_default_width_under_a_group_outline_stroke() {
    let _adding = adding_fonts();
    let stroked = CharStyle { fill: Paint::None, stroke_width: 6.0, ..style(StrokeOf::Characters) };
    let text = vectorcraft_text::test_fonts::crossed_type(ORIGIN, false, stroked).unwrap();
    let mut s = placed(text, StrokeOf::Characters, 1.0);
    move_live(&mut s);
    let open = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut open.doc);
    let (group, art) = (d.alloc_id(), d.alloc_id());
    let art = Node::path(art, shapes::rectangle(Rect::new(87.0, 70.0, 100.0, 95.0)), Appearance::basic(Paint::None, fill(), 8.0));
    let text = d.node_mut(open.selection.objects[0]).unwrap();
    // The black stroke paints over the clip. Its opacity lets the clipped orange stroke show through.
    text.opacity = 0.5;
    let mut holder = Node::new(group, NodeKind::Group { children: vec![Arc::new(text.clone()), Arc::new(art)], clip: true });
    holder.appearance.effects.push(Effect { id: "path.outlineStroke".into(), params: json!({}), visible: true });
    *text = holder;
    open.selection.objects = vec![group];

    let check = |d: &Document, what: &str| {
        let image = render_artboard(d);
        // The moved stem ends at x = 85.2. Its black stroke covers x = 87.5, but the clip ends at x = 85.7.
        let [red, _, blue] = image.over_white(87, 80);
        assert!(red < 220 && red.abs_diff(blue) < 5, "{what}: the black stroke covers the page at x = 87.5: red {red}, blue {blue}");
        // The clip crosses pixel 85, so some orange shows through the black stroke there.
        let [red, _, blue] = image.over_white(85, 80);
        assert!(red.saturating_sub(blue) > 20, "{what}: the clip reveals the orange stroke at x = 85.5: red {red}, blue {blue}");
    };
    check(&s.doc().unwrap().doc, "live");
    s.execute("type.createOutlines", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(types(d), 0);
    check(d, "outlined");
}

/// Outline Stroke on filled clipping type takes the outside of the letters for the fill's hidden stroke.
#[test]
fn outlined_clipping_type_keeps_the_outside_contour_for_its_hidden_stroke() {
    let _adding = adding_fonts();
    for stroke_of in [StrokeOf::Characters, StrokeOf::Object] {
        let mut stroked = style(stroke_of);
        if stroke_of == StrokeOf::Characters {
            stroked.stroke_width = 6.0;
        }
        let text = vectorcraft_text::test_fonts::overlap_type(ORIGIN, "H", stroked).unwrap();
        let mut s = placed(text, stroke_of, 1.0);
        let open = s.doc_mut().unwrap();
        let d = Arc::make_mut(&mut open.doc);
        let (group, art) = (d.alloc_id(), d.alloc_id());
        let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let art = Node::path(art, shapes::rectangle(Rect::new(160.0, 160.0, 180.0, 180.0)), white);
        let text = d.node_mut(open.selection.objects[0]).unwrap();
        text.appearance.effects.push(Effect { id: "path.outlineStroke".into(), params: json!({}), visible: true });
        let live_fill = vectorcraft_render::effects::outline_text_to_paint(&text.clip_paint().fill.unwrap()).unwrap();
        *text = Node::new(group, NodeKind::Group { children: vec![Arc::new(text.clone()), Arc::new(art)], clip: true });
        open.selection.objects = vec![group];

        // The mask excludes the crossbar end inside the stem, so compare the contours that feed the effect.
        let contours = |path: kurbo::BezPath| path.elements().iter().filter(|el| matches!(el, kurbo::PathEl::MoveTo(_))).count();
        let count = |n: &Node| {
            let filled = n.appearance.fill().is_some_and(|row| row.paint == fill());
            n.stroke_path().filter(|_| filled).map(contours)
        };
        let mut live = vec![];
        live_fill.walk(&mut |n| live.extend(count(n)));
        assert_eq!(live, [1], "{stroke_of:?}: the live fill follows the outside of the letter");

        s.execute("type.createOutlines", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(types(d), 0, "{stroke_of:?}");
        let mut outlined = vec![];
        d.walk(|n| outlined.extend(count(n)));
        assert_eq!(outlined, live, "{stroke_of:?}: the outlined fill follows the same contour as the live fill");
    }
}

/// A group's Warp measures the outlines of its members also with stroke bounds, so clipping type with an effect of its
/// own clips the same region live and outlined, whatever its stroke.
#[test]
fn offset_clipping_type_keeps_its_region_under_a_group_warp_with_stroke_bounds() {
    let _adding = adding_fonts();
    let mut images = vec![];
    for (stroke_width, measured) in [(0.0, true), (24.0, true), (24.0, false)] {
        let stroked = CharStyle { stroke_width, ..style(StrokeOf::Characters) };
        let text = vectorcraft_text::test_fonts::crossed_type(ORIGIN, false, stroked).unwrap();
        let mut s = placed(text, StrokeOf::Characters, 1.0);
        let open = s.doc_mut().unwrap();
        let d = Arc::make_mut(&mut open.doc);
        let (group, art) = (d.alloc_id(), d.alloc_id());
        let art = Node::path(art, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(fill(), Paint::None, 0.0));
        let text = d.node_mut(open.selection.objects[0]).unwrap();
        text.visible = false;
        text.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true });
        let mut holder = Node::new(group, NodeKind::Group { children: vec![Arc::new(text.clone()), Arc::new(art)], clip: true });
        let warp = json!({"bend": 50, "version": 1, "strokeBounds": measured});
        holder.appearance.effects.push(Effect { id: "warp.arc".into(), params: warp, visible: true });
        *text = holder;
        open.selection.objects = vec![group];
        images.push((format!("{stroke_width} pt, {measured}, live"), render_artboard(&s.doc().unwrap().doc)));
        s.execute("type.createOutlines", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(types(d), 0);
        images.push((format!("{stroke_width} pt, {measured}, outlined"), render_artboard(d)));
    }
    let pixels: Vec<(u32, u32)> = (0..200).step_by(2).flat_map(|y| (0..200).step_by(2).map(move |x| (x, y))).collect();
    let shown = |image: &vectorcraft_testkit::raster::Image| pixels.iter().filter(|(x, y)| image.over_white(*x, *y)[2] < 150).count();
    let (_, first) = &images[0];
    assert!(shown(first) > 300, "the clip shows the art");
    for (what, image) in &images[1..] {
        let off = pixels.iter().filter(|(x, y)| image.over_white(*x, *y)[2].abs_diff(first.over_white(*x, *y)[2]) > 40).count();
        assert_eq!(off, 0, "{what}: {} pixels shown, {} without a stroke", shown(image), shown(first));
    }
}

/// A round cap draws a dot on a contour of one point, in a letter with contours that overlap too,
/// on the canvas and in outlined type.
#[test]
fn a_round_cap_draws_the_dot_of_a_letter_whose_contours_overlap() {
    let _adding = adding_fonts();
    let round = CharStyle { stroke_width: 10.0, stroke_cap: LineCap::Round, ..style(StrokeOf::Characters) };
    let text = vectorcraft_text::test_fonts::overlap_type(ORIGIN, "j", round).unwrap();
    let mut s = placed(text, StrokeOf::Characters, 1.0);
    let assert_dot = |d: &Document, what: &str| {
        let image = render_artboard(d);
        let (dot, gap) = (image.over_white(57, 66)[0], image.over_white(57, 78)[0]);
        assert!(dot < 60, "{what}: no dot over the stem: {dot}");
        assert!(gap > 200, "{what}: the dot is apart from the stem: {gap}");
    };
    assert_dot(&s.doc().unwrap().doc, "the canvas");
    s.execute("type.createOutlines", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(types(d), 0);
    assert_dot(d, "outlined");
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
