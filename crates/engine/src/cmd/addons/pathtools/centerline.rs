//! Raster-medial centerlines of closed filled paths.
use super::super::super::{CommandSpec, bad, checked_ids_or_selection, cmd, has_selection, number_or, switch_or};
use crate::{Result, Session};
use craft_geom::{Affine, FillRule, PathData, Point};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, LineCap, LineJoin, Node, NodeId, NodeKind, WidthProfile};

const COMMAND: &str = "addon.pathtools.centerline";
/// The most mask cells sampled in one command, over all its objects.
const MAX_CELLS: usize = 50_000_000;
mod mask;
#[cfg(test)]
mod outline_tests;
mod run;
#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod tests;

pub use run::{CenterlineFound, CenterlineRun};

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.pathtools.centerline",
        "Centerline…",
        ["Object", "Plug-ins", "Path Precision Tools"],
        None,
        "{tolerance?: pt 0.01..10 (0.5), minimumBranchLength?: pt 0..1000000 (1), keepOriginal?: false, variableWidth?: false, ids?: [id…]} approximate the medial skeleton of each closed filled path or compound path using a binary mask sampled at half tolerance, then fit curves. Spurs that narrow into an outline corner are removed; a short arm that holds its width, is at least half as wide as its junction, and runs at least its tip radius along the skeleton can be kept. Examples include a crossbar end and the stem under a letter's bowl. The two junctions of an H stay separate when each joins exactly two stem runs and the bar, the stems run straight and roughly parallel, and the bar runs across both. Terminal branches shorter than minimumBranchLength are pruned shortest first, rejoining runs as side branches are removed. Only branches that end at a line end of the skeleton are removed; a run that ends where removed branches met, or that takes in a branch between two junctions, is kept. If pruning removes every branch of a component, the whole edit is refused. Branches become unfilled paths stroked with the source fill and their mean diameter; variableWidth instead measures from the path to the outline on each side and keeps the distances as a stroke profile. A side with no outline within 2.5 inscribed radii plus two mask cells, as where another arm begins, uses the inscribed radius. With variableWidth, a free end without a square or round face runs on to the outline, where its profile closes. Open branches can retain square ends supported by straight or tapered source boundaries, and sharp corners supported by the source. A branch with different free-end caps splits into two paths at a straight, constant-width seam. Mixed caps require a visible, opaque solid fill and a supported seam. Recovered ends are placed so that the stroke ends at the source's faces at the width it uses. A branch with a supported square end and an unclassified opposite free end is refused unless variableWidth is on. Skeleton rings remain closed; variableWidth is refused for rings. Clipping boundaries and components too small for a center path are refused. Strokes and effects of the source are ignored. Refuses unsupported or empty shapes and work exceeding 200000 source anchors, 4000000 mask cells, 512 skeleton nodes, 1024 skeleton branches or 200000 fitted anchors per object, or 50000000 mask cells, 4000000 straight pieces of outline or 200000000 crossings of outline edges with rows of cells per command, leaving all artwork unchanged; raise tolerance for a coarser approximation. Originals are replaced unless keepOriginal. One undo step → {ids, count}",
        has_selection,
        centerline
    )]
}

/// The parameters that decide what is traced.
#[derive(Clone, Copy, PartialEq)]
struct Settings {
    tolerance: f64,
    minimum: f64,
    variable: bool,
}

impl Settings {
    /// The settings in the command's params `p`, whose `keepOriginal` is checked as well.
    fn of(p: &Value) -> Result<Self> {
        switch_or(p, "keepOriginal", false, COMMAND)?;
        let tolerance = number_or(p, "tolerance", 0.5, COMMAND)?;
        let minimum = number_or(p, "minimumBranchLength", 1.0, COMMAND)?;
        if !tolerance.is_finite() || !(0.01..=10.0).contains(&tolerance) || !minimum.is_finite() || !(0.0..=1e6).contains(&minimum) {
            return Err(bad(COMMAND, "invalid tolerance or minimum branch length"));
        }
        Ok(Self { tolerance, minimum, variable: switch_or(p, "variableWidth", false, COMMAND)? })
    }
}

/// The strokes of each source object.
type Strokes = Vec<(NodeId, Vec<(PathData, Appearance)>)>;

