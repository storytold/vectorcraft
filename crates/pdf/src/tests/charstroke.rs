//! Strokes on type in PDF: the characters' and the object's strokes keep their join and dashes, and
//! outlined strokes of tiny type keep their shape when the type is enlarged.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Dash, Document, LineJoin, Node, NodeKind, PatternDef, StrokeLayer, TextObject};
use vectorcraft_testkit::raster::{assert_similar, render_artboard};

use crate::*;

/// The strokes of a PDF of `d` read back.
fn strokes_back(d: &Document) -> Vec<StrokeLayer> {
    let back = import(&export(d, &PdfOptions::default()).unwrap()).unwrap();
    let mut out = vec![];
    back.walk(|n| out.extend(n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.clone()) } else { None })));
    out
}

#[test]
fn character_and_object_strokes_on_type_keep_join_and_dashes() {
    let dash = Some(Dash { pattern: vec![3.0, 2.0], ..Default::default() });
    let style = CharStyle {
        size: 40.0,
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 2.0,
        stroke_join: LineJoin::Round,
        stroke_dash: dash.clone(),
        ..Default::default()
    };
    let mut d = Document::new(200.0, 100.0);
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "Type", style))));
    let mut own = StrokeLayer::new(Paint::solid(Color::rgb8(255, 0, 0)), 1.0);
    own.join = LineJoin::Bevel;
    own.dash = Some(Dash { pattern: vec![5.0, 5.0], ..Default::default() });
    n.appearance.items.push(AppearanceItem::Stroke(own));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let strokes = strokes_back(&d);
    let pattern = |s: &StrokeLayer| s.dash.as_ref().map(|d| d.pattern.iter().map(|v| (v * 100.0).round() / 100.0).collect::<Vec<_>>());
    assert!(strokes.iter().any(|s| s.join == LineJoin::Round && pattern(s) == Some(vec![3.0, 2.0])), "character stroke: {strokes:?}");
    assert!(strokes.iter().any(|s| s.join == LineJoin::Bevel && pattern(s) == Some(vec![5.0, 5.0])), "object stroke: {strokes:?}");
}

/// An O set at `size` and stretched to 84 by 42, stroked with dots of a pattern (moved by `dots_at`
/// in the pattern's units) or, without it, with dashes fitted to corners. It looks the same at every
/// size.
fn stretched_o(size: f64, dots_at: Option<Affine>) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let dot = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 3.0, 3.0)), black);
    let mut dots = PatternDef::new("Dots", vec![Arc::new(dot)]);
    dots.tile = Rect::new(0.0, 0.0, 6.0, 6.0);
    d.patterns.push(dots);
    let pattern = |at| Paint::Pattern { pattern: "Dots".into(), xf: Affine::scale(size / 14.0) * at };
    let stroke = dots_at.map_or(Paint::solid(Color::BLACK), pattern);
    let dash = Dash { pattern: vec![0.3 * size, 0.4 * size], offset: 0.0, align_corners: true };
    let stroke_dash = dots_at.is_none().then_some(dash);
    let style = CharStyle { size, fill: Paint::None, stroke, stroke_width: 0.15 * size, stroke_dash, ..Default::default() };
    let mut text = TextObject::point(Point::new(40.0, 120.0), "O", style);
    text.xf *= Affine::scale_non_uniform(84.0 / size, 42.0 / size);
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, text).unwrap();
    d
}

#[test]
fn tiny_stretched_type_keeps_its_outlined_strokes() {
    for dots_at in [None, Some(Affine::IDENTITY)] {
        let back = import(&export(&stretched_o(0.014, dots_at), &PdfOptions::default()).unwrap()).unwrap();
        let canvas = render_artboard(&stretched_o(14.0, dots_at));
        assert!(canvas.ink() > 200, "the stroke shows on the canvas");
        assert_similar(&canvas, &render_artboard(&back), 24.0, 0.003);
    }
}

