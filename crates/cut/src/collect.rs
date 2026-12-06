//! The paths a cut traces: every visible path's line among the objects, flattened.

use kurbo::{CubicBez, PathEl, Point};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_geom::BezPath;

use crate::Error;

const TYPE: &str = "type is left out: create outlines to cut it";
const IMAGES: &str = "placed images are left out: a cutter traces only lines";
const CLIPPED: &str = "clipping masks are not applied: the art they clip is cut whole, and the clipping path is cut too";
const MASKS: &str = "opacity masks are not applied: the art they mask is cut whole";
const EFFECTS: &str = "effects are not applied: each path is cut along its own line; expand the appearance to cut what the effects draw";
const LIVE: &str = "symbols, blends, envelopes, repeats, gradient meshes and placed documents are left out: expand them to cut them";

/// The paths of a design, document points, in paint order. A closed path ends at its first point.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Design {
    pub paths: Vec<Vec<Point>>,
    /// What was left out.
    pub warnings: Vec<String>,
}

/// Warnings for clipping, opacity masks and visible live effects that cutting ignores on `n`.
pub fn ignored_appearance(n: &Node) -> impl Iterator<Item = &'static str> {
    let a = &n.appearance;
    [
        n.extras().mask.as_ref().is_some_and(|m| !m.disabled).then_some(MASKS),
        a.effects.iter().chain(a.items.iter().flat_map(|i| i.effects())).any(|e| e.visible).then_some(EFFECTS),
        matches!(&n.kind, NodeKind::Layer { clip: true, .. } | NodeKind::Group { clip: true, .. }).then_some(CLIPPED),
    ]
    .into_iter()
    .flatten()
}

/// The lines of the visible paths among `nodes` and inside them (groups, compound paths, layers),
/// in paint order, each curve flattened to straight moves no further than `tolerance_pt` from it.
/// Guides, hidden objects and objects of other kinds are left out; [`Design::warnings`] names the
/// kinds left out. [`Error::Invalid`] when `tolerance_pt` is not a positive number,
/// [`Error::NothingToCut`] when no path has a length, [`Error::TooManyPoints`] past craft-plotter's
/// point limit.
pub fn collect(nodes: &[&Node], tolerance_pt: f64) -> Result<Design, Error> {
    if !(tolerance_pt.is_finite() && tolerance_pt > 0.0) {
        return Err(Error::Invalid("the curve tolerance must be a positive number of points".to_string()));
    }
    let mut design = Design::default();
    let mut points = 0usize;
    // Depth first, in paint order, without recursion: a selection can nest groups deeply.
    let mut stack: Vec<&Node> = nodes.iter().rev().copied().collect();
    let mut bez = BezPath::new();
    while let Some(n) = stack.pop() {
        if !n.visible {
            continue;
        }
        for warning in ignored_appearance(n) {
            warn(warning, &mut design);
        }
        match &n.kind {
            NodeKind::Path { path, guide: false, .. } => {
                for sub in &path.subpaths {
                    bez.truncate(0);
                    sub.to_bezpath_into(&mut bez);
                    for line in flatten(&bez, tolerance_pt, craft_plotter::MAX_POINTS - points)? {
                        points = points.saturating_add(line.len());
                        design.paths.push(line);
                    }
                }
            }
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => {}
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                stack.extend(children.iter().rev().map(|c| &**c));
            }
            NodeKind::Compound { children, .. } | NodeKind::Intertwine { children } => stack.extend(children.iter().rev().map(|c| &**c)),
            NodeKind::Text(_) => warn(TYPE, &mut design),
            NodeKind::Image(_) => warn(IMAGES, &mut design),
            NodeKind::SymbolInstance { .. }
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_) => warn(LIVE, &mut design),
        }
    }
    if design.paths.is_empty() {
        return Err(Error::NothingToCut);
    }
    Ok(design)
}

/// Adds `w` to the design's warnings, once.
fn warn(w: &str, design: &mut Design) {
    if !design.warnings.iter().any(|x| x == w) {
        design.warnings.push(w.to_string());
    }
}