#[cfg(test)]
thread_local! {
    /// How many times this thread has traced a command's shapes.
    static TRACES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn centerline(s: &mut Session, p: &Value) -> Result<Value> {
    let handed = s.centerline_hand_off.take();
    let settings = Settings::of(p)?;
    let keep = switch_or(p, "keepOriginal", false, COMMAND)?;
    let roots = checked_ids_or_selection(s, p, COMMAND)?;
    if roots.is_empty() {
        return Err(bad(COMMAND, "select closed filled paths"));
    }
    let shapes = run::Shapes { doc: s.doc()?.doc.clone(), roots, settings };
    let prepared = handed.and_then(|found| found.strokes_of(&shapes)).unwrap_or_else(|| trace(&shapes))?;
    drop(shapes);
    vectorcraft_doc::cancel::check()?;
    let ids = s.edit("Centerline", |doc, selection| {
        let mut ids = vec![];
        for (source, lines) in prepared {
            let (parent, index, _) = doc.position(source).ok_or(crate::EngineError::NoNode(source))?;
            for (offset, (path, appearance)) in lines.into_iter().enumerate() {
                let id = doc.alloc_id();
                let mut node = Node::new(id, NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false });
                node.appearance = appearance.into();
                doc.insert(parent, index + 1 + offset, node)?;
                ids.push(id);
            }
            if !keep {
                doc.remove(source)?;
            }
        }
        selection.set(ids.iter().copied());
        Ok(ids)
    })?;
    Ok(json!({"count":ids.len(),"ids":ids.iter().map(|id|id.0).collect::<Vec<_>>()}))
}

/// The centerline strokes of `shapes`, without changing the document.
fn trace(shapes: &run::Shapes) -> Result<Strokes> {
    #[cfg(test)]
    TRACES.set(TRACES.get() + 1);
    let run::Shapes { doc, roots, settings: Settings { tolerance, minimum, variable } } = shapes;
    let (tolerance, minimum, variable) = (*tolerance, *minimum, *variable);
    let mut cells = 0usize;
    let mut work = mask::Work::default();
    let mut prepared = vec![];
    for &id in roots {
        vectorcraft_doc::cancel::check()?;
        if !doc.is_editable(id) {
            return Err(bad(COMMAND, "selected object is locked or hidden"));
        }
        let node = doc.node(id).ok_or(crate::EngineError::NoNode(id))?;
        if node.is_clipping_path() {
            return Err(bad(COMMAND, "clipping boundaries cannot be converted to centerlines"));
        }
        let anchors = match &node.kind {
            NodeKind::Path { path, .. } => path.anchor_count(),
            NodeKind::Compound { children, .. } => children
                .iter()
                .try_fold(0usize, |count, n| n.path_data().and_then(|p| count.checked_add(p.anchor_count())))
                .ok_or_else(|| bad(COMMAND, "invalid compound path"))?,
            _ => return Err(bad(COMMAND, "select closed filled paths")),
        };
        if anchors > 200_000 {
            return Err(bad(COMMAND, "source anchor budget exceeded"));
        }
        let (parent, _, _) = doc.position(id).ok_or(crate::EngineError::NoNode(id))?;
        if parent.and_then(|id| doc.node(id)).is_some_and(|n| match &n.kind {
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                children.first().is_some_and(|first| first.id == id)
            }
            _ => false,
        }) {
            return Err(bad(COMMAND, "clipping boundaries cannot be converted to centerlines"));
        }
        if parent.and_then(|id| doc.node(id)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })) {
            return Err(bad(COMMAND, "select the whole compound path"));
        }
        let paint = node.proxy_paint_only(false, None).filter(|p| !p.is_none()).cloned().ok_or_else(|| bad(COMMAND, "select closed filled paths"))?;
        let (paths, rule): (Vec<&PathData>, FillRule) = match &node.kind {
            NodeKind::Path { path, rule, .. } => (vec![path], *rule),
            NodeKind::Compound { children, rule } => (children.iter().filter_map(|n| n.path_data()).collect(), *rule),
            _ => return Err(bad(COMMAND, "select closed filled paths")),
        };
        if paths.is_empty() || paths.iter().any(|p| p.subpaths.is_empty() || p.subpaths.iter().any(|sp| !sp.closed || sp.anchors.is_empty())) {
            return Err(bad(COMMAND, "select closed filled paths"));
        }
        let bounds = paths.iter().filter_map(|p| p.bounds()).reduce(|a, b| a.union(b)).ok_or_else(|| bad(COMMAND, "shape has no area"))?;
        let step = tolerance / 2.0;
        let width = (bounds.width() / step).ceil() + 2.0;
        let height = (bounds.height() / step).ceil() + 2.0;
        if !width.is_finite() || !height.is_finite() || width < 3.0 || height < 3.0 || width * height > 4_000_000.0 {
            return Err(bad(COMMAND, "shape exceeds the centerline sampling budget; raise tolerance"));
        }
        let (w, h) = (width as usize, height as usize);
        cells += w * h;
        if cells > MAX_CELLS {
            return Err(bad(COMMAND, "centerline work limit exceeded; raise tolerance"));
        }
        let origin = Point::new(bounds.x0 - step, bounds.y0 - step);
        let path = PathData::new(paths.iter().flat_map(|p| p.subpaths.iter().cloned()).collect());
        let mask = mask::sample(&path, rule, origin, step, (w, h), &mut work)?;
        let lines = if variable {
            vectorcraft_trace::mask_outline_centerlines_watched(&mask, w, h, tolerance / step, minimum / step, vectorcraft_doc::cancel::is_cancelled)
        } else {
            vectorcraft_trace::mask_centerlines_watched(&mask, w, h, tolerance / step, minimum / step, vectorcraft_doc::cancel::is_cancelled)
        }
        .map_err(trace_error)?;
        vectorcraft_doc::cancel::check()?;
        prepared.push((id, prepare_strokes(lines, node, paint, origin, step, variable.then_some((&mask, w)))?));
    }
    Ok(prepared)
}

