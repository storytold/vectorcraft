//! The boxes of the point type in brush art. A document stores a brush's art without the laid-out
//! bounds of its type ([`vectorcraft_doc::TextObject::cached_bounds`]), and point type without them
//! has the box of an estimate, which is not where its characters draw. The copies of a scatter
//! brush are spaced, and the art of the other brushes is fitted, by the box of the art, so the type
//! is laid out first.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::{Document, InlineBounds, Node, NodeKind, TextKind, TextObject};

use crate::Brush;

const KEPT_LAYOUTS: usize = 8;
const KEPT_TEXT_BYTES: usize = 256 * 1024;

struct Measured {
    text: TextObject,
    inputs: u64,
    bounds: Option<Rect>,
    bytes: usize,
}

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    static MEASURED: RefCell<VecDeque<Measured>> = const { RefCell::new(VecDeque::new()) };
    #[cfg(test)]
    static LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bounds of resolved type, reused while the layout inputs are the same.
fn bounds(text: &TextObject) -> Option<Rect> {
    let inputs = vectorcraft_text::layout_inputs();
    let bytes = crate::type_size(text);
    if bytes <= KEPT_TEXT_BYTES
        && let Some(bounds) = MEASURED.with_borrow_mut(|kept| {
            let at = kept.iter().position(|m| m.inputs == inputs && m.text == *text)?;
            let entry = kept.remove(at)?;
            let bounds = entry.bounds;
            kept.push_front(entry);
            Some(bounds)
        })
    {
        return bounds;
    }
    #[cfg(test)]
    LAYOUTS.with(|count| count.set(count.get() + 1));
    let bounds = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text).bounds;
    let bounds = Some(bounds).filter(|b| b.is_finite() && b.width() > 0.0 && b.height() > 0.0);
    if bytes <= KEPT_TEXT_BYTES {
        MEASURED.with_borrow_mut(|kept| {
            kept.push_front(Measured { text: text.clone(), inputs, bounds, bytes });
            let mut total = kept.iter().map(|m| m.bytes).sum::<usize>();
            while kept.len() > KEPT_LAYOUTS || total > KEPT_TEXT_BYTES {
                let Some(entry) = kept.pop_back() else { break };
                total -= entry.bytes;
            }
        });
    }
    bounds
}

/// Whether the box of `t` is an estimate.
fn is_estimated(t: &TextObject) -> bool {
    matches!(t.kind, TextKind::Point) && t.cached_bounds.is_none()
}

/// Whether `n` holds type whose box is an estimate.
pub(crate) fn holds_estimate(n: &Node) -> bool {
    holds_estimate_in(n, MaskScope::default())
}

fn holds_estimate_in(n: &Node, outer: MaskScope) -> bool {
    let scope = outer.at(n);
    matches!(&n.kind, NodeKind::Text(t) if is_estimated(t))
        || n.children().into_iter().flatten().any(|c| holds_estimate_in(c, scope))
        || n.extras().mask.as_deref().is_some_and(|m| scope.moves(m) && holds_estimate_in(&m.art, scope.mask_art()))
}

/// Whether the size of the art of `brush` depends on the layout of type in it, and so on
/// [`vectorcraft_text::layout_inputs`].
pub fn is_sized_by_type(brush: &Brush) -> bool {
    brush.art().into_iter().any(holds_estimate)
}

/// Lay out the type of `n` whose box is an estimate, with its inline graphics at the size that `inlines`
/// gives them. Without `inlines`, a graphic of unknown size takes the square that a layout reserves for
/// one. Type that takes no room keeps the estimate.
fn measure(n: &mut Node, inlines: Option<&InlineBounds<'_>>, outer: MaskScope) {
    let scope = outer.at(n);
    if let NodeKind::Text(t) = &mut n.kind
        && is_estimated(t)
    {
        let text: &TextObject = t;
        let resolved = inlines.map_or(Cow::Borrowed(text), |inlines| inlines.resolve(text));
        t.cached_bounds = bounds(&resolved);
    }
    for c in n.children_mut().into_iter().flatten() {
        if holds_estimate_in(c, scope) {
            measure(Arc::make_mut(c), inlines, scope);
        }
    }
    if n.extras().mask.as_deref().is_some_and(|m| scope.moves(m) && holds_estimate_in(&m.art, scope.mask_art()))
        && let Some(mask) = n.extras_mut().mask.as_mut()
    {
        measure(Arc::make_mut(&mut mask.art), inlines, scope.mask_art());
    }
}

