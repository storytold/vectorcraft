//! The boxes of the point type in brush art. A document stores a brush's art without the laid-out
//! bounds of its type ([`vectorcraft_doc::TextObject::cached_bounds`]), and point type without them
//! has the box of an estimate, which is not where its characters draw. The copies of a scatter
//! brush are spaced, and the art of the other brushes is fitted, by the box of the art, so the type
//! is laid out first.

use std::borrow::Cow;
use std::sync::Arc;

use vectorcraft_doc::{Document, InlineBounds, Node, NodeKind, TextKind, TextObject};

use crate::Brush;

/// Whether the box of `t` is an estimate.
fn is_estimated(t: &TextObject) -> bool {
    matches!(t.kind, TextKind::Point) && t.cached_bounds.is_none()
}

/// Whether `n` holds type whose box is an estimate.
pub(crate) fn holds_estimate(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Text(t) => is_estimated(t),
        _ => n.children().into_iter().flatten().any(|c| holds_estimate(c)),
    }
}

/// Whether the size of the art of `brush` depends on the layout of type in it, and so on
/// [`vectorcraft_text::layout_inputs`].
pub fn is_sized_by_type(brush: &Brush) -> bool {
    brush.art().into_iter().any(holds_estimate)
}

/// Lay out the type of `n` whose box is an estimate, with its inline graphics at the size that `inlines`
/// gives them. Without `inlines`, a graphic of unknown size takes the square that a layout reserves for
/// one. Type that takes no room keeps the estimate.
fn measure(n: &mut Node, inlines: Option<&InlineBounds<'_>>) {
    if let NodeKind::Text(t) = &mut n.kind {
        if is_estimated(t) {
            let text: &TextObject = t;
            let resolved = inlines.map_or(Cow::Borrowed(text), |inlines| inlines.resolve(text));
            let bounds = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &resolved).bounds;
            t.cached_bounds = Some(bounds).filter(|b| b.is_finite() && b.width() > 0.0 && b.height() > 0.0);
        }
        return;
    }
    for c in n.children_mut().into_iter().flatten() {
        if holds_estimate(c) {
            measure(Arc::make_mut(c), inlines);
        }
    }
}

/// `art` with the type in it laid out, and with the inline graphics of the type as large as the symbols
/// of `doc` make them.
pub(crate) fn measured_art<'a>(doc: Option<&Document>, art: &'a Node) -> Cow<'a, Node> {
    if !holds_estimate(art) {
        return Cow::Borrowed(art);
    }
    let mut art = art.clone();
    measure(&mut art, doc.map(Document::inline_bounds).as_ref());
    Cow::Owned(art)
}