/// The strokes of one shape. `outline` is the mask the lines came from and its width, for strokes
/// whose width follows the shape's outline.
fn prepare_strokes(
    lines: Vec<vectorcraft_trace::CenterlineBranch>,
    node: &Node,
    paint: Paint,
    origin: Point,
    step: f64,
    outline: Option<(&[bool], usize)>,
) -> Result<Vec<(PathData, Appearance)>> {
    if lines.is_empty() {
        return Err(bad(COMMAND, "shape has no centerline at this tolerance"));
    }
    let mut paths = Vec::with_capacity(lines.len());
    for line in lines {
        vectorcraft_doc::cancel::check()?;
        if outline.is_some() && line.path.subpaths.iter().any(|sub| sub.closed) {
            return Err(bad(COMMAND, "variable width is not supported for closed centerline rings; turn variableWidth off"));
        }
        if line.square_ends[0] != line.square_ends[1] {
            if !matches!(paint, Paint::Solid { .. })
                || node.opacity != 1.0
                || node.appearance.fill().is_some_and(|fill| !fill.visible || fill.opacity != 1.0)
            {
                return Err(bad(COMMAND, "mixed centerline caps require a visible, opaque solid fill"));
            }
            let pieces = line
                .split_mixed(vectorcraft_doc::cancel::is_cancelled)
                .map_err(trace_error)?
                .ok_or_else(|| bad(COMMAND, "mixed centerline caps require a straight, constant-width interior seam"))?;
            paths.extend(pieces);
        } else {
            paths.push(line);
        }
    }
    if let Some((mask, width)) = outline {
        vectorcraft_trace::follow_outline(&mut paths, mask, width, vectorcraft_doc::cancel::is_cancelled).map_err(trace_error)?;
    }
    let mut strokes = Vec::with_capacity(paths.len());
    for mut line in paths {
        vectorcraft_doc::cancel::check()?;
        let profile = match outline {
            Some(_) => Some(sparse_profile(&line.sides, PROFILE_PIXELS / (line.width * 0.5))?),
            None => {
                line.seat_ends_for_uniform_width();
                None
            }
        };
        line.path.transform(Affine::translate((origin.x, origin.y)) * Affine::scale(step));
        let mut appearance = Appearance::basic(Paint::None, paint.clone(), line.width * step);
        if let Some(stroke) = appearance.stroke_mut() {
            stroke.cap = if line.square_ends[0] { LineCap::Square } else { LineCap::Round };
            if line.sharp_corner {
                stroke.join = LineJoin::Miter;
                // Reconstruction accepts turns whose miter ratio is below two.
                stroke.miter_limit = 2.0;
            } else {
                stroke.join = LineJoin::Round;
            }
            stroke.profile = profile;
        }
        strokes.push((line.path, appearance));
    }
    Ok(strokes)
}

