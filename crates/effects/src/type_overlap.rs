//! Whether the glyphs of type meet once they are stroked. Exporters that write type filled and
//! stroked as text ask this first: a reader paints such text glyph by glyph or line by line, where
//! the canvas paints one fill and one stroke over the whole object.

use craft_geom::{BezPath, Rect};
use kurbo::Shape;
use vectorcraft_doc::{LineJoin, StrokeLayer};
use vectorcraft_text::TextLayout;

/// Whether one glyph of `layout`, stroked `width` wide with `st`'s join, meets another's fill.
/// Filled and stroked text paints glyph by glyph, so a later glyph's fill would cover an earlier
/// one's stroke (miter tips included), which the style paints over every fill. The stroke and fill
/// outlines are compared, flattened; past 20 million segment pairs it says they do.
pub fn glyphs_overlap(layout: &TextLayout, st: &StrokeLayer, width: f64) -> bool {
    let tolerance = (width / 32.0).max(1e-3);
    let style = kurbo::Stroke::new(width).with_join(kurbo_join(st.join)).with_miter_limit(st.miter_limit.max(1.0));
    let glyphs: Vec<Shapes> = layout
        .glyphs
        .iter()
        .filter(|g| !g.outline.elements().is_empty())
        .map(|g| {
            let stroke = kurbo::stroke(g.outline.iter(), &style, &kurbo::StrokeOpts::default(), tolerance);
            let fill = (segments(&g.outline, tolerance), &g.outline);
            (stroke.bounding_box().union(g.outline.bounding_box()), fill, (segments(&stroke, tolerance), stroke))
        })
        .collect();
    let mut order: Vec<usize> = (0..glyphs.len()).collect();
    order.sort_by(|&a, &b| glyphs.get(a).map_or(0.0, |g| g.0.x0).total_cmp(&glyphs.get(b).map_or(0.0, |g| g.0.x0)));
    let mut budget = OVERLAP_CHECKS;
    for (i, &a) in order.iter().enumerate() {
        let Some((ra, fa, sa)) = glyphs.get(a) else { continue };
        for &b in order.get(i + 1..).unwrap_or_default() {
            let Some((rb, fb, sb)) = glyphs.get(b) else { continue };
            if rb.x0 > ra.x1 {
                break;
            }
            let cost = (sa.0.len().saturating_mul(fb.0.len())).saturating_add(sb.0.len().saturating_mul(fa.0.len())).saturating_add(1);
            if cost > budget {
                return true;
            }
            budget -= cost;
            if rb.y0 > ra.y1 || ra.y0 > rb.y1 {
                continue;
            }
            if meet((&sa.0, &sa.1), (&fb.0, fb.1), tolerance) || meet((&sb.0, &sb.1), (&fa.0, fa.1), tolerance) {
                return true;
            }
        }
    }
    false
}

/// Whether the fills of two glyphs of one run meet, in the runs `counts` holds for. The canvas fills a
/// run once, while a reader that fills its glyphs one at a time paints a see-through fill twice there.
pub fn run_fills_overlap(layout: &TextLayout, counts: impl Fn(usize) -> bool) -> bool {
    run_shapes_meet(layout.glyphs.iter().filter(|g| counts(g.run)).map(|g| (g.run, g.outline.clone())), 1e-3)
}

/// Whether the strokes of two glyphs of one run meet, `stroke` giving the stroke of the runs to check:
/// [`run_fills_overlap`] for strokes.
pub fn run_strokes_overlap(layout: &TextLayout, stroke: impl Fn(usize) -> Option<StrokeLayer>) -> bool {
    let stroked = layout.glyphs.iter().filter_map(|g| {
        let st = stroke(g.run)?;
        let style = kurbo::Stroke::new(st.width).with_join(kurbo_join(st.join)).with_miter_limit(st.miter_limit.max(1.0));
        Some((g.run, kurbo::stroke(g.outline.iter(), &style, &kurbo::StrokeOpts::default(), 1e-2)))
    });
    run_shapes_meet(stroked, 1e-2)
}

