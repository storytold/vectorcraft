//! The paths a cut traces: every visible path's line among the objects, flattened.

use kurbo::{PathEl, Point};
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
/// than `budget` points.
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
                held = held.saturating_add(line.len());
                finish(&mut line, &mut out);
                line.push(p);
            }
            PathEl::LineTo(p) => add(&mut line, p),
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {
                let from = line.last().copied().unwrap_or_default();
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
                held = held.saturating_add(line.len());
                finish(&mut line, &mut out);
            }
        }
        if held.saturating_add(line.len()) > budget {
            return Err(Error::TooManyPoints);
        }
    }
    finish(&mut line, &mut out);
    Ok(out)
}