/// `art` with the type in it laid out, and with the inline graphics of the type as large as the symbols
/// of `doc` make them.
pub(crate) fn measured_art<'a>(doc: Option<&Document>, art: &'a Node) -> Cow<'a, Node> {
    if !holds_estimate(art) {
        return Cow::Borrowed(art);
    }
    let mut art = art.clone();
    measure(&mut art, doc.map(Document::inline_bounds).as_ref(), MaskScope::default());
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
    brush.art_mut().into_iter().for_each(|art| measure(art, Some(&inlines), MaskScope::default()));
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
        for (points, none) in [(0, true), (3, true), (1000, false)] {
            let mut left = crate::PieceRoom { objects: 100, copied: 100, points };
            assert_eq!(crate::warp::Room::Objects { left: &mut left, doc: &doc, known: &mut crate::Known::new() }.takes_none(&art), none);
            let mut left = crate::PieceRoom { objects: 100, copied: 100, points };
            let before = LAYOUTS.with(std::cell::Cell::get);
            let pieces = crate::stroke_pieces_within_objects(&doc, &brush, &line, &stroke(), &mut left, &mut crate::Known::new());
            assert_eq!(pieces.is_empty(), none, "{points}");
            if none {
                assert_eq!(LAYOUTS.with(std::cell::Cell::get), before, "{points}");
            }
        }
    }

    #[test]
    fn short_strokes_measure_the_same_brush_type_once() {
        let art = typed(&"narrow letters ".repeat(256));
        let NodeKind::Text(t) = &art.kind else { panic!("type") };
        // Load the font before counting measurements.
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let brush = stored(art);
        let doc = Document::new(100.0, 100.0);
        let before = LAYOUTS.with(std::cell::Cell::get);
        for y in 0..32 {
            let line = shapes::line(Point::new(0.0, f64::from(y)), Point::new(5.0, f64::from(y))).to_bezpath();
            assert!(crate::stroke_pieces(&doc, &brush, &line, &stroke()).is_empty());
        }
        assert_eq!(LAYOUTS.with(std::cell::Cell::get) - before, 1);
    }

    #[test]
    fn random_reach_skips_art_box_when_brush_type_cannot_place() {
        let scatter = Scatter { art: typed("iiii"), scatter: (-50.0, 50.0), ..Default::default() };
        let line = |x| shapes::line(Point::ZERO, Point::new(x, 0.0)).to_bezpath();
        let doc = Document::new(100.0, 100.0);
        let st = stroke();
        let mut left = 4;
        let before = LAYOUTS.with(std::cell::Cell::get);
        let skip = |_: &Node| panic!("art_box called without a possible copy");
        assert_eq!(crate::warp::random_reach(&scatter, &line(400.0), 1.0, &st, Some(&doc), Some(&mut left), skip), None);
        assert_eq!(left, 0);
        assert_eq!(LAYOUTS.with(std::cell::Cell::get), before);

        left = 100;
        assert_eq!(crate::warp::random_reach(&scatter, &line(1.0), 1.0, &st, Some(&doc), Some(&mut left), skip), None);
        assert!(left > 0);
        assert!(crate::warp::random_reach(&scatter, &line(400.0), 1.0, &st, Some(&doc), Some(&mut left), Node::visual_bounds).is_some());
    }

    #[test]
    fn linked_mask_type_is_measured_with_its_inline_graphics() {
        let mut mask_art = typed("");
        let NodeKind::Text(t) = &mut mask_art.kind else { panic!("type") };
        t.runs = vec![TextRun::inline(InlineArt::new("Bar"), t.runs[0].style.clone())];
        let mut art = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 20.0)), Appearance::default());
        art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_art, true)));
        let brush = stored(art);
        assert!(is_sized_by_type(&brush));

        let mut doc = Document::new(100.0, 100.0);
        let measured_width = |doc: &Document| {
            let measured = with_laid_out_type(doc, Cow::Borrowed(&brush));
            let art = measured.art()[0];
            let mask = art.extras().mask.as_deref().unwrap();
            let NodeKind::Text(t) = &mask.art.kind else { panic!("type in the mask") };
            t.cached_bounds.unwrap().width()
        };
        let square = measured_width(&doc);
        let bar = shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 10.0));
        let bar = Node::path(NodeId(3), bar, Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0));
        doc.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: Arc::new(bar) });
        let wide = measured_width(&doc);
        assert!((wide - 3.0 * square).abs() < 1e-6, "{square}, {wide}");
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
