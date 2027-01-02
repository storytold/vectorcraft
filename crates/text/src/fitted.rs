//! Type › Fit Text to Path: a text object as type on a path along another object's path
//! ([`vectorcraft_doc::fitted_text`]). The command and the tool's preview set the text the same way.

use craft_geom::{Affine, ArcPath, Point};
use vectorcraft_doc::fitted_text::{FittedPath, Refused};
use vectorcraft_doc::{AreaOptions, Justify, Node, TextKind, TextObject};

use crate::{FontDb, layout, paragraph_is_rtl, scaled};

/// Steps of the search for the span nearest the asked one that holds the text.
const SPAN_STEPS: usize = 12;

/// The point of the path the text is set from: the start, middle or end of its line, as its first
/// paragraph is aligned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FitAt {
    /// The point of the text's path nearest this one of the document.
    Point(Point),
    /// A fraction of the length of the text's path.
    Fraction(f64),
}

/// `t` as type on a path along contour `contour` of `source`, `distance` points from it: above 0 on
/// the side the tops of the letters face. The size `t` is drawn at goes into its characters, and its
/// rotation goes. Its runs, paragraphs, ruby and direction stay, and so do the Type on a Path Options
/// of type that is already on a path; an area type frame and its options go. On an open path, text
/// that would run off the end is set from the nearest place where it fits, when there is one.
pub fn fit_to_path(db: &FontDb, t: &TextObject, source: &Node, contour: usize, distance: f64, at: FitAt) -> Result<TextObject, Refused> {
    let on_path = matches!(t.kind, TextKind::OnPath { .. });
    let mut out = t.clone();
    // Shrink Text to Fit goes with the area options.
    let shrinks = matches!(t.kind, TextKind::Area { .. }) && t.area.fit.min_scale().is_some();
    if out.dynamic_text || shrinks {
        let f = layout(db, &out).fit_scale;
        if f.is_finite() && f != 1.0 {
            out = scaled(&out, f);
        }
        out.dynamic_text = false;
    }
    // Text whose scale the characters can't hold keeps it in its transform.
    let _ = out.try_scale_text_attributes();
    let [a, b, c, d, _, _] = out.xf.as_coeffs();
    out.xf = Affine::rotate(-b.atan2(a)) * Affine::new([a, b, c, d, 0.0, 0.0]);
    let det = out.xf.determinant();
    if !det.is_finite() || det.abs() < 1e-12 {
        return Err(Refused::NoRoom);
    }
    let record = FittedPath { path: source.id, contour, distance, reversed: false };
    let drawn = record.type_path(source, out.xf)?;
    let to_text = out.xf.inverse();
    let path = drawn.transformed(to_text);
    let from = match at {
        FitAt::Point(p) => {
            let arc = ArcPath::new(&drawn);
            arc.nearest(p).and_then(|s| ArcPath::new(&path).fraction_at(to_text * arc.at(s).0))
        }
        FitAt::Fraction(f) => Some(f.clamp(0.0, 1.0)).filter(|f| f.is_finite()),
    }
    .ok_or(Refused::NoRoom)?;
    if !on_path {
        out.area = AreaOptions::default();
        out.wrap.clear();
        out.type_path_paint = None;
    }
    out.fitted = Some(Box::new(record));
    out.cached_bounds = None;
    out.cached_baselines.clear();
    out.cached_ink = None;
    out.cached_fit = None;
    let place = side_of(&out);
    let span = |out: &mut TextObject, start: f64, end: Option<f64>| out.kind = TextKind::OnPath { path: path.clone(), start, end };
    if path.is_closed() {
        let start = if place == Side::Center { (from + 0.5).rem_euclid(1.0) } else { from.rem_euclid(1.0) };
        span(&mut out, start, None);
        return Ok(out);
    }
    let (s, e) = match place {
        Side::Start => (from, 1.0),
        Side::Center => (from - from.min(1.0 - from), from + from.min(1.0 - from)),
        Side::End => (0.0, from),
    };
    // The asked span, widened by a share `k` of what is left of the path at both ends.
    let mut fits = |k: f64| {
        let (start, end) = (s * (1.0 - k), e + (1.0 - e) * k);
        span(&mut out, start, (end < 1.0 - 1e-9).then_some(end));
        !layout(db, &out).overflow
    };
    if fits(0.0) || !fits(1.0) {
        return Ok(out);
    }
    let (mut short, mut long) = (0.0, 1.0);
    for _ in 0..SPAN_STEPS {
        let mid = 0.5 * (short + long);
        if fits(mid) {
            long = mid;
        } else {
            short = mid;
        }
    }
    fits(long);
    Ok(out)
}

