//! Raster-medial centerlines of closed filled paths.
use super::super::super::{CommandSpec, bad, checked_ids_or_selection, cmd, has_selection, number_or, switch_or};
use crate::{Result, Session};
use craft_geom::kurbo::Shape;
use craft_geom::{Affine, FillRule, PathData, Point};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, LineCap, LineJoin, Node, NodeKind, WidthProfile};

const COMMAND: &str = "addon.pathtools.centerline";
#[cfg(test)]
mod tests;

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.pathtools.centerline",
        "Centerline…",
        ["Object", "Plug-ins", "Path Precision Tools"],
        None,
        "{tolerance?: pt 0.01..10 (0.5), minimumBranchLength?: pt 0..1000000 (1), keepOriginal?: false, variableWidth?: false, ids?: [id…]} approximate the medial skeleton of each closed filled path or compound path using a binary mask sampled at half tolerance, then fit curves. Spurs that narrow into an outline corner are removed; a short arm that holds its width, is at least half as wide as its junction, and runs at least its tip radius along the skeleton can be kept. Examples include a crossbar end and the stem under a letter's bowl. The two junctions of an H stay separate when each joins exactly two stem runs and the bar, the stems run straight and roughly parallel, and the bar runs across both. Terminal branches shorter than minimumBranchLength are pruned shortest first, rejoining runs as side branches are removed. Only branches that end at a line end of the skeleton are removed; a run that ends where removed branches met, or that takes in a branch between two junctions, is kept. If pruning removes every branch of a component, the whole edit is refused. Branches become unfilled paths stroked with the source fill and their mean diameter; variableWidth keeps sampled diameters as a stroke profile. Open branches can retain square ends supported by straight or tapered source boundaries, and sharp corners supported by the source. A branch with different free-end caps splits into two paths at a straight, constant-width seam. Mixed caps require a visible, opaque solid fill and a supported seam. Recovered ends are placed so that the stroke ends at the source's faces at the width it uses. A branch with a supported square end and an unclassified opposite free end is refused. Skeleton rings remain closed; variableWidth is refused for rings. Clipping boundaries and components too small for a center path are refused. Strokes and effects of the source are ignored. Refuses unsupported or empty shapes and work exceeding 200000 source anchors, 4000000 mask cells, 512 skeleton nodes, 1024 skeleton branches or 200000 fitted anchors per object, or 200000000 cell-anchor tests per command, leaving all artwork unchanged; raise tolerance for a coarser approximation. Originals are replaced unless keepOriginal. One undo step → {ids, count}",
        has_selection,
        centerline
    )]
}

fn centerline(s: &mut Session, p: &Value) -> Result<Value> {
    let tolerance = number_or(p, "tolerance", 0.5, COMMAND)?;
    let minimum = number_or(p, "minimumBranchLength", 1.0, COMMAND)?;
    if !tolerance.is_finite() || !(0.01..=10.0).contains(&tolerance) || !minimum.is_finite() || !(0.0..=1e6).contains(&minimum) {
        return Err(bad(COMMAND, "invalid tolerance or minimum branch length"));
    }
    let keep = switch_or(p, "keepOriginal", false, COMMAND)?;
    let variable = switch_or(p, "variableWidth", false, COMMAND)?;
    let roots = checked_ids_or_selection(s, p, COMMAND)?;
    if roots.is_empty() {
        return Err(bad(COMMAND, "select closed filled paths"));
    }
    let doc = &s.doc()?.doc;
    let mut work = 0usize;
    let mut prepared = vec![];
    for id in roots {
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
        let cost = w.checked_mul(h).and_then(|n| n.checked_mul(anchors)).ok_or_else(|| bad(COMMAND, "centerline work limit exceeded"))?;
        work = work.checked_add(cost).filter(|&n| n <= 200_000_000).ok_or_else(|| bad(COMMAND, "centerline work limit exceeded; raise tolerance"))?;
        let origin = Point::new(bounds.x0 - step, bounds.y0 - step);
        let path = PathData::new(paths.iter().flat_map(|p| p.subpaths.iter().cloned()).collect());
        let contours: Vec<_> = path
            .subpaths
            .iter()
            .map(|sub| {
                let mut bez = craft_geom::kurbo::BezPath::new();
                sub.to_bezpath_into(&mut bez);
                bez
            })
            .collect();
        let mut sampled = vec![false; contours.len()];
        let mut mask = Vec::with_capacity(w * h);
        for i in 0..w * h {
            if i.is_multiple_of(w) {
                vectorcraft_doc::cancel::check()?;
            }
            let q = origin + craft_geom::kurbo::Vec2::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5) * step;
            let winding: i32 = contours
                .iter()
                .zip(&mut sampled)
                .map(|(contour, seen)| {
                    let winding = contour.winding(q);
                    *seen |= winding != 0;
                    winding
                })
                .sum();
            mask.push(match rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => winding % 2 != 0,
            });
        }
        if sampled.iter().any(|seen| !seen) {
            return Err(bad(COMMAND, "a contour has no interior samples at this tolerance; lower tolerance"));
        }
        let lines = vectorcraft_trace::mask_centerlines_watched(&mask, w, h, tolerance / step, minimum / step, vectorcraft_doc::cancel::is_cancelled)
            .map_err(trace_error)?;
        vectorcraft_doc::cancel::check()?;
        prepared.push((id, prepare_strokes(lines, node, paint, origin, step, variable)?));
    }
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

fn prepare_strokes(
    lines: Vec<vectorcraft_trace::CenterlineBranch>,
    node: &Node,
    paint: Paint,
    origin: Point,
    step: f64,
    variable: bool,
) -> Result<Vec<(PathData, Appearance)>> {
    if lines.is_empty() {
        return Err(bad(COMMAND, "shape has no centerline at this tolerance"));
    }
    let mut paths = Vec::with_capacity(lines.len());
    for line in lines {
        vectorcraft_doc::cancel::check()?;
        if variable && line.path.subpaths.iter().any(|sub| sub.closed) {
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
    let mut strokes = Vec::with_capacity(paths.len());
    for mut line in paths {
        vectorcraft_doc::cancel::check()?;
        if !variable {
            line.seat_ends_for_uniform_width();
        }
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
            if variable {
                let mut points = Vec::with_capacity(line.widths.len());
                for (i, (t, f)) in line.widths.into_iter().enumerate() {
                    if i.is_multiple_of(64) {
                        vectorcraft_doc::cancel::check()?;
                    }
                    points.push((t, f, f));
                }
                stroke.profile = Some(WidthProfile { points });
            }
        }
        strokes.push((line.path, appearance));
    }
    Ok(strokes)
}

fn trace_error(error: vectorcraft_trace::TraceError) -> crate::EngineError {
    match error {
        vectorcraft_trace::TraceError::Cancelled => crate::EngineError::Cancelled,
        error => bad(COMMAND, error.to_string()),
    }
}
