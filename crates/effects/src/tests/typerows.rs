//! The boxes that the raster effects on type's own fills and strokes start from ([`TypeRows`]).

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, CharStyle, Document, FillLayer, LineCap, LineJoin, Node, NodeId, NodeKind, StrokeLayer, TextKind, TextObject};

use crate::*;

/// Area type of `text` with 8 pt character strokes in a 300 pt frame, laid out, and the box of its
/// letters.
fn framed(text: &str) -> (Node, Rect) {
    let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, ..Default::default() };
    let mut t = TextObject::point(Point::ZERO, text, style);
    t.xf = Affine::IDENTITY;
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 320.0, 320.0)) };
    let (layout, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), &t);
    t.cached_bounds = Some(layout.bounds);
    t.cached_ink = Some((layout.bounds, ink));
    (Node::new(NodeId(1), NodeKind::Text(Box::new(t))), layout.bounds)
}

/// A black stroke with round caps and joins, which reaches as far on every side.
fn round_stroke(width: f64) -> StrokeLayer {
    let mut s = StrokeLayer::new(Paint::solid(Color::BLACK), width);
    (s.cap, s.join) = (LineCap::Round, LineJoin::Round);
    s
}

#[test]
fn a_fill_and_a_stroke_of_type_are_measured_from_the_letters_and_a_brushed_stroke_by_the_art() {
    let doc = Document::new(400.0, 400.0);
    let symbols = doc.symbol_boxes();
    let art = Rect::new(0.0, 0.0, 340.0, 340.0);
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    for brush in [None, Some("Bar")] {
        let (mut n, letters) = framed("HI");
        let stroke = StrokeLayer { brush: brush.map(Into::into), ..round_stroke(6.0) };
        n.appearance.items = vec![fill.clone(), AppearanceItem::Stroke(stroke)];
        let rows = TypeRows::of(&symbols, &n).expect("the type is not reshaped");
        let painted: Vec<_> = n.appearance.items.iter().map(|i| rows.painted(i, art)).collect();
        let stroked = if brush.is_some() { art } else { letters.inflate(3.0, 3.0) };
        assert_eq!(painted, [Some(letters), Some(stroked)], "with the brush {brush:?}");
    }
}

/// The fills of type whose layout draws nothing give an effect nothing to start from.
#[test]
fn the_fills_of_blanks_have_no_box() {
    let doc = Document::new(400.0, 400.0);
    let symbols = doc.symbol_boxes();
    let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
    let boxes = ["I", "   "].map(|text| {
        let (mut n, _) = framed(text);
        n.appearance.items = vec![fill.clone()];
        TypeRows::of(&symbols, &n).and_then(|rows| rows.painted(&fill, Rect::ZERO)).is_some()
    });
    assert_eq!(boxes, [true, false], "a letter, blanks");
}