/// The part of a line that its alignment holds in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Start,
    Center,
    End,
}

/// The part of type on a path's line that stays where it is when the line grows, in the direction
/// the path runs: the start, middle or end of it as the first paragraph is aligned.
pub fn side_of(t: &TextObject) -> Side {
    let first = t.para_at(0);
    match first.justify {
        Justify::Center | Justify::JustifyCenter => Side::Center,
        Justify::Right | Justify::JustifyRight => Side::End,
        Justify::Auto if !t.vertical && paragraph_is_rtl(t.plain_text().split('\n').next().unwrap_or_default(), first.direction) => Side::End,
        Justify::Auto | Justify::Left | Justify::JustifyLeft | Justify::JustifyAll => Side::Start,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{PathData, SubPath, Vec2};
    use vectorcraft_doc::{Appearance, CharStyle, NodeId};

    fn line(len: f64) -> Node {
        let path = PathData::single(SubPath::polyline(&[Point::ZERO, Point::new(len, 0.0)], false));
        Node::path(NodeId(7), path, Appearance::default())
    }

    fn text(content: &str) -> TextObject {
        TextObject::point(Point::new(40.0, 90.0), content, CharStyle { size: 20.0, ..CharStyle::default() })
    }

    fn span(t: &TextObject) -> (f64, f64) {
        t.kind.path_span().unwrap()
    }

    fn fit(t: &TextObject, source: &Node, distance: f64, at: FitAt) -> TextObject {
        fit_to_path(FontDb::global(), t, source, 0, distance, at).unwrap()
    }

    #[test]
    fn scaled_and_turned_text_keeps_its_size_and_stands_on_the_path() {
        let mut t = text("Ab");
        t.xf = t.xf * Affine::rotate(1.0) * Affine::scale(2.0);
        let out = fit(&t, &line(400.0), 6.0, FitAt::Point(Point::new(100.0, -30.0)));
        assert!((out.first_style().size - 40.0).abs() < 1e-9);
        let first = &layout(FontDb::global(), &out).glyphs[0];
        let at = out.xf * first.origin;
        assert!(at.distance(Point::new(100.0, -6.0)) < 1e-3, "{at:?}");
        let along = out.xf * (first.origin + Vec2::from_angle(first.angle)) - at;
        assert!((along - Vec2::new(1.0, 0.0)).hypot() < 1e-6, "{along:?}");
        assert_eq!(out.fitted.as_deref(), Some(&FittedPath { path: NodeId(7), contour: 0, distance: 6.0, reversed: false }));
        assert_eq!(out.plain_text(), "Ab");
    }

    #[test]
    fn brackets_on_sheared_text_use_text_space_lengths() {
        let mut t = text("Ab");
        t.xf = Affine::new([1.0, 0.0, 0.6, 0.8, 0.0, 0.0]);
        let bend = SubPath::polyline(&[Point::ZERO, Point::new(300.0, 0.0), Point::new(300.0, 200.0)], false);
        let source = Node::path(NodeId(7), PathData::single(bend), Appearance::default());
        let bracket = |t: &TextObject, f: f64| {
            let TextKind::OnPath { path, .. } = &t.kind else { panic!("expected text on a path") };
            let arc = ArcPath::new(path);
            t.xf * arc.at(f * arc.len()).0
        };
        let explicit = fit(&t, &source, 0.0, FitAt::Fraction(0.5));
        assert!((span(&explicit).0 - 0.5).abs() < 1e-9);

        let mut out = fit(&t, &source, 0.0, FitAt::Point(Point::new(260.0, 80.0)));
        assert!(bracket(&out, span(&out).0).distance(Point::new(300.0, 80.0)) < 0.01);
        if let TextKind::OnPath { end, .. } = &mut out.kind {
            *end = Some(450.0 / 550.0);
        }
        let before = bracket(&out, span(&out).1);
        out.set_fitted_distance(&source, 10.0).unwrap();
        assert!(bracket(&out, span(&out).0).distance(Point::new(310.0, 80.0)) < 0.01);
        assert!(bracket(&out, span(&out).1).distance(before + Vec2::new(10.0, 0.0)) < 0.01);
    }

    /// Dynamic Text already on a path goes along another at the size it is drawn at.
    #[test]
    fn dynamic_text_on_a_path_keeps_its_drawn_size() {
        let mut t = fit(&text("Ab"), &line(100.0), 0.0, FitAt::Fraction(0.0));
        t.dynamic_text = true;
        let drawn = t.first_style().size * layout(FontDb::global(), &t).fit_scale;
        let out = fit(&t, &line(400.0), 0.0, FitAt::Fraction(0.0));
        assert!(!out.dynamic_text && (out.first_style().size - drawn).abs() < 1e-6, "{drawn}");
    }

    /// Area type that Shrink Text to Fit draws smaller goes along a path at the size it is drawn at.
    #[test]
    fn shrunken_area_type_keeps_its_drawn_size() {
        let frame = [Point::ZERO, Point::new(60.0, 0.0), Point::new(60.0, 30.0), Point::new(0.0, 30.0)];
        let mut t = text("Several words that overflow");
        t.kind = TextKind::Area { frame: PathData::single(SubPath::polyline(&frame, true)) };
        t.area.fit = vectorcraft_doc::AreaFit::ShrinkText { min_percent: 20.0 };
        let scale = layout(FontDb::global(), &t).fit_scale;
        assert!(scale < 0.9, "the text shrinks: {scale}");
        let out = fit(&t, &line(800.0), 0.0, FitAt::Fraction(0.0));
        assert!((out.first_style().size - 20.0 * scale).abs() < 1e-6, "{} {scale}", out.first_style().size);
        assert!(out.area.fit.min_scale().is_none());
    }

    /// The point is where the line starts, its middle or its end, as the text is aligned.
    #[test]
    fn the_alignment_decides_what_stands_at_the_point() {
        let aligned = |justify: Justify| {
            let mut t = text("Ab");
            t.para.justify = justify;
            span(&fit(&t, &line(400.0), 0.0, FitAt::Fraction(0.4)))
        };
        let near = |(s, e): (f64, f64), (s1, e1): (f64, f64)| (s - s1).abs() < 1e-9 && (e - e1).abs() < 1e-9;
        assert!(near(aligned(Justify::Left), (0.4, 1.0)));
        assert!(near(aligned(Justify::Center), (0.0, 0.8)));
        assert!(near(aligned(Justify::Right), (0.0, 0.4)));
        // Automatic alignment: Hebrew ends at the point.
        let mut hebrew = text("\u{5e9}\u{5dc}");
        hebrew.para.justify = Justify::Auto;
        assert!(near(span(&fit(&hebrew, &line(400.0), 0.0, FitAt::Fraction(0.4))), (0.0, 0.4)));
        hebrew.vertical = true;
        assert!(near(span(&fit(&hebrew, &line(400.0), 0.0, FitAt::Fraction(0.4))), (0.4, 1.0)));
    }

    /// Near the end of an open path the text moves back until it fits, and text longer than the path
    /// starts where the path does.
    #[test]
    fn text_near_the_end_of_an_open_path_moves_back_to_fit() {
        let out = fit(&text("Several words"), &line(400.0), 0.0, FitAt::Fraction(0.99));
        assert!(!layout(FontDb::global(), &out).overflow);
        assert!(span(&out).0 > 0.3, "no further than it has to: {:?}", span(&out));
        let long = fit(&text("Several words"), &line(20.0), 0.0, FitAt::Fraction(0.5));
        assert!(layout(FontDb::global(), &long).overflow);
        assert_eq!(span(&long), (0.0, 1.0));
    }

    #[test]
    fn a_distance_or_a_contour_the_path_lacks_is_refused() {
        let square = SubPath::polyline(&[Point::ZERO, Point::new(50.0, 0.0), Point::new(50.0, 50.0), Point::new(0.0, 50.0)], true);
        let source = Node::path(NodeId(7), PathData::single(square), Appearance::default());
        let try_at = |contour, distance| fit_to_path(FontDb::global(), &text("Ab"), &source, contour, distance, FitAt::Fraction(0.0)).err();
        assert_eq!(try_at(0, -20.0), None);
        assert_eq!(try_at(0, -30.0), Some(Refused::NoRoom));
        assert_eq!(try_at(1, 0.0), Some(Refused::NoRoom));
    }
}
