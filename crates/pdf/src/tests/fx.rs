//! Effects in PDF export: raster effects are not written yet, so a fill's, a stroke's or the
//! object's own raster effect is reported; geometry effects are baked into what the file draws.

use std::sync::Arc;

use craft_geom::{Point, Rect, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, Effect, Node, NodeId, NodeKind, TextObject};

use crate::*;

fn warnings(item: Option<usize>) -> Vec<String> {
    let mut d = Document::new(100.0, 100.0);
    let mut n = Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 2.0),
    );
    n.appearance.effects_mut(item).unwrap().push(Effect { id: "stylize.outerGlow".into(), params: Default::default(), visible: true });
    n.id = d.alloc_id();
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, n).unwrap();
    export_with_report(&d, &PdfOptions::default()).unwrap().warnings
}

#[test]
fn raster_effects_warn_on_fills_strokes_and_objects() {
    for item in [None, Some(0), Some(1)] {
        assert!(warnings(item).iter().any(|w| w.starts_with("raster effects")), "{item:?}");
    }
}

/// A visible stack effect on a type path reports the same unsupported effect as a path object;
/// hiding that effect removes the warning.
#[test]
fn type_path_stack_effects_are_reported() {
    let mut d = Document::new(200.0, 120.0);
    let mut t = TextObject::point(Point::ZERO, "Area", CharStyle::default());
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 160.0, 100.0)) };
    let mut ap = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    ap.effects.push(Effect { id: "stylize.outerGlow".into(), params: Default::default(), visible: true });
    t.type_path_paint = Some(Box::new(ap));
    let id = d.alloc_id();
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let report = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("raster effects") && w.contains("path objects")), "{:?}", report.warnings);
    if let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind {
        t.type_path_paint.as_mut().unwrap().effects[0].visible = false;
    }
    let hidden = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert!(!hidden.warnings.iter().any(|w| w.contains("raster effects")), "{:?}", hidden.warnings);
}

/// A live effect or a compound shape in a pattern's tile or in an opacity mask is written, in a PDF
/// file and in a print job, as what it draws: as in the document that holds that art as plain paths.
#[test]
fn live_art_in_tiles_and_masks_is_written_as_it_draws() {
    use vectorcraft_testkit::fixtures::{live_art, masked, tiled};
    let printed = |d: &Document| {
        let opts = PrintOptions { created: Some(0), uncompressed: true, ..Default::default() };
        String::from_utf8_lossy(&print(d, &opts).unwrap().bytes).into_owned()
    };
    for (what, art) in live_art() {
        let mut scratch = Document::new(200.0, 200.0);
        scratch.raise_next_id(10_000);
        let drawn = Arc::new(vectorcraft_effects::bake_art(&mut scratch, &art).unwrap_or_else(|| panic!("{what} is live")));
        let (tiles, mask) = (tiled(art.clone()), masked(art));
        let mut plain_tiles = tiles.clone();
        plain_tiles.patterns[0].art = vec![drawn.clone()];
        let mut plain_mask = mask.clone();
        let square = mask.layers[0].children().unwrap()[0].id;
        plain_mask.node_mut(square).unwrap().extras_mut().mask.as_mut().unwrap().art = drawn;
        for (place, live, plain) in [("a tile", tiles, plain_tiles), ("a mask", mask, plain_mask)] {
            assert!(super::uncompressed(&live) == super::uncompressed(&plain), "{what} in {place}: the PDF file");
            assert!(printed(&live) == printed(&plain), "{what} in {place}: the print job");
        }
    }
}

/// The live effects in a brush's art are written, in a PDF file and in a print job, as what they draw in
/// each copy the brush makes: as in the document that holds those copies as objects.
#[test]
fn live_art_in_brushes_is_written_as_it_draws() {
    use vectorcraft_testkit::fixtures::{brushed, live_brush_art, path_lines};
    let printed = |d: &Document| {
        let opts = PrintOptions { created: Some(0), uncompressed: true, ..Default::default() };
        String::from_utf8_lossy(&print(d, &opts).unwrap().bytes).into_owned()
    };
    for (what, art) in live_brush_art() {
        for (kind, live, pieces) in brushed(&art) {
            let (file, want) = (super::uncompressed(&live), super::uncompressed(&pieces));
            assert!(!path_lines(&want).is_empty(), "{what} in a {kind} brush");
            assert_eq!(path_lines(&file), path_lines(&want), "{what} in a {kind} brush: the PDF file");
            assert_eq!(path_lines(&printed(&live)), path_lines(&printed(&pieces)), "{what} in a {kind} brush: the print job");
        }
    }
}