/// The polylines of `bez` within `tolerance` of it: one per subpath, a closed one ending at its
/// first point, with repeated points dropped. A polyline with no length is left out. Each curve is
/// flattened on its own, and [`Error::TooManyPoints`] stops the work once the polylines hold more
/// than `budget` points, or before a curve whose flattening would take far more steps than the
/// points left. A single point that is left out does not count against `budget`.
pub(crate) fn flatten(bez: &BezPath, tolerance: f64, budget: usize) -> Result<Vec<Vec<Point>>, Error> {
    let mut out: Vec<Vec<Point>> = vec![];
    let mut line: Vec<Point> = vec![];
    let mut held = 0usize;
    let finish = |line: &mut Vec<Point>, out: &mut Vec<Vec<Point>>| {
        let done = std::mem::take(line);
        if done.len() >= 2 {
            out.push(done);
        }
    };
    let add = |line: &mut Vec<Point>, p: Point| {
        if line.last() != Some(&p) {
            line.push(p);
        }
    };
    for el in bez.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                held = held.saturating_add(kept(&line));
                finish(&mut line, &mut out);
                line.push(p);
            }
            PathEl::LineTo(p) => add(&mut line, p),
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {
                let from = line.last().copied().unwrap_or_default();
                // kurbo's flatten runs to the end of the curve once started, so a curve whose
                // flattening would far exceed the points left is refused before it starts.
                let left = budget.saturating_sub(held).saturating_sub(line.len());
                if flattening_work(from, *el, tolerance) > WORK_PER_POINT * (left as f64 + WORK_FLOOR) {
                    return Err(Error::TooManyPoints);
                }
                // Points past the budget are not kept: the check after this element refuses them.
                let room = budget.saturating_sub(held).saturating_add(1);
                kurbo::flatten([PathEl::MoveTo(from), *el], tolerance, |e| {
                    if let PathEl::LineTo(p) = e
                        && line.len() <= room
                    {
                        add(&mut line, p);
                    }
                });
            }
            PathEl::ClosePath => {
                if let Some(&first) = line.first() {
                    add(&mut line, first);
                }
                held = held.saturating_add(kept(&line));
                finish(&mut line, &mut out);
            }
        }
        if held.saturating_add(kept(&line)) > budget {
            return Err(Error::TooManyPoints);
        }
    }
    finish(&mut line, &mut out);
    Ok(out)
}

/// How many estimated flattening steps a curve may take for each point left in the budget.
const WORK_PER_POINT: f64 = 16.0;

/// Points added to the budget left before [`WORK_PER_POINT`] applies, so a curve of a few hundred
/// steps is always flattened.
const WORK_FLOOR: f64 = 64.0;

/// The points `line` adds to the polylines: none for a single point, which is left out.
fn kept(line: &[Point]) -> usize {
    if line.len() >= 2 { line.len() } else { 0 }
}

/// An estimate of the steps kurbo's flatten takes on the curve `el` from `from` within
/// `tolerance`: the straight moves that flatten it by equal steps of its parameter, plus, for a
/// cubic, the quadratics it is first split into. 0 for a move or a line.
fn flattening_work(from: Point, el: PathEl, tolerance: f64) -> f64 {
    let (bend, quads) = match el {
        PathEl::QuadTo(p1, p2) => (2.0 * (from.to_vec2() - 2.0 * p1.to_vec2() + p2.to_vec2()).hypot(), 0.0),
        PathEl::CurveTo(p1, p2, p3) => {
            let d1 = (from.to_vec2() - 2.0 * p1.to_vec2() + p2.to_vec2()).hypot();
            let d2 = (p1.to_vec2() - 2.0 * p2.to_vec2() + p3.to_vec2()).hypot();
            // kurbo splits a cubic into quadratics within a tenth of the tolerance.
            let quads = CubicBez::new(from, p1, p2, p3).to_quads(tolerance * 0.1).size_hint().0;
            (6.0 * d1.max(d2), quads as f64)
        }
        PathEl::MoveTo(_) | PathEl::LineTo(_) | PathEl::ClosePath => return 0.0,
    };
    // n equal chords stray at most bend / (8 n²) from a curve whose second derivative stays
    // within `bend`.
    (bend / (8.0 * tolerance)).sqrt() + quads
}