/// Whether two of `shapes` with the same number meet, flattened within `tolerance`. Past
/// [`OVERLAP_CHECKS`] segment pairs it says they do.
fn run_shapes_meet(shapes: impl Iterator<Item = (usize, BezPath)>, tolerance: f64) -> bool {
    let mut shapes: Vec<(usize, Rect, BezPath)> =
        shapes.filter(|(_, p)| !p.elements().is_empty()).map(|(run, p)| (run, p.bounding_box(), p)).collect();
    shapes.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.x0.total_cmp(&b.1.x0)));
    let mut budget = OVERLAP_CHECKS;
    for (i, (run, ra, a)) in shapes.iter().enumerate() {
        let mut flat = None;
        for (_, rb, b) in shapes.iter().skip(i + 1).take_while(|(other, rb, _)| other == run && rb.x0 <= ra.x1) {
            let apart = rb.y0 > ra.y1 || ra.y0 > rb.y1;
            let cost = if apart {
                1
            } else {
                let flat = flat.get_or_insert_with(|| segments(a, tolerance));
                let other = segments(b, tolerance);
                let cost = flat.len().saturating_mul(other.len());
                if cost <= budget && meet((flat, a), (&other, b), tolerance) {
                    return true;
                }
                cost
            };
            let Some(left) = budget.checked_sub(cost) else { return true };
            budget = left;
        }
    }
    false
}

fn kurbo_join(join: LineJoin) -> kurbo::Join {
    match join {
        LineJoin::Miter => kurbo::Join::Miter,
        LineJoin::Round => kurbo::Join::Round,
        LineJoin::Bevel => kurbo::Join::Bevel,
    }
}

/// A glyph's bounds, its fill outline and its stroke outline, each with its flattened segments.
type Shapes<'a> = (Rect, (Vec<kurbo::Line>, &'a BezPath), (Vec<kurbo::Line>, BezPath));

/// Whether the filled outlines `p` and `q` (with their segments, flattened within `tolerance`)
/// meet: their edges come together, or a contour of one lies inside the other. A stroke outline
/// is itself approximated within `tolerance` before it is flattened, so with the other's
/// flattening the edges may lie up to three tolerances nearer than their segments.
fn meet((ps, p): (&[kurbo::Line], &BezPath), (qs, q): (&[kurbo::Line], &BezPath), tolerance: f64) -> bool {
    let inside = |p: &BezPath, q: &BezPath| q.elements().iter().any(|el| matches!(el, kurbo::PathEl::MoveTo(at) if p.winding(*at) != 0));
    inside(p, q) || inside(q, p) || ps.iter().any(|x| qs.iter().any(|y| distance(x, y) <= 3.0 * tolerance))
}

/// Whether the contour `inner` lies inside the contour `outer`, their edges at least 1/500 of
/// `outer`'s size apart. `None` when that takes more than `checks` pairs of segments, which it uses up.
pub(crate) fn encloses(outer: &BezPath, inner: &BezPath, checks: &mut usize) -> Option<bool> {
    let bounds = outer.bounding_box();
    let tolerance = bounds.width().max(bounds.height()) / 1000.0;
    let (ps, qs) = (segments(outer, tolerance), segments(inner, tolerance));
    *checks = checks.checked_sub(ps.len().saturating_mul(qs.len()))?;
    let starts_inside = qs.first().is_some_and(|q| outer.winding(q.p0) != 0);
    Some(starts_inside && !ps.iter().any(|p| qs.iter().any(|q| distance(p, q) <= 2.0 * tolerance)))
}

/// The outline `bp` flattened to segments within `tolerance`.
pub(crate) fn segments(bp: &BezPath, tolerance: f64) -> Vec<kurbo::Line> {
    let mut out = vec![];
    let (mut start, mut at) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
    kurbo::flatten(bp.iter(), tolerance, |el| match el {
        kurbo::PathEl::MoveTo(p) => (start, at) = (p, p),
        kurbo::PathEl::LineTo(p) => {
            out.push(kurbo::Line::new(at, p));
            at = p;
        }
        kurbo::PathEl::ClosePath => {
            out.push(kurbo::Line::new(at, start));
            at = start;
        }
        _ => {}
    });
    out
}

/// The distance between segments `a` and `b` (0 where they cross).
pub(crate) fn distance(a: &kurbo::Line, b: &kurbo::Line) -> f64 {
    let cross = |o: kurbo::Point, p: kurbo::Point, q: kurbo::Point| (p - o).cross(q - o);
    let crosses = cross(a.p0, a.p1, b.p0).signum() * cross(a.p0, a.p1, b.p1).signum() < 0.0
        && cross(b.p0, b.p1, a.p0).signum() * cross(b.p0, b.p1, a.p1).signum() < 0.0;
    if crosses {
        return 0.0;
    }
    let to = |p: kurbo::Point, l: &kurbo::Line| kurbo::ParamCurveNearest::nearest(l, p, 1e-9).distance_sq.sqrt();
    to(a.p0, b).min(to(a.p1, b)).min(to(b.p0, a)).min(to(b.p1, a))
}

/// The most segment pairs [`glyphs_overlap`] and [`run_shapes_meet`] compare before they give up (and the
/// type goes out as outlines): some tens of milliseconds.
const OVERLAP_CHECKS: usize = 20_000_000;