/// `brush` with the type in its art laid out, and with the inline graphics of the type as large as the
/// symbols of `doc` make them. The brush functions that take a document do this themselves.
pub fn with_laid_out_type<'a>(doc: &Document, brush: Cow<'a, Brush>) -> Cow<'a, Brush> {
    if !is_sized_by_type(&brush) {
        return brush;
    }
    let mut brush = brush.into_owned();
    let inlines = doc.inline_bounds();
    brush.art_mut().into_iter().for_each(|art| measure(art, Some(&inlines)));
    Cow::Owned(brush)
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, shapes};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::text::{InlineArt, TextRun};
    use vectorcraft_doc::{Appearance, CharStyle, NodeId, StrokeLayer, Symbol};

    use super::*;
    use crate::{BrushKind, Scatter};

    fn stroke() -> StrokeLayer {
        StrokeLayer::new(Paint::solid(vectorcraft_color::Color::BLACK), 1.0)
    }

    fn typed(text: &str) -> Node {
        let style = CharStyle { font_family: "Source Sans 3".into(), size: 60.0, ..Default::default() };
        Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, text, style))))
    }

    /// The scatter brush of `art` as a document stores it, read back.
    fn stored(art: Node) -> Brush {
        let mut doc = Document::new(100.0, 100.0);
        crate::store(
            &mut doc,
            &[Brush { name: "Words".into(), kind: BrushKind::Scatter(Scatter { art, spacing: (100.0, 100.0), ..Default::default() }) }],
        );
        crate::find(&doc, "Words").unwrap()
    }

    /// The copies of a scatter brush with type in it are as far apart as the type is wide, in a group
    /// too, and no copy starts past the end of the path.
    #[test]
    fn copies_of_type_are_spaced_by_its_laid_out_width() {
        // Narrow letters: an estimate takes the same width for every letter.
        let NodeKind::Text(t) = typed("iiii").kind else { panic!("type") };
        let width = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds.width();
        assert!(width < t.estimate_bounds().width() * 0.8, "{width}");
        for art in [typed("iiii"), Node::group(NodeId(2), vec![Arc::new(typed("iiii"))])] {
            let brush = stored(art);
            assert!(is_sized_by_type(&brush));
            let BrushKind::Scatter(scatter) = &brush.kind else { panic!("a scatter brush") };
            assert_eq!(crate::scatter_art_width(scatter), Some(width));
            let line = shapes::line(Point::ZERO, Point::new(width * 2.9, 0.0)).to_bezpath();
            let pieces = crate::stroke_pieces(&Document::new(100.0, 100.0), &brush, &line, &stroke());
            let centers: Vec<f64> = pieces.iter().map(|p| p.geometric_bounds().unwrap().center().x).collect();
            assert_eq!(centers.len(), 3, "{centers:?}");
            for (center, copy) in centers.iter().zip([0.5, 1.5, 2.5]) {
                assert!((center - width * copy).abs() < 1e-6, "{centers:?}");
            }
        }
    }

    /// An inline graphic in the type is as wide as its symbol makes it: one of a symbol three times as wide as
    /// high takes three times the square of an unknown one.
    #[test]
    fn copies_of_type_are_spaced_by_the_size_of_its_inline_graphics() {
        let mut art = typed("");
        let NodeKind::Text(t) = &mut art.kind else { panic!("type") };
        let style = CharStyle { font_family: "Source Sans 3".into(), size: 60.0, ..Default::default() };
        t.runs = vec![TextRun::inline(InlineArt::new("Bar"), style)];
        let brush = stored(art);
        let BrushKind::Scatter(scatter) = &brush.kind else { panic!("a scatter brush") };
        let mut doc = Document::new(100.0, 100.0);
        let square = crate::scatter_art_width_in(&doc, scatter).unwrap();
        let bar = shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 30.0, 10.0));
        let bar = Node::path(NodeId(3), bar, Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0));
        doc.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: Arc::new(bar) });
        let wide = crate::scatter_art_width_in(&doc, scatter).unwrap();
        assert!((wide - 3.0 * square).abs() < 1e-6, "{square}, {wide}");
        let line = shapes::line(Point::ZERO, Point::new(wide * 1.9, 0.0)).to_bezpath();
        assert_eq!(crate::stroke_pieces(&doc, &brush, &line, &stroke()).len(), 2);
    }

    /// Art that a limit leaves no room for is not laid out, and none of it is placed.
    #[test]
    fn type_past_the_room_for_pieces_places_no_copy() {
        let brush = stored(typed("iiii"));
        let line = shapes::line(Point::ZERO, Point::new(400.0, 0.0)).to_bezpath();
        let doc = Document::new(100.0, 100.0);
        let art = brush.art();
        for (points, none) in [(3, true), (1000, false)] {
            let mut left = crate::PieceRoom { objects: 100, copied: 100, points };
            assert_eq!(crate::warp::Room::Objects { left: &mut left, doc: &doc, known: &mut crate::Known::new() }.takes_none(&art), none);
            let mut left = crate::PieceRoom { objects: 100, copied: 100, points };
            let pieces = crate::stroke_pieces_within_objects(&doc, &brush, &line, &stroke(), &mut left, &mut crate::Known::new());
            assert_eq!(pieces.is_empty(), none, "{points}");
        }
    }

    /// Art without type is used as it is, and type that takes no room keeps the box it had.
    #[test]
    fn art_without_laid_out_type_keeps_its_box() {
        let path = Node::path(NodeId(1), shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        assert!(matches!(measured_art(None, &path), Cow::Borrowed(_)));
        assert!(!is_sized_by_type(&stored(path)));
        let empty = typed("");
        assert_eq!(measured_art(None, &empty).geometric_bounds(), empty.geometric_bounds());
    }
}