/// How far, in mask pixels, a side of a written profile may stray from the measured outline. A
/// pixel is half the tolerance. A slanted outline is measured on a staircase one pixel high.
const PROFILE_PIXELS: f64 = 1.0;

/// The rounds in which each span of a profile gains one point. A profile still unfinished then has
/// every span halved as well, which ends it in as many rounds as the measurements can be halved.
const GREEDY_PROFILE_ROUNDS: usize = 64;

/// Few enough of the measured `sides` to edit, whose smooth profile is within [`profile_slack`] of
/// them all. Points are added where the profile strays farthest, one between each pair of points a round.
pub(in crate::cmd) fn sparse_profile(sides: &[(f64, f64, f64)], slack: f64) -> Result<WidthProfile> {
    sparse_profile_with_rounds(sides, slack).map(|(profile, _)| profile)
}

fn profile_error(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).abs().max((a.1 - b.1).abs())
}

/// How far a profile may stray where the wider side is `wider`: `slack`, and less where a stroke
/// that far off would lose its width.
fn profile_slack(slack: f64, wider: f64) -> f64 {
    slack.min(0.5 * wider)
}

/// The measurements every profile keeps: the ends and both sides of each step.
fn profile_pins(sides: &[(f64, f64, f64)], slack: f64) -> Vec<bool> {
    let mut kept = vec![false; sides.len()];
    if let Some(first) = kept.first_mut() {
        *first = true;
    }
    if let Some(last) = kept.last_mut() {
        *last = true;
    }
    // Two measurements at one position are a step, which only both of them can make.
    for (i, pair) in sides.windows(2).enumerate() {
        let [(t, left, right), (u, next_left, next_right)] = pair else { continue };
        let wider = left.max(*right).max(*next_left).max(*next_right);
        if t == u
            && profile_error((*left, *right), (*next_left, *next_right)) > profile_slack(slack, wider)
            && let Some([first, second]) = kept.get_mut(i..i + 2)
        {
            *first = true;
            *second = true;
        }
    }
    kept
}

/// [`sparse_profile`] with the number of passes over `sides` it took.
fn sparse_profile_with_rounds(sides: &[(f64, f64, f64)], slack: f64) -> Result<(WidthProfile, usize)> {
    let mut kept = profile_pins(sides, slack);
    let mut rounds = 0;
    loop {
        rounds += 1;
        let points: Vec<_> = sides.iter().zip(&kept).filter(|(_, keep)| **keep).map(|(&p, _)| p).collect();
        let mut worst: Option<(f64, usize)> = None;
        let mut previous = 0;
        let mut midpoints = vec![];
        let mut added = vec![];
        for (i, &(t, left, right)) in sides.iter().enumerate() {
            if i.is_multiple_of(64) {
                vectorcraft_doc::cancel::check()?;
            }
            if kept.get(i) == Some(&true) {
                added.extend(worst.take().map(|(_, at)| at));
                if rounds > GREEDY_PROFILE_ROUNDS && i - previous > 1 {
                    midpoints.push(previous + (i - previous) / 2);
                }
                previous = i;
            } else {
                let stray = profile_error(WidthProfile::at_points(&points, t), (left, right));
                if stray > profile_slack(slack, left.max(right)) && worst.is_none_or(|(most, _)| stray > most) {
                    worst = Some((stray, i));
                }
            }
        }
        if added.is_empty() {
            return Ok((WidthProfile { points }, rounds));
        }
        // A new point changes the slopes of the spans beside it, so a finished span is halved too.
        for i in added.into_iter().chain(midpoints) {
            if let Some(keep) = kept.get_mut(i) {
                *keep = true;
            }
        }
    }
}

fn trace_error(error: vectorcraft_trace::TraceError) -> crate::EngineError {
    match error {
        vectorcraft_trace::TraceError::Cancelled => crate::EngineError::Cancelled,
        error => bad(COMMAND, error.to_string()),
    }
}