/// A pattern far from the origin of tiny type is written as a tiling pattern, though the placement
/// would pass the PDF number limits at the size the type is shown at.
#[test]
fn tiny_stretched_type_keeps_a_far_tiling_pattern_on_its_stroke() {
    // A whole number of 6-unit tiles away: 6e5 pt in text space, 3.6e9 pt enlarged 6000 times.
    let far = Some(Affine::translate((6e8, 0.0)));
    let report = export_with_report(&stretched_o(0.014, far), &PdfOptions::default()).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("written as their tiles")), "{:?}", report.warnings);
    let canvas = render_artboard(&stretched_o(14.0, Some(Affine::IDENTITY)));
    assert_similar(&canvas, &render_artboard(&import(&report.bytes).unwrap()), 24.0, 0.003);
}

/// A pattern whose tile is past the PDF number limits is written as its tiles, and the stroke they
/// fill keeps its shape too.
#[test]
fn tiny_stretched_type_keeps_a_pattern_stroke_written_as_tiles() {
    // The same dots from a tile 6e9 units wide, which no whole period brings within the limits.
    let unit = 1e9_f64;
    let mut d = stretched_o(0.014, Some(Affine::scale(unit.recip())));
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let dot = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 3.0 * unit, 3.0 * unit)), black);
    let dots = &mut d.patterns[0];
    (dots.art, dots.tile) = (vec![Arc::new(dot)], Rect::new(0.0, 0.0, 6.0 * unit, 6.0 * unit));
    let report = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("written as their tiles")), "{:?}", report.warnings);
    let canvas = render_artboard(&stretched_o(14.0, Some(Affine::IDENTITY)));
    assert!(canvas.ink() > 200, "the stroke shows on the canvas");
    assert_similar(&canvas, &render_artboard(&import(&report.bytes).unwrap()), 24.0, 0.003);
}

/// Type left of the page whose character stroke's miter spike reaches onto it is written, alone
/// and in a group, a knockout group, a symbol and an inline graphic of other type. Without the
/// stroke, the type is left out.
#[test]
fn type_whose_miter_spike_reaches_the_page_is_written() {
    use vectorcraft_doc::{InlineArt, Knockout, Symbol, TextRun};

    for mitered in [true, false] {
        let stroke = if mitered { Paint::solid(Color::BLACK) } else { Paint::None };
        let style = CharStyle { stroke, stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
        // The wedge's tip is at x = -15 and the spike's point at about x = 13.
        let t = vectorcraft_text::test_fonts::wedge_type(Point::new(-85.0, 60.0), style).unwrap();
        for what in ["type", "group", "knockout group", "symbol", "inline graphic"] {
            let mut d = Document::new(200.0, 100.0);
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t.clone())));
            let n = match what {
                "type" => text,
                "symbol" => {
                    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
                    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: craft_geom::Affine::IDENTITY })
                }
                "inline graphic" => {
                    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
                    // At its natural size the art's box, stroke weight included, starts at the type's origin.
                    let art = d.inline_art_bounds("Wedge").unwrap();
                    let mut host = TextObject::point(Point::new(art.x0, 60.0), "", CharStyle::default());
                    host.runs = vec![TextRun::inline(InlineArt::new("Wedge"), CharStyle { size: art.height(), ..Default::default() })];
                    assert!(d.resolve_text_inline(&mut host));
                    host.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &host).bounds);
                    Node::new(d.alloc_id(), NodeKind::Text(Box::new(host)))
                }
                _ => {
                    let mut g = Node::group(d.alloc_id(), vec![Arc::new(text)]);
                    g.knockout = if what == "group" { g.knockout } else { Knockout::On };
                    g
                }
            };
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
            let mut written = 0;
            back.walk(|n| written += usize::from(!n.is_container()));
            assert_eq!(written > 0, mitered, "{what}: {written} objects");
        }
    }
}