/// Brush art that reaches the page only by its live effects is written, though its path and the art
/// without them lie off the page. The page isn't blank, and a print job that ignores artboards has room
/// for that art.
#[test]
fn live_effects_bring_brush_art_onto_the_page() {
    use vectorcraft_testkit::fixtures::{brushed_from_off_the_page, path_lines};
    for (kind, live, pieces) in brushed_from_off_the_page() {
        let (file, want) = (super::uncompressed(&live), super::uncompressed(&pieces));
        assert!(!path_lines(&want).is_empty(), "{kind}");
        assert_eq!(path_lines(&file), path_lines(&want), "{kind}");
        let regions = |settings: serde_json::Value| crate::print::print_regions(&live, &serde_json::from_value(settings).unwrap()).unwrap();
        assert_eq!(regions(serde_json::json!({"skipBlank": true})).len(), 1, "{kind}");
        let [(None, all)] = regions(serde_json::json!({"artboards": "ignore"}))[..] else { panic!("{kind}: one page") };
        assert!(all.x1 > 0.0 && all.x0 < -120.0, "{kind}: {all:?}");
    }
}

/// Crop Marks on a type frame that nothing paints are written around the frame, behind type that clips
/// and behind type that does not. A hidden effect writes none.
#[test]
fn crop_marks_of_an_unpainted_type_frame_are_written() {
    use vectorcraft_doc::marks::{CROP_MARKS, MarkStyle, TrimMarks};

    let frame = Rect::new(60.0, 60.0, 140.0, 140.0);
    let marks = TrimMarks::of(MarkStyle::Roman);
    let ends = frame.inflate(marks.offset + marks.length, marks.offset + marks.length);
    for (clips, marked) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut d = Document::new(200.0, 200.0);
        let mut t = TextObject::point(Point::ZERO, "H", CharStyle { fill: Paint::None, ..CharStyle::default() });
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(frame) };
        let mut look = Appearance::basic(Paint::None, Paint::None, 0.0);
        look.effects.push(Effect { id: CROP_MARKS.into(), params: serde_json::json!({}), visible: marked });
        t.type_path_paint = Some(Box::new(look));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        if clips {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), look);
            n = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(n), Arc::new(art)], clip: true });
        }
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, n).unwrap();
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
        let mut strokes: Option<Rect> = None;
        for l in &back.layers {
            l.walk(&mut |n| {
                if n.appearance.painted_strokes().next().is_some() {
                    strokes = craft_geom::union_opt(strokes, n.geometric_bounds());
                }
            });
        }
        let what = format!("clips: {clips}, marks: {marked}: {strokes:?}");
        assert_eq!(strokes.is_some(), marked, "{what}");
        if let Some(b) = strokes {
            let past = [(b.x0, ends.x0), (b.y0, ends.y0), (b.x1, ends.x1), (b.y1, ends.y1)].map(|(a, b)| (a - b).abs());
            assert!(past.into_iter().fold(0.0, f64::max) < 0.1, "{what}, want {ends:?}");
        }
    }
}

/// What `n` paints, in paint order, with consecutive repeats dropped: 'b' for a blue fill, 'r' for a
/// red fill and 'g' for a green stroke, each with whether a clip group clips it. Clipping paths
/// themselves are left out.
fn painted_order(n: &Node, clipped: bool, out: &mut Vec<(char, bool)>) {
    let solid = |p: &Paint, r: f32, g: f32, b: f32| matches!(p, Paint::Solid { color, .. } if *color == Color::rgb(r, g, b));
    for i in &n.appearance.items {
        let mark = match i {
            AppearanceItem::Fill(f) if solid(&f.paint, 0.0, 0.0, 1.0) => 'b',
            AppearanceItem::Fill(f) if solid(&f.paint, 1.0, 0.0, 0.0) => 'r',
            AppearanceItem::Stroke(s) if s.width > 0.0 && solid(&s.paint, 0.0, 1.0, 0.0) => 'g',
            _ => continue,
        };
        if out.last() != Some(&(mark, clipped)) {
            out.push((mark, clipped));
        }
    }
    let clips = matches!(n.kind, NodeKind::Group { clip: true, .. });
    for c in n.children().into_iter().flatten().skip(usize::from(clips)) {
        painted_order(c, clipped || clips, out);
    }
}

#[test]
fn painted_clipping_type_exports_with_group_effect() {
    // Type filled blue and stroked green clips a red square in a group with an Offset Path effect:
    // the PDF paints the type's fill inside the clip behind the square, and its stroke over the
    // clipped art, outside the clip.
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    let style = CharStyle { size: 40.0, fill: blue, stroke: green, stroke_width: 2.0, ..Default::default() };
    let mut d = Document::new(200.0, 200.0);
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 60.0), "IIII", style))));
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), red);
    let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(text), Arc::new(square)], clip: true });
    let mut outer = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
    outer.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 1}), visible: true });
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, outer).unwrap();
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    let mut order = vec![];
    for l in &back.layers {
        painted_order(l, false, &mut order);
    }
    assert_eq!(order, [('b', true), ('r', true), ('g', false)]);
}
