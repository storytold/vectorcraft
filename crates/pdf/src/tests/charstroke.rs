//! Strokes on type in PDF: the characters' and the object's strokes keep their join and dashes.

use craft_geom::Point;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, CharStyle, Dash, Document, LineJoin, Node, NodeKind, StrokeLayer, TextObject};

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

/// Type left of the page whose character stroke's miter spike reaches onto it is written, alone
/// and in a group, a knockout group, a symbol and an inline graphic of other type. Without the
/// stroke, the type is left out.
#[test]
fn type_whose_miter_spike_reaches_the_page_is_written() {
    use std::sync::Arc;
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
