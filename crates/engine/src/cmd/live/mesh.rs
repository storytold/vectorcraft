use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use craft_geom::kurbo::{ParamCurveExtrema, ParamCurveNearest, QuadBez};
use craft_geom::{Affine, Anchor, BezPath, FillRule, Line, ParamCurve, PathData, PathSeg, Rect, Vec2};
use vectorcraft_color::cms::{IccProfile, ProfileKind};
use vectorcraft_doc::cmyk::TooLarge;
use vectorcraft_doc::hit::exact_segment_winding;
use vectorcraft_doc::{ColorMode, ImageBlob, ImageObject, LineCap, StrokeAlign, StrokeLayer};
use vectorcraft_render::effects::stroke::{Dot, aligned_width, dash, dash_kept, is_closed, stroke_pieces};
use vectorcraft_render::effects::{MAX_THREE_D_MEMBERS, exports_three_d, settle_object_pieces, takes_three_d_art, three_d_document};

use super::super::colormgmt::{CMYK_BPC_WARNING, doc_cms};
use super::super::edit::{check_named_editable, selected_roots};
use super::super::effectcmd::draws_solids;
use super::super::flatten::in_clipping_path;
use super::super::oncanvas::{holding, stored_offset};
use super::super::textwrap_results::{fit_made_wraps, warn_dropped, with_dropped};
use super::common::{fix_ids, ids_json, in_knockout_group, is_mesh, keep_own_look, replace_with, roots_param, selected_of};
use super::envelope::{outline_of, rows_cols};
use super::{
    Color, Document, EngineError, EnvelopeKind, GradientMesh, MeshAppearance, Node, NodeId, NodeKind, Paint, Point, Result, Selection, Session,
    Value, bad, check_numbers, color_param, f64_or, f64_req, finite_numbers, gradient_sampler, json, live, object_param, ok, str_param, switch_or,
};

// ---------- Gradient mesh ----------

pub(super) fn mesh_create(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.create";
    let (rows, cols) = rows_cols(p, C, (4, 4))?;
    let app = match crate::cmd::recorded_text(p, "appearance", C)? {
        Some(a) => MeshAppearance::parse(a).ok_or_else(|| bad(C, "appearance must be flat|center|edge"))?,
        None => MeshAppearance::Flat,
    };
    let highlight = crate::cmd::number_in(p, "highlight", 100.0, (0.0, 100.0), C)?;
    let tol = crate::cmd::number_at_least(p, "tolerance", 0.0, 0.0, C)?;
    let at = match super::super::given(p, "at") {
        None => None,
        Some(v) => Some(finite_numbers(v).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(C, "`at` must be [x, y]"))?),
    };
    let (rows, cols) = if at.is_some() { (1, 1) } else { (rows, cols) };
    let settings = MeshCreate { rows, cols, app, highlight, at, tol };
    let roots = roots_param(s, p)?;
    check_named_editable(s, p, &roots, C)?;
    let global_edit = s.doc()?.global_edit.is_some();
    // Keep each object's refusal with its cause, which may be shared by other objects.
    let mut skipped = BTreeMap::new();
    let mut profile_warnings = Vec::new();
    let (direct_indices, propagation) = s.edit_with_mesh_creation("Create Gradient Mesh", settings, &roots, |d, sel| {
        let mut out = vec![];
        let mut indices = BTreeMap::new();
        let mut refused = None;
        let mut last_image_samples = None;
        for id in &roots {
            let Some(n) = d.node(*id).cloned() else { continue };
            let mut image_warnings = Vec::new();
            let made = if let NodeKind::Image(im) = &n.kind {
                if n.is_distorted_image() {
                    let e = super::super::xform::distorted_image_error(C, *id);
                    let status = "an image changed by Perspective Distort or Free Distort can't become a gradient mesh";
                    skipped.insert(*id, (e.to_string(), Some(status)));
                    refused.get_or_insert(e);
                    continue;
                }
                // An embedded image: the points take the picture's colours there.
                check_mesh_target(d, n.id)
                    .and_then(|()| image_mesh(d, im, n.extras().embedded_profile, (rows, cols), &mut last_image_samples))
                    .and_then(|(mut m, warnings)| {
                        image_warnings = warnings;
                        m.highlight(app, highlight);
                        settings.place_lines(m)
                    })
            } else {
                match mesh_outline(d, &n) {
                    Ok(Some(path)) => settings.path_mesh(d, &n, path, Affine::IDENTITY),
                    Ok(None) => continue,
                    Err(reason) => Err(reason),
                }
            };
            let (m, point) = match made {
                Ok(m) => m,
                Err(reason) => {
                    let e = bad(C, reason);
                    skipped.insert(*id, (e.to_string(), None));
                    refused.get_or_insert(e);
                    continue;
                }
            };
            if let Some(point) = point {
                indices.insert(*id, point);
            }
            let grid = global_edit.then(|| (NEXT_MESH_GRID.fetch_add(1, Ordering::Relaxed), Affine::IDENTITY));
            set_mesh(d.node_mut(*id).ok_or(EngineError::NoNode(*id))?, m, grid);
            out.push(*id);
            profile_warnings.extend(image_warnings);
        }
        if out.is_empty() {
            return Err(refused.unwrap_or_else(|| bad(C, "select a path, a compound path or an embedded image")));
        }
        sel.set(out.iter().copied());
        Ok(indices)
    })?;
    let ids = propagation.created_meshes;
    for id in &ids {
        skipped.remove(id);
    }
    let skipped: Vec<_> = roots
        .iter()
        .filter_map(|id| {
            if let Some(&reason) = propagation.mesh_refusals.get(id) {
                return Some((*id, bad(C, reason).to_string(), None));
            }
            skipped.remove(id).map(|(reason, status)| (*id, reason, status))
        })
        .collect();
    let index = ids.last().and_then(|id| propagation.mesh_indices.get(id).or_else(|| direct_indices.get(id)));
    let mut r = ids_json(&ids);
    if let Some(index) = index {
        r["index"] = json!(index);
    }
    let peer_warnings: Vec<_> = propagation.mesh_refusals.into_values().map(|reason| bad(C, reason).to_string()).collect();
    // The status bar shows profile warnings and each cause once, including refusals of peers outside the request.
    let mut seen = BTreeSet::new();
    let reasons: Vec<_> = profile_warnings
        .into_iter()
        .chain(skipped.iter().map(|(_, reason, status)| status.unwrap_or(reason)))
        .chain(peer_warnings.iter().map(String::as_str))
        .filter(|reason| seen.insert(*reason))
        .collect();
    if !reasons.is_empty() {
        r["warning"] = json!(reasons.join("; "));
        r["warningDetails"] = json!(reasons);
    }
    if !skipped.is_empty() {
        r["skipped"] = json!(skipped.iter().map(|(id, reason, _)| json!({"id": id.0, "reason": reason})).collect::<Vec<_>>());
    }
    Ok(r)
}

#[derive(Clone, Copy)]
pub(crate) struct MeshCreate {
    rows: u32,
    cols: u32,
    app: MeshAppearance,
    highlight: f64,
    at: Option<Point>,
    tol: f64,
}

static NEXT_MESH_GRID: AtomicU64 = AtomicU64::new(1);

const NO_MESH_OUTLINE: &str = "the path has no outline a gradient mesh can follow";

impl MeshCreate {
    /// Use the peer's outline and paint. Build in the model's frame so rotated peers
    /// have corresponding rows and columns, then map the click into the peer's frame.
    pub(crate) fn peer(self, d: &Document, n: &Node, placement: Affine) -> std::result::Result<(GradientMesh, Option<usize>), &'static str> {
        let path = mesh_outline(d, n)?.ok_or(NO_MESH_OUTLINE)?;
        self.path_mesh(d, n, path, placement)
    }

    fn path_mesh(
        self,
        d: &Document,
        n: &Node,
        mut path: PathData,
        placement: Affine,
    ) -> std::result::Result<(GradientMesh, Option<usize>), &'static str> {
        check_mesh_path(n, &path)?;
        let bounds = path.drawn_bounds(false);
        // The mesh builder can fall back to the outline's bounds. Keep lone anchors
        // out of that calculation as well as out of gradient sampling.
        path.subpaths.retain(|sp| sp.anchors.len() > 1);
        if placement != Affine::IDENTITY {
            path.transform(placement.inverse());
        }
        let Self { rows, cols, app, highlight, .. } = self;
        let mesh = match n.appearance.fill_paint() {
            Paint::Gradient(g) if g.contour().is_some() => return Err("a contour gradient cannot become a gradient mesh"),
            // Sample in the object's own coordinates, over the drawn bounds of its fill.
            Paint::Gradient(g) => bounds.and_then(|b| {
                let sample = gradient_sampler(&g, b, d);
                GradientMesh::for_path_shaded(&path, rows, cols, &|p| sample(placement * p), app, highlight)
            }),
            p => GradientMesh::for_path_painted(&path, rows, cols, &p, app, highlight),
        };
        let mut mesh = mesh.ok_or(NO_MESH_OUTLINE)?;
        let mut settings = self;
        if placement != Affine::IDENTITY {
            mesh.transform(placement);
            settings.at = self.at.map(|at| placement * at);
        }
        settings.place_lines(mesh)
    }

    fn place_lines(self, mut mesh: GradientMesh) -> std::result::Result<(GradientMesh, Option<usize>), &'static str> {
        let index = self.at.map(|p| mesh.add_lines_at(p, self.tol).ok_or("point is outside the object")).transpose()?;
        Ok((mesh, index))
    }
}

fn mesh_outline(d: &Document, n: &Node) -> std::result::Result<Option<PathData>, &'static str> {
    // A protected descendant can be a kind that ordinarily has no mesh outline.
    check_mesh_target(d, n.id)?;
    Ok(outline_of(n))
}

fn check_mesh_target(d: &Document, id: NodeId) -> std::result::Result<(), &'static str> {
    let Some(path) = d.index_path(id) else { return Ok(()) };
    for depth in (1..path.len()).rev() {
        let Some(ancestor) = d.node_at(&path[..depth]) else { continue };
        // A compound draws its immediate members' outlines as one shape.
        if depth + 1 == path.len() && matches!(ancestor.kind, NodeKind::Compound { .. }) {
            return Err("a compound path member can't become a gradient mesh: select the compound path or release it first");
        }
        // Redraws replace the generated subtree, including artwork wrapped in another group.
        if ancestor.extras().dimension.is_some() {
            return Err("artwork inside a live dimension can't become a gradient mesh");
        }
        if ancestor.extras().shaper.is_some() {
            // The source group is the first child. Shaper needs those paths' original outlines.
            if path[depth] == 0 && super::super::shaper::source_group(ancestor).is_some() {
                return Err("a Shaper source can't become a gradient mesh: remove the source from the Shaper group first");
            }
            return Err("generated Shaper artwork can't become a gradient mesh: expand the Shaper group first");
        }
    }
    Ok(())
}

pub(crate) fn set_mesh(n: &mut Node, mesh: GradientMesh, grid: Option<(u64, Affine)>) {
    let image = matches!(n.kind, NodeKind::Image(_));
    n.kind = NodeKind::Mesh(mesh);
    n.appearance = Default::default();
    n.bbox_angle = 0.0;
    if n.extras().graphic_style.is_some() || image || n.extras().mesh_grid != grid || n.extras().expanded_mesh_session.is_some() {
        let mut e = n.extras_mut();
        e.graphic_style = None;
        e.mesh_grid = grid;
        e.expanded_mesh_session = None;
        if image {
            e.pixelated = false;
            e.color_mask = None;
            e.colorize = None;
            e.colorize_overprint = false;
            e.colorize_opaque = false;
            e.colorize_clear_on_screen = false;
        }
    }
    n.drop_marks_of_other_kinds();
}

fn check_mesh_path(n: &Node, path: &PathData) -> std::result::Result<(), &'static str> {
    match has_multiple_drawable_subpaths(n, path) {
        Ok(false) => Ok(()),
        Ok(true) if matches!(n.kind, NodeKind::Compound { .. }) => Err("a compound path can't become a gradient mesh: release it first"),
        Ok(true) => Err("a path of several subpaths can't become a gradient mesh: release it first"),
        Err(DotCheckError::WorkLimit) => Err("the stroke dot overlap check reached its work limit"),
        Err(DotCheckError::Geometry) => Err("the stroke dot check couldn't determine which dots are visible"),
    }
}

#[derive(Debug, PartialEq)]
enum DotCheckError {
    WorkLimit,
    Geometry,
}

fn has_multiple_drawable_subpaths(n: &Node, path: &PathData) -> std::result::Result<bool, DotCheckError> {
    let rule = match &n.kind {
        NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
        _ => return Ok(false),
    };
    let mut count = path.subpaths.iter().filter(|sp| sp.anchors.len() > 1).take(2).count();
    if count == 2 {
        return Ok(true);
    }
    let mut dots = path.subpaths.iter().filter(|sp| sp.closed && sp.anchors.len() == 1).filter_map(|sp| sp.anchors.first());
    let Some(first) = dots.next() else { return Ok(false) };
    let strokes: Vec<_> = n.appearance.painted_strokes().filter(|st| stroke_can_paint_dot(st)).collect();
    if strokes.is_empty() {
        return Ok(false);
    }
    let mut look = DotLook::new(path, rule);
    for anchor in std::iter::once(first).chain(dots) {
        for (i, st) in strokes.iter().enumerate() {
            if look.shows_dot(i, st, anchor.p, path)? {
                count += 1;
                if count == 2 {
                    return Ok(true);
                }
                break;
            }
        }
    }
    Ok(false)
}

fn stroke_can_paint_dot(st: &StrokeLayer) -> bool {
    // Missing gradient stops can fall back to an opaque color. Only rule out stored transparent paint.
    st.width > 0.0
        && st.opacity > 0.0
        && matches!(st.cap, LineCap::Round | LineCap::Square)
        && !matches!(&st.paint, Paint::Gradient(g)
            if (!g.gradient.stops.is_empty() || g.has_freeform_points())
                && !crate::cmd::paint::gradient_has_positive_opacity(g))
}

/// Stroke and fill geometry shared by all closed one-anchor subpaths of a path.
struct DotLook {
    bp: BezPath,
    closed: bool,
    rule: FillRule,
    fill: Option<DotFill>,
    work: DotWork,
    /// The dash pattern's effect on a lone anchor is the same at every position.
    patterns: Vec<Option<DotPattern>>,
}

enum DotPattern {
    Solid,
    Dashed(Vec<Dot>),
    Uncertain,
}

impl DotLook {
    fn new(path: &PathData, rule: FillRule) -> Self {
        let bp = path.to_bezpath();
        DotLook { closed: is_closed(&bp), bp, rule, fill: None, work: DotWork::new(), patterns: vec![] }
    }

    /// Check whether a round or projecting cap paints at this closed one-anchor subpath.
    /// Invalid or too-fine dash patterns draw solid. A solid stroke with a width profile draws no dot.
    fn shows_dot(&mut self, i: usize, st: &StrokeLayer, at: Point, path: &PathData) -> std::result::Result<bool, DotCheckError> {
        let solid_dot = Dot { at: Point::ORIGIN, dir: Vec2::new(1.0, 0.0), t: 0.0, closed: self.closed };
        let pattern = if st.dash.is_some() {
            self.patterns.resize_with(self.patterns.len().max(i + 1), || None);
            self.patterns[i].get_or_insert_with(|| dot_pattern(&self.bp, st))
        } else {
            &DotPattern::Solid
        };
        let dots = match pattern {
            DotPattern::Solid if st.profile.is_some() => return Ok(false),
            DotPattern::Solid => std::slice::from_ref(&solid_dot),
            DotPattern::Dashed(dots) => dots,
            DotPattern::Uncertain => return Err(DotCheckError::Geometry),
        };
        // Use document stroke width so conversion is independent of the canvas zoom.
        let width = aligned_width(st, self.closed);
        for dot in dots {
            let (left, right) = st.profile.as_ref().map_or((1.0, 1.0), |p| st.profile_width_at(p, dot.t, dot.closed));
            let (left, right) = (left.max(0.0), right.max(0.0));
            let half = width * (left + right) / 4.0;
            let at = at + dot.at.to_vec2() + Vec2::new(dot.dir.y, -dot.dir.x) * (width * (left - right) / 4.0);
            if !half.is_finite() || !at.is_finite() {
                return Err(DotCheckError::Geometry);
            }
            if half <= 0.0 {
                continue;
            }
            if !self.closed || st.align == StrokeAlign::Center {
                return Ok(true);
            }
            let fill = self.fill.get_or_insert_with(|| DotFill::new(path, self.rule));
            let paint = (st.cap, st.align == StrokeAlign::Inside);
            if fill.shows(at, dot.dir, half, paint, self.rule, &self.work)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn dot_pattern(bp: &BezPath, st: &StrokeLayer) -> DotPattern {
    let Some(d) = &st.dash else { return DotPattern::Solid };
    // Walk the entire trimmed stroke for the solid fallback without emitting dashes or dots.
    if dash_kept(&stroke_pieces(bp, st).line, d, &|_| false).is_none() {
        return DotPattern::Solid;
    }
    // The pattern restarts on every subpath, so only dashes on a lone anchor can
    // contribute here. Store them relative to the origin for reuse at each anchor.
    let mut lone = BezPath::new();
    lone.move_to(Point::ORIGIN);
    lone.close_path();
    dash(&lone, d).map_or(DotPattern::Uncertain, |dashed| DotPattern::Dashed(dashed.dots))
}

enum DotFill {
    Empty,
    Edges(DotEdges),
    Invalid,
}

impl DotFill {
    fn new(path: &PathData, rule: FillRule) -> Self {
        // Exact coincident edges cancel in pairs for EvenOdd, or in opposite directions for NonZero.
        let mut counts = BTreeMap::new();
        for sp in path.subpaths.iter().filter(|sp| sp.anchors.len() > 1) {
            let mut fill = BezPath::new();
            sp.to_bezpath_into(&mut fill);
            if !sp.closed {
                fill.close_path();
            }
            if !fill.is_finite() {
                return Self::Invalid;
            }
            for seg in without_retraces(&fill) {
                let (forward, reverse) = (edge_key(seg), edge_key(seg.reverse()));
                let (key, seg, sign) = if forward <= reverse { (forward, seg, 1) } else { (reverse, seg.reverse(), -1) };
                counts.entry(key).or_insert((seg, 0_i64)).1 += sign;
            }
        }
        let mut edges: Vec<_> = counts
            .into_values()
            .filter(|&(_, count)| match rule {
                FillRule::NonZero => count != 0,
                FillRule::EvenOdd => count % 2 != 0,
            })
            .map(|(seg, count)| {
                // Recover the curve after cancellation since the rounded control can depend on direction.
                let seg = restore_quadratic(seg);
                DotEdge { bounds: edge_bounds(seg), seg, count }
            })
            .collect();
        if edges.is_empty() { Self::Empty } else { Self::Edges(DotEdges::build(&mut edges)) }
    }

    fn shows(
        &self,
        at: Point,
        dir: Vec2,
        half: f64,
        paint: (LineCap, bool),
        rule: FillRule,
        work: &DotWork,
    ) -> std::result::Result<bool, DotCheckError> {
        let (cap, inside) = paint;
        let edges = match self {
            Self::Invalid => return Err(DotCheckError::Geometry),
            Self::Empty => return Ok(!inside),
            Self::Edges(edges) => edges,
        };
        let square = cap == LineCap::Square;
        let reach = if square { half * (dir.x.abs() + dir.y.abs()) } else { half };
        let bounds = Rect::new(at.x - reach, at.y - reach, at.x + reach, at.y + reach);
        if !bounds.is_finite() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return Err(DotCheckError::Geometry);
        }
        if !meets_cap(edges.bounds, bounds) {
            return Ok(!inside);
        }
        let rotate = if square { Affine::new([dir.x, -dir.y, dir.y, dir.x, 0.0, 0.0]) } else { Affine::IDENTITY };
        // Only painted regions count. An internal contour or a retraced edge can have the
        // same fill on both sides, so reaching an edge alone is insufficient.
        let translate = Affine::translate(-at.to_vec2());
        let filled = |q| -> std::result::Result<bool, DotCheckError> {
            let winding = edges.winding(q, translate, work);
            work.check()?;
            Ok(match rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => winding % 2 != 0,
            })
        };
        let curves = edges.cap_curves(bounds, at, rotate, work)?;
        // Extrema also separate the branches of a self-intersecting cubic.
        let curves: Vec<_> = curves
            .into_iter()
            .flat_map(|curve| curve.extrema_ranges().into_iter().map(move |range| curve.subsegment(range)))
            .take_while(|_| work.spend())
            .filter(|&curve| cap_interior(curve, half, square).is_some())
            .collect();
        work.check()?;
        let mut indexed: Vec<_> = curves.iter().map(|&seg| DotEdge { bounds: edge_bounds(seg), seg, count: 1 }).collect();
        let local_edges = (!indexed.is_empty()).then(|| DotEdges::build(&mut indexed));
        // Keep the cap's center at the origin for winding. Adding its document
        // coordinates to a probe can round a narrow region back onto its boundary.
        let back = rotate.inverse();
        let mut inconclusive = false;
        let mut probe = |curve: PathSeg| -> std::result::Result<bool, DotCheckError> {
            work.spend_checked()?;
            let Some(t) = cap_interior(curve, half, square) else { return Ok(false) };
            let q = curve.eval(t);
            // Partition axial chords at outline crossings so the probes sample the regions
            // between nearby boundaries instead of relying on a fixed offset from an edge.
            for (horizontal, sign) in [(true, 1.0), (true, -1.0), (false, 1.0), (false, -1.0)] {
                let across = if horizontal { q.y } else { q.x };
                let reach = if square { half } else { half * (1.0 - (across / half).powi(2)).max(0.0).sqrt() };
                let chord = if horizontal { Line::new(q, Point::new(sign * reach, across)) } else { Line::new(q, Point::new(across, sign * reach)) };
                let mut times = vec![0.0, 1.0];
                if let Some(index) = &local_edges {
                    let mut crossings = Ok(());
                    index.any_edge(ParamCurveExtrema::bounding_box(&chord), work, &mut |other| {
                        crossings = edge_crossings(PathSeg::Line(chord), other, half, square, &mut times, work);
                        crossings.is_err()
                    });
                    work.check()?;
                    crossings?;
                }
                times.retain(|t| t.is_finite() && (0.0..=1.0).contains(t));
                times.sort_by(f64::total_cmp);
                times.dedup();
                for pair in times.windows(2) {
                    work.spend_checked()?;
                    let p = chord.eval(pair[0] * 0.5 + pair[1] * 0.5);
                    let (start, end) = (chord.eval(pair[0]), chord.eval(pair[1]));
                    // A sample rounded onto a boundary cannot classify the interval.
                    if start != end && (p == start || p == end) {
                        inconclusive = true;
                        continue;
                    }
                    let norm = if square { p.x.abs().max(p.y.abs()) } else { p.x.hypot(p.y) };
                    if norm < half && filled(back * p)? == inside {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        };
        for &curve in &curves {
            let mut times = vec![0.0, 1.0];
            if let Some(index) = &local_edges {
                let mut crossings = Ok(());
                index.any_edge(edge_bounds(curve), work, &mut |other| {
                    crossings = if curve == other { Ok(()) } else { edge_crossings(curve, other, half, square, &mut times, work) };
                    crossings.is_err()
                });
                work.check()?;
                crossings?;
            }
            times.retain(|t| t.is_finite() && (0.0..=1.0).contains(t));
            times.sort_by(f64::total_cmp);
            times.dedup();
            for pair in times.windows(2) {
                if probe(curve.subsegment(pair[0]..pair[1]))? {
                    return Ok(true);
                }
            }
        }
        if inside == filled(Point::ORIGIN)? {
            Ok(true)
        } else if inconclusive {
            Err(DotCheckError::Geometry)
        } else {
            Ok(false)
        }
    }
}

/// Anchor paths store quadratics as cubics. Recover a quadratic when it
/// reproduces both stored cubic controls, before translating the outline.
fn restore_quadratic(seg: PathSeg) -> PathSeg {
    let PathSeg::Cubic(cubic) = seg else { return seg };
    let from_start = cubic.p0 + (cubic.p1 - cubic.p0) * 1.5;
    let from_end = cubic.p3 + (cubic.p2 - cubic.p3) * 1.5;
    [from_start, from_end]
        .into_iter()
        .map(|control| QuadBez::new(cubic.p0, control, cubic.p3))
        .find(|quad| quad.raise() == cubic)
        .map_or(seg, PathSeg::Quad)
}

/// Shorten consecutive straight segments that double back, including across the closing seam.
fn without_retraces(fill: &BezPath) -> VecDeque<PathSeg> {
    let mut segments = VecDeque::new();
    for seg in fill.segments().filter(craft_geom::bez::has_length) {
        push_without_retrace(&mut segments, seg);
    }
    // A shortened seam edge may now double back at either end. Feed it through the
    // same reduction at the back before checking the seam again.
    while segments.len() > 1
        && let Some(seg) = segments.back().zip(segments.front()).and_then(|(&last, &first)| shorten_retrace(last, first))
    {
        segments.pop_front();
        segments.pop_back();
        push_without_retrace(&mut segments, seg);
    }
    segments
}

fn push_without_retrace(segments: &mut VecDeque<PathSeg>, mut seg: PathSeg) {
    while let Some(shorter) = segments.back().and_then(|&prev| shorten_retrace(prev, seg)) {
        segments.pop_back();
        seg = shorter;
    }
    if craft_geom::bez::has_length(&seg) {
        segments.push_back(seg);
    }
}

fn shorten_retrace(prev: PathSeg, next: PathSeg) -> Option<PathSeg> {
    let (PathSeg::Line(prev), PathSeg::Line(next)) = (prev, next) else { return None };
    let (a, b, c) = (prev.p0, prev.p1, next.p1);
    let turns_back = b.x < a.x.min(c.x) || b.x > a.x.max(c.x) || b.y < a.y.min(c.y) || b.y > a.y.max(c.y);
    (b == next.p0 && turns_back && exactly_collinear(a, b, c)).then(|| PathSeg::Line(Line::new(a, c)))
}

/// Split at crossings before testing fill: an edge can be internal on just part of its length.
fn edge_crossings(
    seg: PathSeg,
    other: PathSeg,
    half: f64,
    square: bool,
    times: &mut Vec<f64>,
    work: &DotWork,
) -> std::result::Result<(), DotCheckError> {
    work.spend_checked()?;
    if !meets_cap(edge_bounds(seg), edge_bounds(other)) {
        return Ok(());
    }
    if let (PathSeg::Line(a), PathSeg::Line(b)) = (seg, other) {
        let (u, v, delta) = (a.p1 - a.p0, b.p1 - b.p0, b.p0 - a.p0);
        let scale = u.x.abs().max(u.y.abs()).max(v.x.abs()).max(v.y.abs()).max(delta.x.abs()).max(delta.y.abs());
        if !scale.is_finite() || scale == 0.0 {
            return Err(DotCheckError::Geometry);
        }
        let (u, v, delta) = (u / scale, v / scale, delta / scale);
        let det = u.cross(v);
        if det != 0.0 {
            let (t, other_t) = (delta.cross(v) / det, delta.cross(u) / det);
            if (0.0..=1.0).contains(&other_t) {
                times.push(t);
            }
        } else if delta.cross(u) == 0.0 {
            // Partial straight overlaps can also change winding at either endpoint.
            let along = |p: Point| {
                if u.x.abs() >= u.y.abs() { (p.x - a.p0.x) / (a.p1.x - a.p0.x) } else { (p.y - a.p0.y) / (a.p1.y - a.p0.y) }
            };
            times.extend([along(b.p0), along(b.p1)]);
        }
    } else if let PathSeg::Line(line) = other {
        times.extend(seg.intersect_line(line).into_iter().map(|hit| hit.segment_t));
    } else if let PathSeg::Line(line) = seg {
        times.extend(other.intersect_line(line).into_iter().map(|hit| hit.line_t));
    } else {
        // Bound each curved crossing by parameter intervals. Keep both ends of the interval,
        // so the probes cover both sides of the crossing as well as its numerical uncertainty.
        let mut pending = vec![(seg, other, 0.0, 1.0, 0_u32)];
        let mut pair_budget = 4096;
        while let Some((a, b, lo, hi, depth)) = pending.pop() {
            work.spend_checked()?;
            if pair_budget == 0 {
                return Err(DotCheckError::WorkLimit);
            }
            pair_budget -= 1;
            let (ab, bb) = (ParamCurveExtrema::bounding_box(&a), ParamCurveExtrema::bounding_box(&b));
            if !ab.is_finite() || !bb.is_finite() {
                return Err(DotCheckError::Geometry);
            }
            if !meets_cap(ab, bb) {
                continue;
            }
            let overlap = ab.intersect(bb);
            let nearest = Point::new(0.0_f64.clamp(overlap.x0, overlap.x1), 0.0_f64.clamp(overlap.y0, overlap.y1));
            let norm = if square { nearest.x.abs().max(nearest.y.abs()) } else { nearest.x.hypot(nearest.y) };
            if norm >= half {
                continue;
            }
            if depth == 104 {
                times.extend([lo, lo * 0.5 + hi * 0.5, hi]);
                continue;
            }
            if ab.width().max(ab.height()) >= bb.width().max(bb.height()) {
                let mid = lo * 0.5 + hi * 0.5;
                pending.push((a.subsegment(0.0..0.5), b, lo, mid, depth + 1));
                pending.push((a.subsegment(0.5..1.0), b, mid, hi, depth + 1));
            } else {
                pending.push((a, b.subsegment(0.0..0.5), lo, hi, depth + 1));
                pending.push((a, b.subsegment(0.5..1.0), lo, hi, depth + 1));
            }
        }
    }
    Ok(())
}

fn edge_points(seg: PathSeg) -> ([Point; 4], usize) {
    match seg {
        PathSeg::Line(l) => ([l.p0, l.p1, l.p1, l.p1], 2),
        PathSeg::Quad(q) => ([q.p0, q.p1, q.p2, q.p2], 3),
        PathSeg::Cubic(c) => ([c.p0, c.p1, c.p2, c.p3], 4),
    }
}

fn edge_key(seg: PathSeg) -> (usize, [[u64; 2]; 4]) {
    let (points, len) = edge_points(seg);
    (len, points.map(point_key))
}

fn coordinate_key(v: f64) -> u64 {
    if v == 0.0 { 0 } else { v.to_bits() }
}

fn point_key(p: Point) -> [u64; 2] {
    [p.x, p.y].map(coordinate_key)
}

fn edge_bounds(seg: PathSeg) -> Rect {
    let ([a, b, c, d], _) = edge_points(seg);
    Rect::from_points(a, b).union(Rect::from_points(c, d))
}

fn exactly_collinear(a: Point, b: Point, c: Point) -> bool {
    if a == b || a == c || b == c || (a.x == b.x && b.x == c.x) || (a.y == b.y && b.y == c.y) {
        return true;
    }
    let (u, v) = (b - a, c - a);
    // Check the rounding error of each subtraction. The magnitude bounds keep both products
    // and their fused-multiply-add residuals away from overflow and underflow.
    let exact = |x: f64, y: f64, d: f64| {
        let recovered = if x.abs() >= y.abs() { x - d == y } else { y + d == x };
        recovered && (1e-130..=1e130).contains(&d.abs())
    };
    if !(exact(b.x, a.x, u.x) && exact(b.y, a.y, u.y) && exact(c.x, a.x, v.x) && exact(c.y, a.y, v.y)) {
        return false;
    }
    let p = u.x * v.y;
    p == u.y * v.x && u.x.mul_add(v.y, -p) == u.y.mul_add(v.x, -p)
}

/// Include touching boxes. The cap test uses local coordinates to decide whether the edge enters it.
fn meets_cap(edge: Rect, cap: Rect) -> bool {
    edge.x0 <= cap.x1 && edge.x1 >= cap.x0 && edge.y0 <= cap.y1 && edge.y1 >= cap.y0
}

/// Find a point strictly inside the cap. Square-side roots partition a curve into
/// intervals whose midpoints distinguish a tangent from even a narrow crossing.
fn cap_interior(seg: PathSeg, half: f64, square: bool) -> Option<f64> {
    let norm = |p: Point| if square { p.x.abs().max(p.y.abs()) } else { p.x.hypot(p.y) };
    if !square {
        let t = seg.nearest(Point::ORIGIN, 1e-12).t;
        let t = (norm(seg.eval(t)) < half).then_some(t)?;
        // A nearest endpoint can be a corner whose filled wedge misses every axial probe.
        // Move along the edge while staying strictly inside the cap before probing its sides.
        if t == 0.0 || t == 1.0 {
            let mut inner = 0.5;
            #[allow(clippy::while_float, reason = "each pass halves the way to `t` (0 or 1), which it reaches within 1,100 passes")]
            while inner != t {
                if norm(seg.eval(inner)) < half {
                    return Some(inner);
                }
                inner = t * 0.5 + inner * 0.5;
            }
        }
        return Some(t);
    }
    let mut extrema = vec![0.0];
    extrema.extend(seg.extrema());
    extrema.push(1.0);
    let mut times = extrema.clone();
    let coordinates: [fn(Point) -> f64; 2] = [|p| p.x, |p| p.y];
    for pair in extrema.windows(2) {
        for coordinate in coordinates {
            for side in [-half, half] {
                times.extend(cap_side_time(seg, [pair[0], pair[1]], coordinate, side));
            }
        }
    }
    times.sort_by(f64::total_cmp);
    times.windows(2).map(|pair| pair[0] * 0.5 + pair[1] * 0.5).find(|&t| norm(seg.eval(t)) < half)
}

/// Find a square-side crossing on an interval monotonic in that coordinate.
/// Nearly quadratic cubics can lose real roots when solved in polynomial form.
fn cap_side_time(seg: PathSeg, [mut lo, mut hi]: [f64; 2], coordinate: fn(Point) -> f64, side: f64) -> Option<f64> {
    let (a, b) = (coordinate(seg.eval(lo)), coordinate(seg.eval(hi)));
    if !(a.min(b) < side && side < a.max(b)) {
        return None;
    }
    if matches!(seg, PathSeg::Line(_)) {
        return Some(lo + (hi - lo) * ((side - a) / (b - a)));
    }
    let increasing = b > a;
    for _ in 0..54 {
        let mid = 0.5 * (lo + hi);
        if (coordinate(seg.eval(mid)) < side) == increasing {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(0.5 * (lo + hi))
}

#[derive(Clone, Copy)]
struct DotEdge {
    bounds: Rect,
    seg: PathSeg,
    count: i64,
}

/// One budget covers index traversal, winding queries, probes and crossing subdivision.
struct DotWork(std::cell::Cell<usize>);

impl DotWork {
    fn new() -> Self {
        Self(std::cell::Cell::new(65_536))
    }

    fn spend(&self) -> bool {
        let left = self.0.get();
        self.0.set(left.saturating_sub(1));
        left != 0
    }

    fn spend_checked(&self) -> std::result::Result<(), DotCheckError> {
        self.spend().then_some(()).ok_or(DotCheckError::WorkLimit)
    }

    fn check(&self) -> std::result::Result<(), DotCheckError> {
        if self.0.get() == 0 { Err(DotCheckError::WorkLimit) } else { Ok(()) }
    }
}

/// Index the outline once for both cap overlap and horizontal winding queries.
struct DotEdges {
    bounds: Rect,
    children: Option<Box<[DotEdges; 2]>>,
    edges: Vec<DotEdge>,
}

impl DotEdges {
    fn build(edges: &mut [DotEdge]) -> Self {
        let bounds = edges.iter().fold(edges[0].bounds, |acc, e| acc.union(e.bounds));
        if edges.len() <= 8 {
            return Self { bounds, children: None, edges: edges.to_vec() };
        }
        let across = bounds.width() > bounds.height();
        let center = |e: &DotEdge| {
            if across { e.bounds.x0 * 0.5 + e.bounds.x1 * 0.5 } else { e.bounds.y0 * 0.5 + e.bounds.y1 * 0.5 }
        };
        let mid = edges.len() / 2;
        edges.select_nth_unstable_by(mid, |a, b| center(a).total_cmp(&center(b)));
        let (left, right) = edges.split_at_mut(mid);
        Self { bounds, children: Some(Box::new([Self::build(left), Self::build(right)])), edges: vec![] }
    }

    fn any_edge(&self, cap: Rect, work: &DotWork, test: &mut impl FnMut(PathSeg) -> bool) -> bool {
        if !work.spend() {
            return true;
        }
        meets_cap(self.bounds, cap)
            && match &self.children {
                Some(children) => children.iter().any(|child| child.any_edge(cap, work, test)),
                None => self.edges.iter().any(|e| !work.spend() || (meets_cap(e.bounds, cap) && test(e.seg))),
            }
    }

    fn cap_curves(&self, bounds: Rect, at: Point, rotate: Affine, work: &DotWork) -> std::result::Result<Vec<PathSeg>, DotCheckError> {
        let mut curves = vec![];
        let mut x = BTreeMap::new();
        let mut y = BTreeMap::new();
        let mut points = BTreeMap::new();
        let translate = Affine::translate(-at.to_vec2());
        // A collapsed coordinate can hide a whole region between two edges. Check
        // translation by axis and rotation by point before probing the cap's interior.
        let mut collapsed = false;
        self.any_edge(bounds, work, &mut |seg| {
            let (controls, len) = edge_points(seg);
            collapsed = controls[..len].iter().any(|&p| {
                let moved = translate * p;
                let turned = rotate * moved;
                !turned.is_finite()
                    || x.insert(coordinate_key(moved.x), p.x).is_some_and(|old| old != p.x)
                    || y.insert(coordinate_key(moved.y), p.y).is_some_and(|old| old != p.y)
                    || points.insert(point_key(turned), p).is_some_and(|old| old != p)
            });
            curves.push(rotate * (translate * seg));
            collapsed
        });
        work.check()?;
        if collapsed { Err(DotCheckError::Geometry) } else { Ok(curves) }
    }

    fn winding(&self, at: Point, translate: Affine, work: &DotWork) -> i64 {
        if !work.spend() {
            return 0;
        }
        let [_, _, _, _, dx, dy] = translate.as_coeffs();
        let crosses_ray = |b: Rect| b.x0 + dx <= at.x && b.y0 + dy <= at.y && at.y <= b.y1 + dy;
        if !crosses_ray(self.bounds) {
            return 0;
        }
        match &self.children {
            Some(children) => children.iter().map(|child| child.winding(at, translate, work)).sum(),
            None => self
                .edges
                .iter()
                .take_while(|_| work.spend())
                .filter(|e| crosses_ray(e.bounds))
                .map(|e| i64::from(exact_segment_winding(translate * e.seg, at)) * e.count)
                .sum(),
        }
    }
}

/// Create Gradient Mesh on an embedded image: a `rows` × `cols` mesh over the picture's rectangle
/// (placed with the image's transform), each point taking the average colour and opacity of the
/// area around it. A CMYK image's points take its ink amounts as CMYK colors. Other images' points
/// take their RGB pixels, which a CMYK document separates through its color settings. Linked
/// images are refused because the command requires an embedded image.
fn image_mesh(
    d: &Document,
    im: &ImageObject,
    embedded_profile: bool,
    (rows, cols): (u32, u32),
    last_samples: &mut Option<PreparedImageMesh>,
) -> std::result::Result<(GradientMesh, Vec<&'static str>), &'static str> {
    if im.link.is_some() {
        return Err("a linked image can't become a gradient mesh: embed it first");
    }
    let xf = im.xf.as_coeffs();
    if im.width == 0 || im.height == 0 || !xf.iter().all(|k| k.is_finite()) {
        return Err("the image has no usable size or position");
    }
    let blob = d.images.get(&im.key).ok_or("the image's pixels can't be read")?;
    let (w, h) = (im.width as f64, im.height as f64);
    let at = |u: f64, v: f64| im.xf * Point::new(u * w, v * h);
    if ![at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0)].iter().all(|p| p.x.abs() < 1e15 && p.y.abs() < 1e15) {
        return Err("the image has no usable size or position");
    }
    // Grid dimensions and destination stay fixed during the command. Keep one grid for repeated
    // placements, whose transforms are applied below. The profile choice can affect the warning.
    if last_samples.as_ref().is_some_and(|last| last.key != im.key || last.embedded_profile != embedded_profile) {
        *last_samples = None;
    }
    let prepared = last_samples.get_or_insert_with(|| PreparedImageMesh {
        key: im.key.clone(),
        embedded_profile,
        samples: image_mesh_samples(d, blob, embedded_profile, rows, cols),
    });
    let (samples, warnings) = prepared.samples.as_ref().map_err(|&why| why)?;
    let cols_n = cols as usize + 1;
    let steps = |n: u32| (0..=n).map(|i| i as f64 / n as f64).collect::<Vec<_>>();
    let mesh = GradientMesh::from_grid(&steps(cols), &steps(rows), &at, &|r, c, _| samples[r * cols_n + c]);
    Ok((mesh, warnings.clone()))
}

type ImageMeshSamples = (Vec<(Color, f32)>, Vec<&'static str>);

struct PreparedImageMesh {
    key: String,
    embedded_profile: bool,
    samples: std::result::Result<ImageMeshSamples, &'static str>,
}

fn image_mesh_samples(
    d: &Document,
    blob: &ImageBlob,
    embedded_profile: bool,
    rows: u32,
    cols: u32,
) -> std::result::Result<ImageMeshSamples, &'static str> {
    const UNREADABLE: &str = "the image's pixels can't be read";
    const NO_MEMORY: &str = "there isn't enough memory for the image's inks";
    const RECOVERED: &str = "The image's inks couldn't be read. The mesh uses the recovered RGB pixels.";
    let unit = |v| f32::from(v) / 255.0;
    let (ink_grid, recovered) = match blob.grid_cmyk_samples(rows, cols) {
        Ok(grid) => (grid, false),
        // RGB points in place of the inks would be stored in the document.
        Err(TooLarge::MESSAGE) => return Err(NO_MEMORY),
        Err(_) => (None, true),
    };
    if let Some(grid) = ink_grid {
        // A CMYK document already shows the image's inks through its own profile.
        let own = embedded_profile && d.color_mode != ColorMode::Cmyk;
        let warning = own.then(|| blob.cmyk_icc_profile()).flatten().and_then(|profile| {
            let cms = doc_cms(d);
            let same = cms.cmyk_icc_bytes().is_ok_and(|document| vectorcraft_color::cms::same_cmyk_profile(&profile, &document));
            (!same && cms.with_cmyk_icc(&profile).is_ok())
                .then_some("The mesh uses the document's CMYK profile. Keeping the image's inks may change how its colors look.")
        });
        return Ok((grid.into_iter().map(|([c, m, y, k], alpha)| (Color::cmyk(c, m, y, k), alpha)).collect(), warning.into_iter().collect()));
    }
    if d.color_mode == ColorMode::Rgb {
        let (grid, working) = blob.grid_samples_rgb8_for_working(rows, cols).ok_or(UNREADABLE)?;
        let space = super::super::colormgmt::ImageSampleSpace::from_working(working);
        return Ok((
            grid.into_iter().map(|[r, g, b, alpha]| (space.color([r, g, b].map(unit)), unit(alpha))).collect(),
            recovered.then_some(RECOVERED).into_iter().collect(),
        ));
    }
    let (grid, profile, model) = blob.grid_samples_with_profile(rows, cols).ok_or(UNREADABLE)?;
    let cms = doc_cms(d);
    let intent = cms.settings().intent;
    let source =
        profile.as_deref().filter(|_| !recovered).and_then(|bytes| IccProfile::from_bytes(None, bytes).ok()).filter(|source| source.kind == model);
    let mut fallback = profile.is_some() && source.is_none() && !recovered;
    let mut bpc_skipped = false;
    let samples = grid
        .into_iter()
        .map(|(rgb, alpha)| {
            let profiled = source.as_ref().and_then(|source| {
                let values = if model == ProfileKind::Gray { &rgb[..1] } else { &rgb[..] };
                if let Some(separated) =
                    cms.profile_to_cmyk_with_status(source, values, intent).filter(|(inks, _)| inks.iter().all(|v| v.is_finite()))
                {
                    return Some(separated);
                }
                fallback = true;
                source
                    .to_srgb_into(values, intent)
                    .filter(|rgb| rgb.iter().all(|v| v.is_finite()))
                    .map(|rgb| cms.assumed_srgb_to_cmyk_with_status(rgb, intent))
            });
            let ([c, m, y, k], skipped) = profiled.unwrap_or_else(|| cms.assumed_srgb_to_cmyk_with_status(rgb, intent));
            bpc_skipped |= skipped;
            (Color::cmyk(c, m, y, k), alpha)
        })
        .collect();
    let warning = if recovered {
        Some(RECOVERED)
    } else {
        fallback.then_some("The image's color profile couldn't be used directly. Its colors were separated through sRGB.")
    };
    Ok((samples, warning.into_iter().chain(bpc_skipped.then_some(CMYK_BPC_WARNING)).collect()))
}

/// Fail an edit of points of the objects `ids` if their bounds or any grid point or handle end
/// lie outside the canvas's coordinate range or are not finite. The bounds can miss interior grid points.
/// `Session::edit` checks the selected objects alone, and a command can name others. The edits of a
/// top object's outline check its points themselves ([`check_outline_points`]).
pub(super) fn check_edited_mesh_bounds(d: &Document, ids: &[NodeId], cmd: &str) -> Result<()> {
    let grids_in_range = ids.iter().filter_map(|id| d.node(*id)).all(|n| match &n.kind {
        NodeKind::Mesh(m) => m.points.iter().all(|q| in_range(q.p) && q.handles.iter().all(|h| in_range(q.p + *h))),
        NodeKind::Envelope { kind, .. } => match &**kind {
            EnvelopeKind::Mesh { points, handles, .. } => {
                points.iter().copied().all(in_range) && points.iter().zip(handles).all(|(p, hs)| hs.iter().all(|h| in_range(*p + *h)))
            }
            _ => true,
        },
        _ => true,
    });
    if !grids_in_range || !crate::sanity::objects_in_range(d, ids) {
        return Err(out_of_range(cmd));
    }
    Ok(())
}

/// Is `p` finite and inside the canvas's coordinate range?
fn in_range(p: Point) -> bool {
    let limit = crate::coord_limit();
    p.x.abs() <= limit && p.y.abs() <= limit
}

fn out_of_range(cmd: &str) -> EngineError {
    bad(cmd, format!("coordinate out of range (limit ±{} pt)", crate::coord_limit()))
}

/// The anchors and handle ends ([`live::outline_handles`]) of a top object's outline `path` that
/// are not [`in_range`], by the anchor's number and `None` for the anchor or its handle's number.
fn far_outline_points(path: &PathData) -> BTreeMap<(usize, Option<usize>), Point> {
    let mut far = BTreeMap::new();
    let anchors = path.subpaths.iter().flat_map(|sp| sp.anchors.iter().enumerate().map(move |(i, a)| (live::outline_handles(sp, i), a)));
    for (number, ([to_next, to_previous, ..], a)) in anchors.enumerate() {
        let ends = [(Some(0), a.h_out, to_next != Vec2::ZERO), (Some(1), a.h_in, to_previous != Vec2::ZERO)];
        let points = std::iter::once((None, a.p, true)).chain(ends);
        far.extend(points.filter(|(_, p, there)| *there && !in_range(*p)).map(|(handle, p, _)| ((number, handle), p)));
    }
    far
}

/// Fail an edit that puts an anchor or handle end of a top object's outline `path` outside the
/// canvas's coordinate range: the curve's bounds can miss a handle end. The points that were
/// outside `before` it ([`far_outline_points`]), as a path's handles can be, may stay there.
fn check_outline_points(path: &PathData, before: &BTreeMap<(usize, Option<usize>), Point>, cmd: &str) -> Result<()> {
    let stayed = far_outline_points(path).iter().all(|(of, p)| before.get(of) == Some(p));
    if stayed { Ok(()) } else { Err(out_of_range(cmd)) }
}

/// Run `f` on the gradient mesh `p.id` (one undo step `label`); with `envelopes`, a mesh
/// envelope's grid too (see [`edit_grid`]).
fn with_mesh<T>(s: &mut Session, p: &Value, cmd: &str, label: &str, envelopes: bool, f: impl FnOnce(&mut GradientMesh) -> Result<T>) -> Result<T> {
    let id = object_param(p, "id", cmd)?.ok_or_else(|| bad(cmd, "missing `id`"))?;
    s.edit(label, move |d, _| {
        let result = edit_grid(d, id, cmd, envelopes, f)?;
        check_edited_mesh_bounds(d, &[id], cmd)?;
        Ok(result)
    })
}

/// The grid an edit of envelope `n`'s points starts from: a mesh envelope's own grid, or a warp's
/// grid ([`live::warp_grid`]), which the edit turns into a mesh envelope. An error while its contents
/// are edited. `None` for other nodes.
pub(super) fn envelope_edit_grid(n: &Node, cmd: &str) -> Option<Result<GradientMesh>> {
    let NodeKind::Envelope { kind, editing, .. } = &n.kind else { return None };
    match &**kind {
        EnvelopeKind::Mesh { .. } | EnvelopeKind::Warp { .. } if *editing => Some(Err(contents_edited(cmd))),
        EnvelopeKind::Mesh { rows, cols, points, handles } => {
            Some(live::envelope_grid(*rows, *cols, points, handles).ok_or_else(|| bad(cmd, "the envelope's mesh is malformed")))
        }
        EnvelopeKind::Warp { .. } => {
            Some(live::warp_grid(n).ok_or_else(|| bad(cmd, "this warp's points can't be edited: use Reset with Mesh first")))
        }
        EnvelopeKind::TopObject { .. } => None,
    }
}

/// The mesh envelope kind of grid `m`, with its points' handles.
pub(super) fn mesh_envelope(m: &GradientMesh) -> EnvelopeKind {
    EnvelopeKind::Mesh {
        rows: m.rows,
        cols: m.cols,
        points: m.points.iter().map(|q| q.p).collect(),
        handles: m.points.iter().map(|q| q.handles).collect(),
    }
}

/// Does placing point `index` of warp envelope `id` of `d`, or that point's `handle` end, at `q`
/// leave it where it is? Such a placement is no edit. `false` for other objects and for an index
/// out of range, whose edits run as before.
pub(super) fn warp_point_stays(d: &Document, id: NodeId, index: usize, handle: Option<usize>, q: Point, cmd: &str) -> Result<bool> {
    let Some(n) = d.node(id).filter(|n| matches!(&n.kind, NodeKind::Envelope { kind, .. } if matches!(**kind, EnvelopeKind::Warp { .. }))) else {
        return Ok(false);
    };
    let grid = envelope_grid_to_edit(n, cmd, true)?;
    Ok(grid.points.get(index).is_some_and(|pt| match handle {
        // The caller sends a handle's end as point plus handle; `q - p` can round away from it.
        Some(h) => pt.handles.get(h).is_some_and(|v| pt.p + *v == q),
        None => pt.p == q,
    }))
}

/// The grid of envelope `n` that [`edit_grid`] edits (only `envelopes`), or the error it fails with.
fn envelope_grid_to_edit(n: &Node, cmd: &str, envelopes: bool) -> Result<GradientMesh> {
    match envelope_edit_grid(n, cmd).filter(|_| envelopes) {
        Some(grid) => grid,
        None => Err(bad(cmd, if envelopes { "not a gradient mesh or mesh envelope" } else { "not a gradient mesh" })),
    }
}

/// The grid of mesh `id` of `d` that [`edit_grid`] edits, as it is now.
fn grid_to_edit(d: &Document, id: NodeId, cmd: &str, envelopes: bool) -> Result<GradientMesh> {
    match d.node(id) {
        Some(Node { kind: NodeKind::Mesh(m), .. }) => Ok(m.clone()),
        Some(n) => envelope_grid_to_edit(n, cmd, envelopes),
        None => Err(EngineError::NoNode(id)),
    }
}

/// Run `f` on the gradient mesh `id` of `d`; with `envelopes`, a warp or mesh envelope's grid too
/// (see [`edit_node`]).
fn edit_grid<T>(d: &mut Document, id: NodeId, cmd: &str, envelopes: bool, f: impl FnOnce(&mut GradientMesh) -> Result<T>) -> Result<T> {
    edit_node(d.node_mut(id).ok_or(EngineError::NoNode(id))?, cmd, envelopes, f)
}

/// [`edit_grid`] on a node: with `envelopes`, a warp or mesh envelope's grid
/// ([`envelope_edit_grid`]) is edited too, and its points and handles are written back as a mesh
/// envelope (editing fills in the handles, and makes a warp a mesh envelope).
fn edit_node<T>(n: &mut Node, cmd: &str, envelopes: bool, f: impl FnOnce(&mut GradientMesh) -> Result<T>) -> Result<T> {
    if let NodeKind::Mesh(m) = &mut n.kind {
        let dimensions = (m.rows, m.cols);
        let result = f(m)?;
        if (m.rows, m.cols) != dimensions && n.extras().mesh_grid.is_some() {
            n.extras_mut().mesh_grid = None;
        }
        return Ok(result);
    }
    let start = envelope_grid_to_edit(n, cmd, envelopes)?;
    let mut m = start.clone();
    let r = f(&mut m)?;
    // A warp stays a warp when the edit changed nothing.
    let warp = matches!(&n.kind, NodeKind::Envelope { kind, .. } if matches!(**kind, EnvelopeKind::Warp { .. }));
    if warp && m == start {
        return Ok(r);
    }
    if let NodeKind::Envelope { kind, .. } = &mut n.kind {
        **kind = mesh_envelope(&m);
    }
    Ok(r)
}

/// Is `n` a top object envelope, whose outline's anchors the point commands edit?
pub(in crate::cmd) fn is_top_object(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Envelope { kind, .. } if matches!(**kind, EnvelopeKind::TopObject { .. }))
}

/// A top object envelope's outline, the anchors its corners lie on and the axes they are found in.
type Outline<'a> = (&'a mut PathData, &'a mut Option<[u32; 4]>, Option<Affine>);

/// The error of an edit of an envelope's points while its contents are edited.
pub(super) fn contents_edited(cmd: &str) -> EngineError {
    bad(cmd, "the envelope's contents are being edited: finish Edit Contents first")
}

/// The axes along the page where blends draw envelope `id` of `d`, in which the corners of a top object
/// without axes of its own are found. `None` for the page's.
fn drawn_axes(d: &Document, id: NodeId) -> Option<Affine> {
    axes_drawn_at(Some(&d.corner_placement(id)))
}

/// [`drawn_axes`] of an envelope with this [`Document::corner_placements`] entry.
fn axes_drawn_at(placement: Option<&Affine>) -> Option<Affine> {
    live::CornerAxes::along_page(*placement?).frame()
}

/// The outline of top object envelope `n`, to edit; refused while its contents are edited. `drawn` are
/// its [`drawn_axes`].
fn outline_mut<'a>(n: &'a mut Node, drawn: Option<Affine>, cmd: &str) -> Result<Outline<'a>> {
    let NodeKind::Envelope { kind, editing, .. } = &mut n.kind else { return Err(bad(cmd, "not a top object envelope")) };
    let EnvelopeKind::TopObject { path, corners, axes } = &mut **kind else { return Err(bad(cmd, "not a top object envelope")) };
    if *editing {
        return Err(contents_edited(cmd));
    }
    Ok((path, corners, axes.map_or(drawn, live::CornerAxes::frame)))
}

/// An edit of one anchor of a top object's outline, given its envelope's id.
type AnchorEdit<'a> = &'a dyn Fn(NodeId, &mut Anchor) -> Result<()>;

/// Run `f` on anchors `points` of top object envelope `n`'s outline
/// ([`live::outline_anchor`] numbers; one past the last fails it, and so does a point it puts
/// outside the coordinate range). `drawn` are its [`drawn_axes`].
fn edit_anchors(n: &mut Node, drawn: Option<Affine>, points: &BTreeSet<usize>, cmd: &str, f: AnchorEdit) -> Result<()> {
    let id = n.id;
    let (path, corners, frame) = outline_mut(n, drawn, cmd)?;
    let far = far_outline_points(path);
    live::reshape_outline(path, corners, frame, |path| {
        let pairs = live::outline_anchor_pairs(path, points);
        if pairs.len() != points.len() {
            return Err(bad(cmd, "index out of range"));
        }
        for (si, ai) in pairs {
            f(id, path.anchor_mut(si, ai).ok_or_else(|| bad(cmd, "index out of range"))?)?;
        }
        check_outline_points(path, &far, cmd)
    })
}

/// Remove anchors `points` from the outline of top object envelope `id`, which stays a top object
/// envelope ([`live::remove_outline_anchors`]).
fn remove_anchors(d: &mut Document, id: NodeId, points: &BTreeSet<usize>, cmd: &str) -> Result<()> {
    if !d.is_editable(id) {
        return Err(bad(cmd, "the object is hidden or locked"));
    }
    let drawn = drawn_axes(d, id);
    let (path, corners, frame) = outline_mut(d.node_mut(id).ok_or(EngineError::NoNode(id))?, drawn, cmd)?;
    if points.last().is_some_and(|i| *i >= path.anchor_count()) {
        return Err(bad(cmd, "index out of range"));
    }
    let far = far_outline_points(path);
    // The numbers the anchors left have now. A subpath that would keep one anchor goes whole.
    let (mut kept, mut start) = (vec![], 0);
    for sp in &path.subpaths {
        let end = start + sp.anchors.len();
        let left: Vec<usize> = (start..end).filter(|i| !points.contains(i)).collect();
        if left.len() >= 2 || left.len() == sp.anchors.len() {
            kept.extend(left);
        }
        start = end;
    }
    if live::remove_outline_anchors(path, corners, frame, points) {
        let stayed = |(number, handle): &(usize, Option<usize>), p: &Point| kept.get(*number).and_then(|was| far.get(&(*was, *handle))) == Some(p);
        if !far_outline_points(path).iter().all(|(of, p)| stayed(of, p)) {
            return Err(out_of_range(cmd));
        }
        check_edited_mesh_bounds(d, &[id], cmd)
    } else {
        Err(bad(cmd, format!("a top object's outline keeps at least {} anchor points", live::MIN_OUTLINE_ANCHORS)))
    }
}

/// Remove points `points` of object `id`: the interior mesh lines through them on a gradient mesh or
/// a mesh or warp envelope (a warp becomes a mesh envelope), or those anchors of a top object
/// envelope's outline ([`remove_anchors`]). Fails when there is no line to remove, when too few anchors would
/// be left, and while an envelope's contents are edited.
pub(in crate::cmd) fn remove_points(d: &mut Document, id: NodeId, points: &BTreeSet<usize>, cmd: &str) -> Result<()> {
    if d.node(id).is_some_and(is_top_object) {
        return remove_anchors(d, id, points, cmd);
    }
    edit_grid(d, id, cmd, true, |m| {
        if points.last().is_some_and(|i| *i >= m.points.len()) {
            return Err(bad(cmd, "index out of range"));
        }
        if m.remove_lines_through(points) { Ok(()) } else { Err(bad(cmd, "only interior mesh lines can be deleted")) }
    })?;
    check_edited_mesh_bounds(d, &[id], cmd)
}

/// Place anchor `index` of top object envelope `id`'s outline, or the end of its `handle`, at `q`
/// (one undo step; none when it is there already). Handles on an open outline's straight closing
/// segment are refused. `p.independent` as in `object.mesh.movePoint`.
pub(super) fn place_outline_point(
    s: &mut Session,
    id: NodeId,
    (index, handle): (usize, Option<usize>),
    q: Point,
    p: &Value,
    cmd: &str,
) -> Result<()> {
    let independent = switch_or(p, "independent", false, cmd)?;
    let drawn = drawn_axes(&s.doc()?.doc, id);
    let place = |n: &mut Node| {
        let (path, corners, frame) = outline_mut(n, drawn, cmd)?;
        let far = far_outline_points(path);
        live::reshape_outline(path, corners, frame, |path| {
            let past = || bad(cmd, "index out of range");
            let (si, ai) = live::outline_anchor(path, index).ok_or_else(past)?;
            let sp = path.subpaths.get_mut(si).ok_or_else(past)?;
            match handle {
                Some(h) if live::set_outline_handle(sp, ai, h, q, independent) => {}
                Some(0 | 1) => return Err(bad(cmd, "an open outline has no handle on its straight closing segment")),
                Some(_) => {
                    return Err(bad(cmd, "an anchor of a top object's outline has only handle 0 (to the next anchor) and 1 (to the one before)"));
                }
                None => {
                    let a = sp.anchors.get_mut(ai).ok_or_else(past)?;
                    a.translate(q - a.p);
                    a.p = q;
                }
            }
            check_outline_points(path, &far, cmd)
        })
    };
    let doc = &s.doc()?.doc;
    if !doc.is_editable(id) {
        return Err(bad(cmd, "the object is hidden or locked"));
    }
    let mut edited = doc.node(id).cloned().ok_or(EngineError::NoNode(id))?;
    let before = edited.kind.clone();
    place(&mut edited)?;
    if edited.kind == before {
        return Ok(());
    }
    // test-lint: allow kept-box the edit moves a point and puts no art in the place of an object
    s.edit("Move Envelope Point", |d, _| {
        place(d.node_mut(id).ok_or(EngineError::NoNode(id))?)?;
        check_edited_mesh_bounds(d, &[id], cmd)
    })
}

/// Most mesh points one command names, over all its meshes.
const MAX_POINTS: usize = 1 << 20;

/// A mesh or envelope with the indexes of points of it.
pub(in crate::cmd) type PointItem = (NodeId, BTreeSet<usize>);

/// The mesh points `p` names: `{id, index}`, `{id, points: [index…]}` or `{items: [{id, index |
/// points}…]}`. Each mesh comes once, with its points in order and without repeats.
pub(in crate::cmd) fn point_items(p: &Value, cmd: &str) -> Result<Vec<PointItem>> {
    let one = |q: &Value| -> Result<PointItem> {
        let id = object_param(q, "id", cmd)?.ok_or_else(|| bad(cmd, "missing `id`"))?;
        let points = match q.get("points") {
            None | Some(Value::Null) => BTreeSet::from([index_param(q, "index", cmd)?]),
            Some(Value::Array(v)) if v.len() <= MAX_POINTS => v
                .iter()
                .map(|i| index_of(i.as_f64().ok_or_else(|| bad(cmd, "`points` must be point indexes"))?, "points", cmd))
                .collect::<Result<_>>()?,
            Some(_) => return Err(bad(cmd, "`points` must be a list of point indexes")),
        };
        Ok((id, points))
    };
    let items: Vec<PointItem> = match p.get("items") {
        None | Some(Value::Null) => vec![one(p)?],
        Some(Value::Array(v)) if v.len() <= MAX_POINTS => v.iter().map(one).collect::<Result<_>>()?,
        Some(_) => return Err(bad(cmd, "`items` must be a list of {id, points}")),
    };
    let mut merged: BTreeMap<NodeId, BTreeSet<usize>> = BTreeMap::new();
    for (id, points) in items {
        merged.entry(id).or_default().extend(points);
    }
    if merged.values().map(BTreeSet::len).sum::<usize>() > MAX_POINTS {
        return Err(bad(cmd, format!("at most {MAX_POINTS} points")));
    }
    Ok(merged.into_iter().collect())
}

/// The mesh and envelope points the `meshPoints` of `p` lists, as [`point_items`] reads `items`. An index out of range
/// and an object without points, locked, hidden or outside the isolated object are refused. During a drag, which a
/// command can lock or hide an object in, that object is left out instead, there and in the journal.
pub(in crate::cmd) fn listed_points(s: &mut Session, p: &Value, cmd: &str) -> Result<Vec<PointItem>> {
    let Some(list) = super::super::given(p, "meshPoints") else { return Ok(vec![]) };
    if !list.is_array() {
        return Err(bad(cmd, "`meshPoints` must be a list of {id, points}"));
    }
    let mut items = point_items(&json!({ "items": list }), cmd)?;
    let count = items.len();
    let previewing = s.previewing;
    {
        let st = s.doc()?;
        let in_scope = st.editable_in_isolation();
        if previewing {
            items.retain(|(id, _)| in_scope(*id));
        }
        for (id, points) in &items {
            let n = st.doc.node(*id).ok_or(EngineError::NoNode(*id))?;
            if !in_scope(*id) {
                return Err(bad(cmd, format!("meshPoints: object {id} is locked, hidden or outside the isolated object")));
            }
            if is_top_object(n) {
                edit_anchors(&mut n.clone(), None, points, cmd, &|_, _| Ok(()))?;
                continue;
            }
            let grid = grid_to_edit(&st.doc, *id, cmd, true)?;
            if points.last().is_some_and(|i| *i >= grid.points.len()) {
                return Err(bad(cmd, "index out of range"));
            }
        }
    }
    if items.len() < count {
        let kept: Vec<Value> = items.iter().map(|(id, points)| json!({"id": id.0, "points": points})).collect();
        s.note_journal("meshPoints", Value::Array(kept));
    }
    Ok(items)
}

/// Move the points `items` names of meshes and envelopes of `d`, their handles with them, by the offset `by` gives
/// their object. A move past the canvas's coordinate range is an error.
pub(in crate::cmd) fn move_points(d: &mut Document, items: &[PointItem], by: impl Fn(NodeId) -> Vec2, cmd: &str) -> Result<()> {
    let anchors = |id: NodeId, a: &mut Anchor| {
        a.translate(by(id));
        Ok(())
    };
    edit_points(d, items, cmd, Some(&anchors), |id, pt| {
        pt.p += by(id);
        Ok(())
    })
}

/// [`with_points`]'s edit of `d`.
fn edit_points(
    d: &mut Document,
    items: &[PointItem],
    cmd: &str,
    anchors: Option<AnchorEdit>,
    mut f: impl FnMut(NodeId, &mut live::MeshPoint) -> Result<()>,
) -> Result<()> {
    // Taken before the first edit, which can turn the other keys of its blend.
    let placements = d.corner_placements(items.iter().map(|(id, _)| *id).filter(|_| anchors.is_some()));
    for (id, points) in items {
        if let Some(anchors) = anchors
            && let Some(n) = d.node_mut(*id).filter(|n| is_top_object(n))
        {
            edit_anchors(n, axes_drawn_at(placements.get(id)), points, cmd, anchors)?;
            continue;
        }
        edit_grid(d, *id, cmd, anchors.is_some(), |m| {
            for i in points {
                f(*id, m.points.get_mut(*i).ok_or_else(|| bad(cmd, "index out of range"))?)?;
            }
            Ok(())
        })?;
    }
    let ids: Vec<_> = items.iter().map(|(id, _)| *id).collect();
    check_edited_mesh_bounds(d, &ids, cmd)
}

/// Run `f` on each mesh point `items` names, with its mesh's id, as one undo step `label` (an
/// index out of range fails it, changing nothing); with `anchors`, on warp and mesh envelopes'
/// points too, and `anchors` on each anchor `items` names of a top object envelope's outline. When
/// they change no point, nothing changes and no undo step is recorded.
fn with_points(
    s: &mut Session,
    items: &[PointItem],
    cmd: &str,
    label: &str,
    anchors: Option<AnchorEdit>,
    mut f: impl FnMut(NodeId, &mut live::MeshPoint) -> Result<()>,
) -> Result<()> {
    let envelopes = anchors.is_some();
    let doc = &s.doc()?.doc;
    let mut changes = false;
    let placements = doc.corner_placements(items.iter().map(|(id, _)| *id).filter(|_| anchors.is_some()));
    for (id, points) in items {
        if let Some(anchors) = anchors
            && let Some(n) = doc.node(*id).filter(|n| is_top_object(n))
        {
            if !doc.is_editable(*id) {
                return Err(bad(cmd, "the object is hidden or locked"));
            }
            let mut edited = n.clone();
            edit_anchors(&mut edited, axes_drawn_at(placements.get(id)), points, cmd, anchors)?;
            changes |= edited.kind != n.kind;
            continue;
        }
        let mut m = grid_to_edit(doc, *id, cmd, envelopes)?;
        for i in points {
            let q = m.points.get_mut(*i).ok_or_else(|| bad(cmd, "index out of range"))?;
            let before = q.clone();
            f(*id, q)?;
            changes |= *q != before;
        }
    }
    if !changes {
        return Ok(());
    }
    s.edit(label, |d, _| edit_points(d, items, cmd, anchors, f))
}

/// The `handle` parameter (0 right, 1 left, 2 down, 3 up), if any.
pub(super) fn handle_param(p: &Value, cmd: &str) -> Result<Option<usize>> {
    match p.get("handle") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_u64() {
            Some(h) if h <= 3 => Ok(Some(h as usize)),
            _ => Err(bad(cmd, "handle must be 0..3")),
        },
    }
}

pub(super) fn index_param(p: &Value, key: &str, cmd: &str) -> Result<usize> {
    index_of(f64_req(p, key, cmd)?, key, cmd)
}

/// `i`, the value of `key`, as an index: a whole number ≥ 0.
fn index_of(i: f64, key: &str, cmd: &str) -> Result<usize> {
    if i < 0.0 {
        return Err(bad(cmd, "index must be ≥ 0"));
    }
    Ok(whole(i, key, cmd)? as usize)
}

/// `x`, the value of `key`, when it is a whole number, and an error otherwise.
pub(super) fn whole(x: f64, key: &str, cmd: &str) -> Result<f64> {
    if x.fract() == 0.0 { Ok(x) } else { Err(bad(cmd, format!("`{key}` must be a whole number"))) }
}

/// The solid paint a command gives a mesh point: the color of `swatch` at `tint` (linked to it
/// when it is a global or spot color), else `color`; `None` without either.
fn point_paint(s: &Session, p: &Value, cmd: &str) -> Result<Option<Paint>> {
    let color = color_param(p, "color", cmd)?.map(|c| Paint::solid(crate::cmd::paint::new_color(s, p, c)));
    let tint = crate::cmd::paint::tint_param(p, cmd)?;
    match crate::cmd::text_param(p, "swatch", cmd)? {
        None if tint.is_some() => Err(bad(cmd, "`tint` goes with a global or spot `swatch`")),
        None => Ok(color),
        Some(name) => crate::cmd::paint::swatch_solid(&s.doc()?.doc, name, tint).map(Some).map_err(|e| bad(cmd, e)),
    }
}

pub(super) fn mesh_set_color(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.setPointColor";
    check_numbers(p, &["opacity"], C)?;
    crate::cmd::paint::check_keep_model(p, C)?;
    let items = point_items(p, C)?;
    let paint = point_paint(s, p, C)?;
    let opacity = p.get("opacity").and_then(Value::as_f64);
    if paint.is_none() && opacity.is_none() {
        return Err(bad(C, "missing `color` or `opacity`"));
    }
    with_points(s, &items, C, "Mesh Point Color", None, |_, pt| {
        if let Some(c) = &paint {
            pt.set_paint(c);
        }
        if let Some(o) = opacity {
            pt.opacity = o.clamp(0.0, 1.0) as f32;
        }
        Ok(())
    })?;
    ok()
}

pub(super) fn mesh_move_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.movePoint";
    let index = index_param(p, "index", C)?;
    let q = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let handle = handle_param(p, C)?;
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    if s.doc()?.doc.node(id).is_some_and(is_top_object) {
        place_outline_point(s, id, (index, handle), q, p, C)?;
        return ok();
    }
    // A mesh's handles are always independent.
    switch_or(p, "independent", false, C)?;
    if warp_point_stays(&s.doc()?.doc, id, index, handle, q, C)? {
        return ok();
    }
    with_mesh(s, p, C, "Move Mesh Point", true, |m| {
        let pt = m.points.get_mut(index).ok_or_else(|| bad(C, "index out of range"))?;
        match handle {
            Some(h) => pt.handles[h] = q - pt.p,
            None => pt.p = q,
        }
        Ok(())
    })?;
    ok()
}

pub(super) fn mesh_slide_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.slidePoint";
    let index = index_param(p, "index", C)?;
    let target = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let along_row = match str_param(p, "line") {
        Some("row") => true,
        Some("column") => false,
        _ => return Err(bad(C, "line must be row or column")),
    };
    check_numbers(p, &["tolerance"], C)?;
    let tolerance = f64_or(p, "tolerance", 0.1);
    if !(0.001..=1.0).contains(&tolerance) {
        return Err(bad(C, "tolerance must be between 0.001 and 1 point"));
    }
    with_mesh(s, p, C, "Slide Mesh Point", false, |m| {
        m.slide_point(index, along_row, target, tolerance)
            .ok_or_else(|| bad(C, "the point cannot slide on this line within the tolerance and work limit"))
    })?;
    ok()
}

pub(super) fn mesh_move_points(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.movePoints";
    let items = point_items(p, C)?;
    let d = Vec2::new(f64_req(p, "dx", C)?, f64_req(p, "dy", C)?);
    let drawn = switch_or(p, "drawn", false, C)?;
    let doc = &s.doc()?.doc;
    // The move as each mesh is stored.
    let offsets: BTreeMap<NodeId, Vec2> = items.iter().map(|(id, _)| (*id, if drawn { stored_offset(doc, *id, d) } else { d })).collect();
    let offset = |id: NodeId| offsets.get(&id).copied().unwrap_or(d);
    let anchors = |id: NodeId, a: &mut Anchor| {
        a.translate(offset(id));
        Ok(())
    };
    // `Session::edit` refuses a move past the canvas's coordinate range.
    let edit = |s: &mut Session| {
        with_points(s, &items, C, "Move Mesh Points", Some(&anchors), |id, pt| {
            pt.p += offset(id);
            Ok(())
        })
    };
    if drawn {
        holding(s, offsets.keys().copied(), edit)?
    } else {
        edit(s)?
    }
    ok()
}

pub(super) fn mesh_add_line(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.addLine";
    let q = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    crate::cmd::paint::check_keep_model(p, C)?;
    let tol = crate::cmd::number_at_least(p, "tolerance", 0.0, 0.0, C)?;
    let paint = point_paint(s, p, C)?;
    let add = move |m: &mut GradientMesh| {
        let i = m.add_lines_at(q, tol).ok_or_else(|| bad(C, "point is outside the mesh"))?;
        if let Some(c) = &paint {
            m.points[i].set_paint(c);
        }
        Ok(i)
    };
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    if s.script_running() {
        return Err(EngineError::Busy);
    }
    // The lines are added to a copy of the object. A point that is already a mesh point adds none:
    // when its color stays too, nothing changes and no undo step is recorded. The grid is compared,
    // not the node: a mesh envelope stored without handles takes them in any edit, a warp becomes
    // a mesh envelope, and neither keeps colors, so only their points and handles count.
    let orig = s.doc()?.doc.node(id).ok_or(EngineError::NoNode(id))?.clone();
    let colored = matches!(orig.kind, NodeKind::Mesh(_));
    let mut node = orig.clone();
    let (i, same) = edit_node(&mut node, C, true, |m| {
        let before = m.clone();
        let i = add(m)?;
        let shape = |g: &GradientMesh| (g.rows, g.cols, g.points.iter().map(|q| (q.p, q.handles)).collect::<Vec<_>>());
        Ok((i, if colored { *m == before } else { shape(m) == shape(&before) }))
    })?;
    if same {
        return Ok(json!({ "index": i }));
    }
    let index = s.edit("Add Mesh Line", move |d, _| {
        let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
        // Settling typed values before the edit may have changed the object: add the lines again.
        if n.kind != orig.kind {
            return edit_node(n, C, true, add);
        }
        if orig.extras().mesh_grid != node.extras().mesh_grid && n.extras().mesh_grid.is_some() {
            n.extras_mut().mesh_grid = None;
        }
        n.kind = node.kind;
        Ok(i)
    })?;
    Ok(json!({ "index": index }))
}

pub(super) fn mesh_delete_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.deletePoint";
    let index = index_param(p, "index", C)?;
    let id = object_param(p, "id", C)?.ok_or_else(|| bad(C, "missing `id`"))?;
    let label = if s.doc()?.doc.node(id).is_some_and(is_top_object) { "Delete Anchor Point" } else { "Delete Mesh Point" };
    s.edit(label, |d, _| remove_points(d, id, &BTreeSet::from([index]), C))?;
    ok()
}

/// The gradient meshes in the subtrees of `roots` of `d`, leaving out those that another live
/// object there still draws from, such as the keys a live blend interpolates.
pub(crate) fn meshes_under(d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    fn collect(n: &Node, out: &mut Vec<NodeId>) {
        if is_mesh(n) {
            out.push(n.id);
        } else if !live::is_live(n) {
            for c in n.children().into_iter().flatten() {
                collect(c, out);
            }
        }
    }
    let mut meshes = vec![];
    for n in roots.iter().filter_map(|r| d.node(*r)) {
        collect(n, &mut meshes);
    }
    meshes
}

/// The status of an Expand that would make more from gradient meshes than a [`MeshBudget`] holds.
const TOO_MANY_MESH_PIECES: &str = "Expand: the gradient meshes would make too many objects or anchor points; nothing was expanded";

/// What expanding gradient meshes may still make.
#[derive(Clone, Copy, Default)]
pub(crate) struct MeshBudget {
    objects: usize,
    anchors: usize,
}

impl MeshBudget {
    /// Spends a group of `pieces`, or is refused with [`TOO_MANY_MESH_PIECES`] when not enough is left.
    fn take(&mut self, pieces: &[live::MeshPiece]) -> Result<()> {
        let anchors = pieces.iter().map(|p| p.pts.len()).sum();
        // The group takes the place of the mesh, so only its children add objects.
        let left = self.objects.checked_sub(pieces.len()).zip(self.anchors.checked_sub(anchors));
        let (objects, anchors) = left.ok_or_else(|| EngineError::Other(TOO_MANY_MESH_PIECES.into()))?;
        *self = Self { objects, anchors };
        Ok(())
    }
}

/// What one command keeps from one gradient mesh it expands to the next.
#[derive(Default)]
pub(crate) struct MeshExpansion {
    left: Cell<MeshBudget>,
    /// Whether each object found with a 3D effect draws solids ([`Self::draws_solids`]), as it was when
    /// the first mesh under it was expanded: the solids of a group of many meshes are built once.
    solids: RefCell<BTreeMap<NodeId, bool>>,
}

impl MeshExpansion {
    /// Does `n` of `d` draw solids built from its art? The solids are built to find out, since art that
    /// the effect takes ([`takes_three_d_art`]) still draws flat when a solid of it is past the limits.
    /// The files placed in it are read first.
    fn draws_solids(&self, d: &Document, n: &Node) -> bool {
        let draws = || {
            let within = three_d_document(d, [n]);
            takes_three_d_art(Some(&within), n) && draws_solids(&within, n)
        };
        exports_three_d(n) && *self.solids.borrow_mut().entry(n.id).or_insert_with(draws)
    }
}

/// The objects and path anchors that `d` is read back with after a save, with the outlines that text in
/// its layers will wrap around once the wraps are made again.
fn saved_size(d: &Document) -> (usize, usize) {
    let (objects, anchors) = d.native_read_size();
    let mut layer_wrap_anchors = 0;
    d.visit_stored(|node, place| {
        if let NodeKind::Text(text) = &node.kind
            && place.in_layers()
        {
            layer_wrap_anchors += text.wrap.iter().map(|shape| shape.path.anchor_count()).sum::<usize>();
        }
    });
    (objects, anchors.saturating_add(vectorcraft_doc::text::wrap_work(d).saturating_sub(layer_wrap_anchors)))
}

#[cfg(test)]
std::thread_local! {
    /// The limits that [`save_limits`] gives on this thread.
    static TEST_SAVE_LIMITS: Cell<Option<(usize, usize)>> = const { Cell::new(vectorcraft_doc::node::SAVE_LIMITS) };
}

/// The most objects and anchor points a document may have to be saved
/// ([`vectorcraft_doc::node::SAVE_LIMITS`]), or the limits a test runs with.
fn save_limits() -> Option<(usize, usize)> {
    #[cfg(test)]
    return TEST_SAVE_LIMITS.get();
    #[cfg(not(test))]
    vectorcraft_doc::node::SAVE_LIMITS
}

/// What one command may make by expanding gradient meshes in `d`: at most [`live::MAX_GENERATED`]
/// objects and [`craft_geom::path::MAX_READ_ANCHORS`] anchor points, and where a document has limits to be
/// saved ([`save_limits`]), no more than keep `d` ([`saved_size`]) within them.
pub(crate) fn mesh_budget(d: &Document) -> MeshBudget {
    let (objects, anchors) = save_limits().map_or((usize::MAX, usize::MAX), |(max_objects, max_anchors)| {
        let (objects, anchors) = saved_size(d);
        (max_objects.saturating_sub(objects), max_anchors.saturating_sub(anchors))
    });
    MeshBudget { objects: live::max_generated().min(objects), anchors: craft_geom::path::MAX_READ_ANCHORS.min(anchors) }
}

/// Checks the result after expansion and any other edits in the same undo step, where a document has
/// limits to be saved ([`save_limits`]).
pub(crate) fn check_mesh_document_budget(d: &Document) -> Result<()> {
    save_limits().map_or(Ok(()), |(max_objects, max_anchors)| check_saved_size(d, max_objects, max_anchors))
}

/// Fails with [`TOO_MANY_MESH_PIECES`] when `d` has more objects or anchor points than given.
fn check_saved_size(d: &Document, max_objects: usize, max_anchors: usize) -> Result<()> {
    let (objects, anchors) = saved_size(d);
    if objects > max_objects || anchors > max_anchors {
        return Err(EngineError::Other(TOO_MANY_MESH_PIECES.into()));
    }
    Ok(())
}

/// The group of flat-colored pieces that the gradient mesh `n` of `d` expands into, with ids that
/// are free in `d`. The pieces are cut and colored as in SVG export, and those of an opaque mesh
/// reach under the pieces painted after them ([`GradientMesh::overlapping_pieces`]). Text wraps
/// around the outlines of a wrap object's members together by the even-odd rule, so in a mesh that
/// wraps text, or is in a group that does, the pieces meet without overlapping. So do those of a
/// mesh with a 3D effect, or in a group with one, which builds a solid of each piece: the live mesh
/// builds its solids from meeting pieces ([`GradientMesh::pieces_within`]). Where the effect draws
/// no solids ([`MeshExpansion::draws_solids`]), such as with too many pieces or beside a shape too
/// complex for one, the mesh draws flat and keeps the overlap, and its visible Pathfinder effects, which
/// would combine the pieces, are left off ([`settle_object_pieces`]). The mesh's effects and other object attributes,
/// including its perspective plane and text wrap, stay on the group, which is one element of a knockout group around it, as the mesh was. The pieces are taken from
/// the budget of `expansion` before any path is made.
fn mesh_group(d: &mut Document, n: &Node, expansion: &MeshExpansion) -> Result<Node> {
    let NodeKind::Mesh(m) = &n.kind else {
        return Err(EngineError::NoNode(n.id));
    };
    if !m.is_valid() {
        return Err(EngineError::Other("Expand Gradient Mesh: the gradient mesh is damaged; nothing was expanded".into()));
    }
    let (mut wraps, mut solid) = (false, false);
    for p in d.ancestry(n.id).unwrap_or_default().iter().filter_map(|i| d.node(*i)) {
        wraps |= p.extras().wrap.is_some();
        solid = solid || expansion.draws_solids(d, p);
    }
    let enclosing = in_knockout_group(d, n.id);
    let meeting = if wraps {
        Some(m.pieces(8))
    } else if solid {
        m.pieces_within(8, MAX_THREE_D_MEMBERS)
    } else {
        None
    };
    let pieces = meeting.unwrap_or_else(|| m.overlapping_pieces(8));
    let mut left = expansion.left.get();
    left.take(&pieces)?;
    expansion.left.set(left);
    let mut g = live::expanded_group_with_children(n, live::mesh_piece_nodes(m, pieces));
    keep_own_look(d, n, &mut g, enclosing, false);
    settle_object_pieces(d, &mut g, in_clipping_path(d, n.id));
    fix_ids(d, &mut g);
    Ok(g)
}

/// Object › Expand: each of `meshes` in `d` becomes a group of flat-colored pieces ([`mesh_group`])
/// in its place in the stacking order and with its id. All the meshes together stay within the budget
/// of `expansion`; past it nothing is expanded and the error is [`TOO_MANY_MESH_PIECES`]. The text wraps
/// of the groups and of those around them are then fitted ([`fit_made_wraps`]). Returns how many meshes were
/// expanded, and the groups whose pieces overlap because that took their text wrap off
/// ([`overlap_unwrapped_pieces`]).
fn expand_meshes_within(d: &mut Document, meshes: &[NodeId], expansion: &MeshExpansion) -> Result<(usize, Vec<NodeId>)> {
    let before = d.clone();
    let mut groups = vec![];
    for id in meshes {
        let Some(n) = d.node(*id).filter(|n| is_mesh(n)).cloned() else { continue };
        groups.push((*id, mesh_group(d, &n, expansion)?));
    }
    let count = groups.len();
    let ids: Vec<NodeId> = groups.iter().map(|(id, _)| *id).collect();
    let overlapping = d.keep_envelope_sources(&ids, |d| -> Result<Vec<NodeId>> {
        for (id, g) in groups {
            *d.node_mut(id).ok_or(EngineError::NoNode(id))? = g;
        }
        fit_made_wraps(&before, d, meshes.iter().copied())?;
        Ok(overlap_unwrapped_pieces(&before, d, meshes, expansion))
    })?;
    Ok((count, overlapping))
}

/// The gradient meshes that Object › Expand made groups of pieces of, for its last step to settle.
pub(crate) struct ExpandedMeshes {
    /// The document with the meshes.
    before: Arc<Document>,
    /// The meshes, without those whose pieces overlap already because their group lost its text wrap.
    meshes: Vec<NodeId>,
}

impl ExpandedMeshes {
    /// Expands the gradient meshes among the selected objects and in them, except those in `held`
    /// ([`expand_meshes_within`]). `None` when there are none.
    pub(crate) fn of_selected(s: &mut Session, held: &HashSet<NodeId>) -> Result<Option<Self>> {
        let before = s.doc()?.doc.clone();
        let mut meshes = meshes_under(&before, &selected_roots(s)?);
        meshes.retain(|id| !held.contains(id));
        if meshes.is_empty() {
            return Ok(None);
        }
        let expansion = MeshExpansion::default();
        let (_, overlapping) = s.edit("Expand", |d, _| {
            expansion.left.set(mesh_budget(d));
            expand_meshes_within(d, &meshes, &expansion)
        })?;
        let overlapping: BTreeSet<NodeId> = overlapping.into_iter().collect();
        let meshes = meshes.into_iter().filter(|id| !overlapping.contains(id)).collect();
        Ok(Some(Self { before, meshes }))
    }

    /// After the other steps of the command, which can take text wrap options off the art too: the pieces
    /// overlap where they no longer wrap text ([`overlap_unwrapped_pieces`]). Then checks the saved size of
    /// the document.
    pub(crate) fn settle(self, s: &mut Session) -> Result<()> {
        let Self { before, meshes } = self;
        if !unwrapped_meshes(&before, &s.doc()?.doc, &meshes).is_empty() {
            // Another Global Edit member can still wrap text, so it does not take the new outlines.
            let global_edit = s.doc_mut()?.global_edit.take();
            let settled = s.edit("Expand", |d, _| {
                // Check 3D effects on the art as it is now, and measure what it has room for.
                let expansion = MeshExpansion::default();
                expansion.left.set(mesh_budget(d));
                d.keep_envelope_sources(&meshes, |d| overlap_unwrapped_pieces(&before, d, &meshes, &expansion));
                Ok(())
            });
            s.doc_mut()?.global_edit = global_edit;
            settled?;
        }
        check_mesh_document_budget(&s.doc()?.doc)
    }
}

/// The gradient meshes under `roots` in `before` that wrap text there, on their own or in a group that does,
/// and whose groups of pieces in `d` do not.
fn unwrapped_meshes(before: &Document, d: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let wraps = |d: &Document, id: NodeId| d.ancestry(id).unwrap_or_default().iter().filter_map(|i| d.node(*i)).any(|p| p.extras().wrap.is_some());
    let mut unwrapped = meshes_under(before, roots);
    unwrapped.retain(|id| wraps(before, *id) && !wraps(d, *id));
    unwrapped
}

/// After the edit from `before` to `d` expanded the gradient meshes under `roots` and took text wrap
/// options off some of them, or off the objects around them: the pieces of each group that no longer
/// wraps text, on its own or in a group that does, overlap as those of a mesh without a text wrap do
/// ([`mesh_group`]). The pieces keep their ids. A group stays as it is when the longer outlines would take
/// more anchor points than `expansion` has left or `d` has room for ([`mesh_budget`]). Returns the groups that
/// changed.
pub(crate) fn overlap_unwrapped_pieces(before: &Document, d: &mut Document, roots: &[NodeId], expansion: &MeshExpansion) -> Vec<NodeId> {
    let unwrapped = unwrapped_meshes(before, d, roots);
    if unwrapped.is_empty() {
        return vec![];
    }
    let mut budget = expansion.left.get();
    let room = budget.anchors.min(mesh_budget(d).anchors);
    let mut left = room;
    let changed = overlap_pieces(before, d, unwrapped, expansion, &mut left);
    budget.anchors -= room - left;
    expansion.left.set(budget);
    changed
}

/// [`overlap_unwrapped_pieces`] of the groups made of `meshes`, which wrap no text, with room for `left` more
/// anchor points.
fn overlap_pieces(before: &Document, d: &mut Document, meshes: Vec<NodeId>, expansion: &MeshExpansion, left: &mut usize) -> Vec<NodeId> {
    let anchors = |n: &Node| n.path_data().map_or(0, |p| p.subpaths.iter().map(|sp| sp.anchors.len()).sum::<usize>());
    let mut changed = vec![];
    for id in meshes {
        let Some(NodeKind::Mesh(m)) = before.node(id).map(|n| &n.kind) else { continue };
        if d.ancestry(id).unwrap_or_default().iter().filter_map(|i| d.node(*i)).any(|p| expansion.draws_solids(d, p)) {
            continue;
        }
        let pieces = live::mesh_piece_nodes(m, m.overlapping_pieces(8));
        let Some(g) = d.node_mut(id).filter(|g| matches!(g.kind, NodeKind::Group { .. })) else { continue };
        let Some(children) = g.children_mut().filter(|children| children.len() == pieces.len()) else { continue };
        let used: usize = children.iter().map(|c| anchors(c)).sum();
        let needed: usize = pieces.iter().map(anchors).sum();
        let Some(rest) = left.checked_sub(needed.saturating_sub(used)) else { continue };
        *left = rest;
        for (child, piece) in children.iter_mut().zip(pieces) {
            if let (NodeKind::Path { path, .. }, NodeKind::Path { path: outline, .. }) = (&mut Arc::make_mut(child).kind, piece.kind) {
                *path = outline;
            }
        }
        changed.push(id);
    }
    changed
}

pub(super) fn mesh_expand(s: &mut Session, _: &Value) -> Result<Value> {
    let meshes = selected_of(s, is_mesh);
    let session_id = s.doc()?.global_edit.as_ref().map(|ge| ge.id);
    let expansion = MeshExpansion::default();
    let expand = |d: &mut Document, sel: &mut Selection| {
        let mut out = vec![];
        expansion.left.set(mesh_budget(d));
        d.keep_envelope_sources_each(&meshes, |d, m| -> Result<()> {
            let Some(n) = d.node(m).cloned() else { return Ok(()) };
            let expanded = expand_mesh(d, &n, session_id.map(|session| (session, n.id)), &expansion)?;
            out.extend(replace_with(d, m, vec![expanded])?);
            Ok(())
        })?;
        sel.set(out.iter().copied());
        Ok(out)
    };
    // The session fits the text wraps of the groups and of their Global Edit peers together.
    let effect = super::super::globaledit::MeshEffect::Expand(&expansion);
    let (ids, wrap_dropped) = with_dropped(|| s.edit_with_mesh_effect("Expand Gradient Mesh", effect, expand))?;
    let mut reply = ids_json(&ids);
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

pub(crate) fn expand_mesh(d: &mut Document, n: &Node, session: Option<(u64, NodeId)>, expansion: &MeshExpansion) -> Result<Node> {
    let mut expanded = mesh_group(d, n, expansion)?;
    // The group's baked pieces no longer have a live grid or the source mesh's styled appearance.
    {
        let mut e = expanded.extras_mut();
        e.mesh_grid = None;
        e.expanded_mesh_session = session.map(|(session, model)| (session, model, n.id));
        e.graphic_style = None;
    }
    Ok(expanded)
}

#[cfg(test)]
mod dot_tests {
    use super::*;

    // Each probe in these geometry cases represents its own path.
    fn shows(fill: &DotFill, at: Point, dir: Vec2, half: f64, cap: LineCap, inside: bool, rule: FillRule) -> bool {
        fill.shows(at, dir, half, (cap, inside), rule, &DotWork::new()).unwrap()
    }

    #[test]
    fn mesh_dot_resolves_thin_regions() {
        for thickness in [1e-20, 1e-24] {
            let strip = craft_geom::SubPath::polyline(
                &[Point::new(1e-10, 1e-10), Point::new(2e-10, 2e-10), Point::new(2e-10, 2e-10 + thickness), Point::new(1e-10, 1e-10 + thickness)],
                true,
            );
            for rule in [FillRule::NonZero, FillRule::EvenOdd] {
                for cap in [LineCap::Round, LineCap::Square] {
                    let mut path = PathData { subpaths: vec![strip.clone()] };
                    let fill = DotFill::new(&path, rule);
                    assert!(shows(&fill, Point::ORIGIN, Vec2::new(1.0, 0.0), 1.0, cap, true, rule), "{thickness}, {cap:?}, {rule:?}");
                    assert!(!shows(&fill, Point::new(-2.0, -2.0), Vec2::new(1.0, 0.0), 1.0, cap, true, rule));
                    // The same narrow strip is an unfilled sliver under an outside-aligned cap.
                    let outer = craft_geom::SubPath::polyline(
                        &[Point::new(-2.0, -2.0), Point::new(-2.0, 2.0), Point::new(2.0, 2.0), Point::new(2.0, -2.0)],
                        true,
                    );
                    path.subpaths.push(outer);
                    let fill = DotFill::new(&path, rule);
                    assert!(shows(&fill, Point::ORIGIN, Vec2::new(1.0, 0.0), 1.0, cap, false, rule), "hole: {thickness}, {cap:?}, {rule:?}");
                }
            }
        }
    }

    #[test]
    fn mesh_dot_bounds_dense_outline_work() {
        for curved in [false, true] {
            let mut outline = BezPath::from_svg("M-10 -10H10V10H-10Z").unwrap();
            for i in 0..48 {
                let r = 0.2 + f64::from(i) * 0.01;
                outline.move_to((-r, -r));
                if curved {
                    outline.curve_to((0.0, -r * 1.1), (r, -r), (r, r));
                    outline.curve_to((0.0, r * 1.1), (-r, r), (-r, -r));
                } else {
                    outline.line_to((r, -r));
                    outline.line_to((r, r));
                    outline.line_to((-r, r));
                }
                outline.close_path();
            }
            let path = PathData::from_bezpath(&outline);
            let fill = DotFill::new(&path, FillRule::NonZero);
            // These internal loops cannot prove paint is absent within the bounded work.
            // Retain the path rather than allowing expensive analysis to discard its dot.
            let paint = (LineCap::Square, false);
            let dir = Vec2::new(1.0, 0.0);
            let rule = FillRule::NonZero;
            assert_eq!(fill.shows(Point::ORIGIN, dir, 1.0, paint, rule, &DotWork::new()), Err(DotCheckError::WorkLimit), "curved: {curved}");
            // Sparse queries still classify a cap clear of every edge without exhaustion.
            assert!(!shows(&fill, Point::new(5.0, 5.0), Vec2::new(1.0, 0.0), 1.0, LineCap::Square, false, FillRule::NonZero));
        }
    }

    #[test]
    fn mesh_dot_reports_unresolvable_cap_geometry() {
        let path = PathData::from_bezpath(&BezPath::from_svg("M0 0H10V10H0Z").unwrap());
        let rule = FillRule::NonZero;
        let fill = DotFill::new(&path, rule);
        let dir = Vec2::new(1.0, 0.0);
        let paint = (LineCap::Square, true);
        // At this distance the cap is smaller than the spacing of its coordinates.
        assert_eq!(fill.shows(Point::new(1e18, 1e18), dir, 1.0, paint, rule, &DotWork::new()), Err(DotCheckError::Geometry));
        assert_eq!(fill.shows(Point::new(50.0, 50.0), dir, 1.0, paint, rule, &DotWork::new()), Ok(false));
    }

    #[test]
    fn mesh_dot_reports_fill_edges_collapsed_by_translation() {
        let corners = [Point::new(-1.0, 1e-20), Point::new(1.0, 1e-20), Point::new(1.0, 2e-20), Point::new(-1.0, 2e-20)];
        let path = PathData::single(craft_geom::SubPath::polyline(&corners, true));
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let fill = DotFill::new(&path, rule);
            let dir = Vec2::new(1.0, 0.0);
            let paint = (LineCap::Square, true);
            assert_eq!(fill.shows(Point::new(0.0, 1.0), dir, 4.0, paint, rule, &DotWork::new()), Err(DotCheckError::Geometry));
            assert_eq!(fill.shows(Point::new(0.0, 10.0), dir, 4.0, paint, rule, &DotWork::new()), Ok(false));
            assert_eq!(fill.shows(Point::ORIGIN, dir, 4.0, paint, rule, &DotWork::new()), Ok(true));
        }
    }

    #[test]
    fn mesh_dot_keeps_a_thin_outside_overlap_at_large_coordinates() {
        let path = PathData::from_bezpath(&BezPath::from_svg("M1048576 0h100v100h-100Z").unwrap());
        let rule = FillRule::NonZero;
        let fill = DotFill::new(&path, rule);
        let at = Point::new(1_048_580.0, 50.0);
        let dir = Vec2::new(1.0, 0.0);
        for cap in [LineCap::Square, LineCap::Round] {
            assert!(shows(&fill, at, dir, 4.00000000001, cap, false, rule));
            assert!(!shows(&fill, at, dir, 4.0, cap, false, rule));
            assert!(!shows(&fill, at, dir, 3.9, cap, false, rule));
            assert_eq!(fill.shows(at, dir, 4.0_f64.next_up(), (cap, false), rule, &DotWork::new()), Err(DotCheckError::Geometry));
        }
    }

    #[test]
    fn mesh_dot_finds_square_crossing_on_a_nearly_quadratic_cubic() {
        for (offset, crosses) in [(-0.001, true), (0.0, false), (0.001, false)] {
            let seg = PathSeg::Cubic(craft_geom::kurbo::CubicBez::new(
                (-3.0, 57.0 + offset - 50.0),
                (-1.0, 51.0 + offset - 50.0),
                (1.0, 54.0 + offset - 50.0),
                (3.0, 66.0 + offset - 50.0),
            ));
            let approach = seg.subsegment(0.0..1.0 / 3.0);
            assert_eq!(cap_interior(approach, 4.0, true).is_some(), crosses, "offset {offset}");
        }
    }

    #[test]
    fn mesh_dot_winding_resolves_a_shallow_cubic_crossing() {
        let path = BezPath::from_svg("M47 56.999C49 50.999 51 53.999 53 65.999").unwrap();
        let seg = path.segments().next().unwrap();
        let edges = DotEdges::build(&mut [DotEdge { bounds: edge_bounds(seg), seg, count: 1 }]);
        let translate = Affine::translate((-50.0, -50.0));
        assert_ne!(edges.winding(Point::new(-1.0, 3.9995), translate, &DotWork::new()), 0);
        assert_eq!(edges.winding(Point::new(-1.0, 3.9985), translate, &DotWork::new()), 0);
    }

    #[test]
    fn mesh_dot_recovers_only_reproducible_quadratic_controls() {
        let quad = QuadBez::new((47.0, 58.0), (50.0, 50.0), (53.0, 58.0));
        let mut cubic = quad.raise();
        assert_eq!(restore_quadratic(PathSeg::Cubic(cubic)), PathSeg::Quad(quad));
        cubic.p1.y += 0.125;
        let changed = PathSeg::Cubic(cubic);
        assert_eq!(restore_quadratic(changed), changed);
    }

    #[test]
    fn mesh_dot_ignores_exact_curved_retraces() {
        // Both x controls recovered from the stored cubic round-trip, but they differ
        // by one representable step when the cubic is reversed.
        let path = BezPath::from_svg(concat!(
            "M-1 0C-0.8666666666666667 0.6666666666666666 -0.7 0.6666666666666666 -0.5 0",
            "C-0.7 0.6666666666666666 -0.8666666666666667 0.6666666666666666 -1 0Z"
        ))
        .unwrap();
        let path = PathData::from_bezpath(&path);
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let fill = DotFill::new(&path, rule);
            for cap in [LineCap::Round, LineCap::Square] {
                let result = fill.shows(Point::new(-0.75, 0.25), Vec2::new(1.0, 0.0), 0.5, (cap, true), rule, &DotWork::new());
                assert_eq!(result, Ok(false), "{rule:?}, {cap:?}");
            }
        }
    }

    #[test]
    fn mesh_dot_reports_curved_crossing_work_limit() {
        let path = BezPath::from_svg("M-1 0Q0 1 1 0").unwrap();
        let curve = path.segments().next().unwrap();
        let work = DotWork::new();
        let mut times = Vec::new();
        // The two curves coincide along an interval, so subdivision reaches the pair limit.
        assert_eq!(edge_crossings(curve, curve.subsegment(0.0..0.75), 2.0, true, &mut times, &work), Err(DotCheckError::WorkLimit));
        assert_eq!(work.check(), Ok(()));
    }

    #[test]
    fn mesh_dot_crossing_fill_regions() {
        let outline = BezPath::from_svg("M-100 -100H2V100H-100V-100H100V2H-100V-100Z").unwrap();
        for scale in [1e-6, 1.0, 1e6] {
            for angle in [0.0, 0.3] {
                let xf = Affine::rotate(angle) * Affine::scale(scale);
                let path = PathData::from_bezpath(&outline).transformed(xf);
                let dir = (xf * Point::new(1.0, 0.0) - xf * Point::ORIGIN) / scale;
                for rule in [FillRule::NonZero, FillRule::EvenOdd] {
                    let fill = DotFill::new(&path, rule);
                    for cap in [LineCap::Round, LineCap::Square] {
                        assert!(shows(&fill, Point::ORIGIN, dir, 4.0 * scale, cap, false, rule), "{scale}, {angle}, {cap:?}, {rule:?}");
                        assert!(!shows(&fill, xf * Point::new(-20.0, 20.0), dir, 4.0 * scale, cap, false, rule));
                        assert!(shows(&fill, xf * Point::new(-20.0, 20.0), dir, 4.0 * scale, cap, true, rule));
                        assert!(!shows(&fill, xf * Point::new(200.0, 200.0), dir, 4.0 * scale, cap, true, rule));
                    }
                }
            }
        }
    }

    #[test]
    fn mesh_dot_at_diagonal_hole_corner() {
        let outer = craft_geom::SubPath::polyline(
            &[Point::new(-40.0, -40.0), Point::new(-40.0, 40.0), Point::new(40.0, 40.0), Point::new(40.0, -40.0)],
            true,
        );
        let wedge = craft_geom::SubPath::polyline(&[Point::new(2.0, 2.0), Point::new(20.0, 18.0), Point::new(18.0, 20.0)], true);
        let path = PathData { subpaths: vec![outer, wedge] };
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let fill = DotFill::new(&path, rule);
            for cap in [LineCap::Round, LineCap::Square] {
                assert!(shows(&fill, Point::ORIGIN, Vec2::new(1.0, 0.0), 4.0, cap, false, rule), "{cap:?}, {rule:?}");
                assert!(!shows(&fill, Point::new(-3.0, -3.0), Vec2::new(1.0, 0.0), 4.0, cap, false, rule));
            }
        }
    }

    #[test]
    fn mesh_dot_ignores_internal_contours() {
        let mut path = PathData {
            subpaths: [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(25.0, 25.0, 75.0, 75.0)]
                .into_iter()
                .map(|r| {
                    craft_geom::SubPath::polyline(
                        &[Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)],
                        true,
                    )
                })
                .collect(),
        };
        for cap in [LineCap::Square, LineCap::Round] {
            for dir in [Vec2::new(1.0, 0.0), Vec2::new(0.6, 0.8)] {
                let fill = DotFill::new(&path, FillRule::NonZero);
                assert!(!shows(&fill, Point::new(25.0, 50.0), dir, 4.0, cap, false, FillRule::NonZero));
                assert!(shows(&fill, Point::new(0.0, 50.0), dir, 4.0, cap, false, FillRule::NonZero));
                let hole = DotFill::new(&path, FillRule::EvenOdd);
                assert!(shows(&hole, Point::new(25.0, 50.0), dir, 4.0, cap, false, FillRule::EvenOdd));
            }
        }
        path.subpaths = vec![craft_geom::SubPath::polyline(
            &[Point::new(-1e308, -1e308), Point::new(1e308, -1e308), Point::new(1e308, 1e308), Point::new(-1e308, 1e308)],
            true,
        )];
        let large = DotFill::new(&path, FillRule::NonZero);
        assert_eq!(
            large.shows(Point::new(1e308, 1e308), Vec2::new(1.0, 0.0), 1e300, (LineCap::Square, true), FillRule::NonZero, &DotWork::new()),
            Err(DotCheckError::Geometry)
        );
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    include!("../../tests/support/cmd/live/mesh/tests.rs");

    /// How many of `meshes` [`expand_meshes_within`] expands with the budget `left`.
    fn expand_meshes(d: &mut Document, meshes: &[NodeId], left: MeshBudget) -> Result<usize> {
        let expansion = MeshExpansion::default();
        expansion.left.set(left);
        expand_meshes_within(d, meshes, &expansion).map(|(count, _)| count)
    }

    /// The objects and anchor points that expanding the meshes `ids` takes.
    fn need(d: &Document, ids: &[NodeId]) -> MeshBudget {
        let mut need = MeshBudget { objects: 0, anchors: 0 };
        for n in ids.iter().filter_map(|id| d.node(*id)) {
            let NodeKind::Mesh(m) = &n.kind else { continue };
            let pieces = m.overlapping_pieces(8);
            need.objects += pieces.len();
            need.anchors += pieces.iter().map(|p| p.pts.len()).sum::<usize>();
        }
        need
    }

    #[test]
    fn meshes_under_leaves_the_keys_of_a_live_blend() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let (a, b, free) = (mesh(&mut s, 10.0), mesh(&mut s, 60.0), mesh(&mut s, 120.0));
        run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
        let blend = run(&mut s, "object.blend.make", json!({"steps": 1}))["id"].as_u64().map(NodeId).unwrap_or(a);
        run(&mut s, "select.set", json!({"ids": [blend.0, free.0]}));
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().map(NodeId).unwrap_or(a);
        let d = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        assert!(d.node(blend).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. })));
        assert_eq!(meshes_under(&d, &[group]), vec![free]);
    }

    #[test]
    fn a_mesh_in_a_group_that_wraps_text_expands_without_overlap() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = mesh(&mut s, 10.0);
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().map(NodeId).unwrap_or(a);
        let mut d = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        let NodeKind::Mesh(m) = d.node(a).map(|n| n.kind.clone()).unwrap_or_else(|| panic!("the mesh")) else { panic!("a mesh") };
        assert_ne!(m.pieces(8), m.overlapping_pieces(8));
        if let Some(n) = d.node_mut(group) {
            n.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
        }
        let budget = mesh_budget(&d);
        expand_meshes(&mut d, &[a], budget).unwrap_or_else(|e| panic!("{e}"));
        let outline = vectorcraft_doc::text::wrap_outline(d.node(group).unwrap_or_else(|| panic!("the group")));
        let anchors = |pieces: Vec<live::MeshPiece>| pieces.iter().map(|p| p.pts.len()).sum::<usize>();
        assert_eq!(outline.subpaths.iter().map(|sp| sp.anchors.len()).sum::<usize>(), anchors(m.pieces(8)));
    }

    /// A mesh with a 3D effect, or in a group with one, expands into pieces that meet, as the live mesh
    /// builds its solids from; one with another effect keeps the overlap.
    #[test]
    fn a_mesh_with_a_3d_effect_expands_without_overlap() {
        for (effect, on_group, meets) in
            [("threeD.extrude", false, true), ("threeD.revolve", false, true), ("threeD.rotate", true, true), ("stylize.feather", false, false)]
        {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            let a = mesh(&mut s, 10.0);
            if on_group {
                run(&mut s, "object.group", json!({}));
            }
            run(&mut s, "effect.apply", json!({"effect": effect, "item": null}));
            run(&mut s, "select.set", json!({"ids": [a.0]}));
            let NodeKind::Mesh(m) = s.doc().unwrap().doc.node(a).unwrap().kind.clone() else { panic!("a mesh") };
            let (meeting, overlapping) = (m.pieces(8), m.overlapping_pieces(8));
            assert_ne!(meeting, overlapping);
            run(&mut s, "object.mesh.expand", json!({}));
            let group = s.doc().unwrap().doc.node(a).unwrap().clone();
            let made: Vec<PathData> = group.children().unwrap().iter().filter_map(|c| c.path_data().cloned()).collect();
            let pieces = if meets { meeting } else { overlapping };
            let expected: Vec<PathData> = live::mesh_piece_nodes(&m, pieces).iter().filter_map(|c| c.path_data().cloned()).collect();
            assert!(!expected.is_empty(), "{effect}");
            assert_eq!(made, expected, "{effect}, on the group: {on_group}");
        }
    }

    /// The Pathfinder effect of a mesh stays on its pieces only to combine the faces of its 3D effect:
    /// not where the mesh has more pieces than that effect takes, nor without a 3D effect.
    #[test]
    fn an_expanded_mesh_keeps_its_pathfinder_effect_only_for_3d_faces() {
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0));
        let grid = |cells: u32| GradientMesh::for_path_with(&square, cells, cells, &|p| (Color::rgb((p.x / 90.0) as f32, 0.5, 0.5), 1.0)).unwrap();
        assert!(grid(9).pieces(8).len() > MAX_THREE_D_MEMBERS);
        let rows: [(u32, &[&str], &[&str]); _] = [
            (2, &["threeD.extrude", "pathfinder.add"], &["threeD.extrude", "pathfinder.add"]),
            (9, &["threeD.extrude", "pathfinder.add"], &["threeD.extrude"]),
            (2, &["pathfinder.add"], &[]),
        ];
        for (cells, effects, kept) in rows {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            let a = mesh(&mut s, 10.0);
            let mut d = (*s.doc().unwrap().doc).clone();
            let n = d.node_mut(a).unwrap();
            n.kind = NodeKind::Mesh(grid(cells));
            n.appearance.effects = effects.iter().map(|id| vectorcraft_render::effects::new_effect(id, &json!({})).unwrap()).collect();
            let budget = mesh_budget(&d);
            assert_eq!(expand_meshes(&mut d, &[a], budget).unwrap(), 1);
            let made = d.node(a).unwrap();
            let ids: Vec<&str> = made.appearance.effects.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, kept, "{cells} by {cells}, with {effects:?}");
            assert!(!made.extras().object_pieces, "{cells} by {cells}: a document holds no marked group");
        }
    }

    /// A mesh of more pieces than a 3D effect takes draws flat with one, so it expands with the overlap.
    #[test]
    fn a_mesh_too_large_for_its_3d_effect_expands_with_the_overlap() {
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0));
        let m = GradientMesh::for_path_with(&square, 9, 9, &|p| (Color::rgb((p.x / 90.0) as f32, 0.5, 0.5), 1.0)).unwrap();
        assert!(m.pieces(8).len() > MAX_THREE_D_MEMBERS);
        let effect = vectorcraft_render::effects::new_effect("threeD.extrude", &json!({})).unwrap();
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = mesh(&mut s, 10.0);
        let mut d = (*s.doc().unwrap().doc).clone();
        let n = d.node_mut(a).unwrap();
        n.kind = NodeKind::Mesh(m.clone());
        n.appearance.effects.push(effect);
        let budget = mesh_budget(&d);
        assert_eq!(expand_meshes(&mut d, &[a], budget).unwrap(), 1);
        let outlines = |pieces: Vec<&Node>| pieces.iter().filter_map(|c| c.path_data().cloned()).collect::<Vec<PathData>>();
        let made = outlines(d.node(a).unwrap().children().unwrap().iter().map(|c| &**c).collect());
        let nodes = live::mesh_piece_nodes(&m, m.overlapping_pieces(8));
        assert!(!made.is_empty());
        assert!(made == outlines(nodes.iter().collect()), "the overlapping pieces");
    }

    /// The other members of a group with a 3D effect count too: a mesh that the effect would take alone
    /// expands with the overlap when the group has one object too many for its solids.
    #[test]
    fn a_mesh_in_a_group_too_large_for_its_3d_effect_expands_with_the_overlap() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = mesh(&mut s, 10.0);
        let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "item": null}));
        let base = (*s.doc().unwrap().doc).clone();
        let NodeKind::Mesh(m) = base.node(a).unwrap().kind.clone() else { panic!("a mesh") };
        let (meeting, overlapping) = (m.pieces(8), m.overlapping_pieces(8));
        assert_ne!(meeting, overlapping);
        let room = MAX_THREE_D_MEMBERS - meeting.len();
        for (others, pieces) in [(room, meeting), (room + 1, overlapping)] {
            let mut d = base.clone();
            for _ in 0..others {
                let path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
                let filled = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                let other = Node::path(d.alloc_id(), path, filled);
                d.node_mut(group).unwrap().children_mut().unwrap().push(std::sync::Arc::new(other));
            }
            let budget = mesh_budget(&d);
            assert_eq!(expand_meshes(&mut d, &[a], budget).unwrap(), 1);
            let made: Vec<PathData> = d.node(a).unwrap().children().unwrap().iter().filter_map(|c| c.path_data().cloned()).collect();
            let expected: Vec<PathData> = live::mesh_piece_nodes(&m, pieces).iter().filter_map(|c| c.path_data().cloned()).collect();
            assert!(!expected.is_empty());
            assert!(made == expected, "beside {others} other objects");
        }
    }

    /// A shape with too many points for a solid leaves its group flat, though the effect takes every
    /// object in it: a mesh beside one expands with the overlap, and beside a smaller one without.
    #[test]
    fn a_mesh_beside_a_shape_past_the_limits_of_a_solid_expands_with_the_overlap() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = mesh(&mut s, 10.0);
        let group = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        let base = (*s.doc().unwrap().doc).clone();
        let NodeKind::Mesh(m) = base.node(a).unwrap().kind.clone() else { panic!("a mesh") };
        let outlines = |pieces: Vec<live::MeshPiece>| -> Vec<PathData> {
            live::mesh_piece_nodes(&m, pieces).iter().filter_map(|c| c.path_data().cloned()).collect()
        };
        let (meeting, overlapping) = (outlines(m.pieces(8)), outlines(m.overlapping_pieces(8)));
        assert!(!meeting.is_empty() && meeting != overlapping);
        for (effect, corners, meets) in [
            ("threeD.extrude", 64, true),
            ("threeD.extrude", 70_000, false),
            ("threeD.inflate", 70_000, false),
            ("threeD.rotate", 70_000, false),
            ("threeD.revolve", 70_000, false),
        ] {
            let mut d = base.clone();
            let corner = |k: usize| {
                let (s, c) = (k as f64 * std::f64::consts::TAU / corners as f64).sin_cos();
                Point::new(20_000.0 + 10_000.0 * c, 20_000.0 + 10_000.0 * s)
            };
            let polygon = PathData::single(craft_geom::SubPath::polyline(&(0..corners).map(corner).collect::<Vec<_>>(), true));
            let filled = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let other = Node::path(d.alloc_id(), polygon, filled);
            let g = d.node_mut(group).unwrap();
            g.children_mut().unwrap().push(std::sync::Arc::new(other));
            g.appearance.effects.push(vectorcraft_render::effects::new_effect(effect, &json!({})).unwrap());
            assert!(takes_three_d_art(Some(&d), d.node(group).unwrap()), "{effect}, {corners} corners");
            assert_eq!(draws_solids(&d, d.node(group).unwrap()), meets, "{effect}, {corners} corners");
            let budget = mesh_budget(&d);
            assert_eq!(expand_meshes(&mut d, &[a], budget).unwrap(), 1);
            let made: Vec<PathData> = d.node(a).unwrap().children().unwrap().iter().filter_map(|c| c.path_data().cloned()).collect();
            assert!(made == if meets { meeting.clone() } else { overlapping.clone() }, "{effect}, {corners} corners");
        }
    }

    /// Revolve sweeps every edge of the pieces into many faces, so a mesh with few enough pieces for
    /// the effect can still have too many edges for its surface: it draws flat and expands with the overlap.
    #[test]
    fn a_mesh_with_too_many_edges_for_its_revolve_expands_with_the_overlap() {
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0));
        let m = GradientMesh::for_path_with(&square, 5, 5, &|p| (Color::rgb((p.x / 90.0) as f32, 0.5, 0.5), 1.0)).unwrap();
        assert!(m.pieces_within(8, MAX_THREE_D_MEMBERS).is_some());
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = mesh(&mut s, 10.0);
        let mut d = (*s.doc().unwrap().doc).clone();
        let n = d.node_mut(a).unwrap();
        n.kind = NodeKind::Mesh(m.clone());
        n.appearance.effects.push(vectorcraft_render::effects::new_effect("threeD.revolve", &json!({})).unwrap());
        assert!(takes_three_d_art(Some(&d), d.node(a).unwrap()));
        let budget = mesh_budget(&d);
        assert_eq!(expand_meshes(&mut d, &[a], budget).unwrap(), 1);
        let made: Vec<PathData> = d.node(a).unwrap().children().unwrap().iter().filter_map(|c| c.path_data().cloned()).collect();
        let nodes = live::mesh_piece_nodes(&m, m.overlapping_pieces(8));
        let expected: Vec<PathData> = nodes.iter().filter_map(|c| c.path_data().cloned()).collect();
        assert!(!expected.is_empty());
        assert!(made == expected, "the overlapping pieces");
    }

    #[test]
    fn the_saved_size_counts_masks_and_the_outlines_text_wraps_around() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Area type", "area": {"width": 180, "height": 180}}));
        let a = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40}))["id"].as_u64().map(NodeId).unwrap_or(NodeId(0));
        let mut d = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        let (objects, anchors) = saved_size(&d);
        let copy = d.node(a).cloned().unwrap_or_else(|| panic!("the rectangle"));
        if let Some(n) = d.node_mut(a) {
            n.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
        }
        let wrapped = saved_size(&d);
        assert_eq!(wrapped, (objects, anchors + vectorcraft_doc::text::wrap_work(&d)));
        assert!(wrapped.1 > anchors, "the type copies the outline");
        assert!(check_saved_size(&d, objects, wrapped.1).is_ok());
        let err = check_saved_size(&d, objects, wrapped.1 - 1).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains(TOO_MANY_MESH_PIECES), "{err}");
        if let Some(n) = d.node_mut(a) {
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(copy, true)));
        }
        let masked = saved_size(&d);
        assert_eq!(masked.0, wrapped.0 + 1, "the mask's art");
        assert!(masked.1 > wrapped.1);
    }

    #[test]
    fn the_saved_size_counts_graph_art_and_text_baselines() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let id = run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Curve"}))["id"].as_u64().map(NodeId).unwrap();
        let mut d = (*s.doc().unwrap().doc).clone();
        let (objects, points) = saved_size(&d);
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 30.0));
        let NodeKind::Text(text) = &mut d.node_mut(id).unwrap().kind else { panic!("text fixture") };
        text.kind = vectorcraft_doc::text::TextKind::OnPath { path: path.clone(), start: 0.0, end: None };
        assert_eq!(saved_size(&d), (objects, points + 4));

        let art = Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default_art());
        d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Marker".into(), art: std::sync::Arc::new(art) });
        assert_eq!(saved_size(&d), (objects + 1, points + 8));
        assert!(check_saved_size(&d, objects, points + 8).is_err());
        assert!(check_saved_size(&d, objects + 1, points + 7).is_err());
        assert!(check_saved_size(&d, objects + 1, points + 8).is_ok());
    }

    #[test]
    fn a_mesh_in_a_knockout_group_expands_into_one_element_of_it() {
        use vectorcraft_doc::Knockout;
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = mesh(&mut s, 10.0);
        let group = run(&mut s, "object.group", json!({}))["id"].as_u64().map(NodeId).unwrap_or(a);
        let base = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        for (around, elements) in [(Knockout::On, 1), (Knockout::Neutral, need(&base, &[a]).objects)] {
            let mut d = base.clone();
            if let Some(n) = d.node_mut(group) {
                n.knockout = around;
            }
            let budget = mesh_budget(&d);
            expand_meshes(&mut d, &[a], budget).unwrap_or_else(|e| panic!("{e}"));
            let members = d.node(group).and_then(|n| n.children()).unwrap_or_else(|| panic!("the group"));
            assert_eq!(Node::knockout_elements(members).len(), elements, "{around:?}");
        }
    }

    /// Expand Gradient Mesh with Global Edit on expands the other members too. When wrapping the area type
    /// below around all the pieces is too much work, or the pieces are too many to join for a negative offset,
    /// the expanded members lose their text wrap with a warning.
    #[test]
    fn global_edit_peers_of_an_expanded_mesh_drop_a_text_wrap_past_the_work_limit() {
        use vectorcraft_doc::TextWrap;
        use vectorcraft_doc::text::MAX_WRAP_WORK;

        use crate::cmd::textwrap::FitLimit;

        for (limit, offset, kept) in [(MAX_WRAP_WORK, 3.0, true), (30, 3.0, false), (MAX_WRAP_WORK, -2.0, false)] {
            let wrap = TextWrap { offset, invert: false };
            let limit_and_offset = format!("{limit}, {offset} pt");
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            run(&mut s, "text.create", json!({"x": 0, "y": 0, "text": "word ".repeat(20), "size": 12, "area": {"width": 200, "height": 100}}));
            let [a, b] = [10, 100].map(|x| {
                let id = run(&mut s, "shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40}))["id"].as_u64().unwrap();
                run(&mut s, "object.textWrap.make", json!({"ids": [id], "offset": wrap.offset}));
                // Shading from black to white leaves each patch in all of its pieces.
                run(&mut s, "paint.setFill", json!({"ids": [id], "color": "#000000"}));
                id
            });
            run(&mut s, "select.set", json!({"ids": [a]}));
            assert_eq!(run(&mut s, "select.globalEdit", json!({}))["count"], 2, "{limit_and_offset}");
            run(&mut s, "object.mesh.create", json!({"rows": 2, "cols": 2, "appearance": "center"}));
            let outlines = [a, b].map(|id| {
                let d = &s.doc().unwrap().doc;
                let Some(NodeKind::Mesh(m)) = d.node(NodeId(id)).map(|n| &n.kind) else { panic!("{limit_and_offset}: object {id} is a mesh") };
                let [meeting, overlapping] = [m.pieces(8), m.overlapping_pieces(8)].map(|pieces| outlines_of(&live::mesh_piece_nodes(m, pieces)));
                assert_ne!(meeting, overlapping, "{limit_and_offset}: object {id}");
                assert!(meeting.len() > 200, "{limit_and_offset}: object {id} has {} pieces", meeting.len());
                if kept { meeting } else { overlapping }
            });
            let reply = {
                let _limit = FitLimit::set(limit);
                run(&mut s, "object.mesh.expand", json!({}))
            };
            let d = &s.doc().unwrap().doc;
            for (id, outlines) in [a, b].into_iter().zip(outlines) {
                let n = d.node(NodeId(id)).unwrap();
                assert!(matches!(n.kind, NodeKind::Group { .. }), "{limit_and_offset}: object {id}");
                assert_eq!(n.extras().wrap, kept.then_some(wrap), "{limit_and_offset}: object {id}");
                let children: Vec<Node> = n.children().unwrap().iter().map(|c| (**c).clone()).collect();
                assert_eq!(outlines_of(&children), outlines, "{limit_and_offset}: the pieces of object {id}");
            }
            assert_eq!(reply["warning"].is_string(), !kept, "{limit_and_offset}: {reply}");
        }
    }

    /// The outline of each of `pieces`.
    fn outlines_of(pieces: &[Node]) -> Vec<PathData> {
        pieces.iter().filter_map(|n| n.path_data().cloned()).collect()
    }

    /// The pieces of a group without a text wrap keep the outlines that meet when the longer ones that
    /// overlap would take more anchor points than are left, and keep their ids when they get those.
    #[test]
    fn pieces_overlap_within_the_anchor_points_that_are_left() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = mesh(&mut s, 10.0);
        let mut before = s.doc().map(|st| (*st.doc).clone()).unwrap();
        let mut unwrapped = before.clone();
        before.node_mut(a).unwrap().extras_mut().wrap = Some(vectorcraft_doc::TextWrap { offset: 3.0, invert: false });
        let budget = mesh_budget(&unwrapped);
        expand_meshes(&mut unwrapped, &[a], budget).unwrap();
        let mut d = before.clone();
        expand_meshes(&mut d, &[a], budget).unwrap();
        d.node_mut(a).unwrap().extras_mut().wrap = None;

        let pieces = |d: &Document| -> Vec<Node> { d.node(a).unwrap().children().unwrap().iter().map(|c| (**c).clone()).collect() };
        let ids = |pieces: &[Node]| pieces.iter().map(|n| n.id).collect::<Vec<_>>();
        let (meeting, wanted) = (pieces(&d), outlines_of(&pieces(&unwrapped)));
        let own = ids(&meeting);
        assert_ne!(outlines_of(&meeting), wanted);
        // The command has made all that it may.
        let expansion = MeshExpansion::default();
        assert_eq!(overlap_unwrapped_pieces(&before, &mut d, &[a], &expansion), []);
        assert_eq!(pieces(&d), meeting);
        expansion.left.set(budget);
        assert_eq!(overlap_unwrapped_pieces(&before, &mut d, &[a], &expansion), [a]);
        assert_eq!(outlines_of(&pieces(&d)), wanted);
        let anchors = |outlines: Vec<PathData>| outlines.iter().flat_map(|p| &p.subpaths).map(|sp| sp.anchors.len()).sum::<usize>();
        let added = anchors(wanted).saturating_sub(anchors(outlines_of(&meeting)));
        assert_eq!(budget.anchors - expansion.left.get().anchors, added);
        assert_eq!(ids(&pieces(&d)), own);
    }

    #[test]
    fn expanding_meshes_past_the_limit_expands_none_of_them() {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let (a, b) = (mesh(&mut s, 10.0), mesh(&mut s, 100.0));
        let mut d = s.doc().map(|st| (*st.doc).clone()).unwrap_or_else(|e| panic!("{e}"));
        let (before_objects, _) = saved_size(&d);
        let both = need(&d, &[a, b]);
        assert!(need(&d, &[a]).objects > 2, "the shaded mesh is cut into several pieces");
        for short in [MeshBudget { objects: both.objects - 1, ..both }, MeshBudget { anchors: both.anchors - 1, ..both }] {
            let err = expand_meshes(&mut d, &[a, b], short).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(err.contains(TOO_MANY_MESH_PIECES), "{err}");
            for id in [a, b] {
                assert!(d.node(id).is_some_and(is_mesh), "the first mesh, which fits, stays a mesh too");
            }
        }
        assert_eq!(expand_meshes(&mut d, &[a, b], both).ok(), Some(2), "exactly enough");
        assert_eq!(saved_size(&d).0 - before_objects, both.objects, "only the new pieces use the budget");
        assert!(d.node(a).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. })));
    }

    /// Keeps the limits that [`save_limits`] gives in place until it is dropped.
    struct SaveLimits(Option<(usize, usize)>);

    impl SaveLimits {
        fn set(limits: Option<(usize, usize)>) -> Self {
            Self(TEST_SAVE_LIMITS.replace(limits))
        }
    }

    impl Drop for SaveLimits {
        fn drop(&mut self) {
            TEST_SAVE_LIMITS.set(self.0);
        }
    }

    /// The document holds more anchor points than one chunk of a file, which only the web app refuses to save.
    #[test]
    fn meshes_expand_in_a_document_longer_than_one_chunk_of_a_file() {
        use std::sync::Arc;

        let most = craft_geom::path::MAX_READ_ANCHORS;
        for command in ["object.mesh.expand", "object.expand"] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            let a = mesh(&mut s, 10.0);
            // The graph designs share one path, so the test holds few anchor points in memory.
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let block = 1 << 16;
            let path = PathData::single(craft_geom::SubPath::polyline(&vec![Point::ORIGIN; block], false));
            let art = Arc::new(Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default_art()));
            for k in 0..=most / block {
                d.graph_designs.push(vectorcraft_doc::GraphDesign { name: format!("Marker {k}"), art: art.clone() });
            }
            assert!(saved_size(d).1 > most);

            let web = SaveLimits::set(Some((vectorcraft_doc::node::MAX_READ_NODES, most)));
            let error = s.execute(command, &json!({})).unwrap_err();
            assert!(error.to_string().contains(TOO_MANY_MESH_PIECES), "{command}: {error}");
            assert!(s.doc().unwrap().doc.node(a).is_some_and(is_mesh), "{command}: the mesh stays");
            drop(web);

            let _desktop = SaveLimits::set(None);
            let budget = mesh_budget(&s.doc().unwrap().doc);
            assert_eq!((budget.objects, budget.anchors), (live::MAX_GENERATED, most), "{command}: what one command may make");
            run(&mut s, command, json!({}));
            let expanded = s.doc().unwrap().doc.node(a).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. }));
            assert!(expanded, "{command}: the mesh is a group of pieces");
        }
    }

    /// The pieces fit, but the outlines that the text then wraps around take the document past the limit.
    #[test]
    fn expansion_is_undone_when_text_wraps_take_the_document_past_the_save_limits() {
        for command in ["object.mesh.expand", "object.expand"] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Area type", "area": {"width": 180, "height": 180}}));
            let a = mesh(&mut s, 20.0);
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            d.node_mut(a).unwrap().extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
            let NodeKind::Mesh(m) = &d.node(a).unwrap().kind else { panic!("a mesh") };
            let pieces = m.pieces(8).iter().map(|p| p.pts.len()).sum::<usize>();
            let _limits = SaveLimits::set(Some((usize::MAX, saved_size(d).1 + pieces)));
            assert_eq!(mesh_budget(d).anchors, pieces, "{command}: the pieces fit");

            let error = s.execute(command, &json!({})).unwrap_err();
            assert!(error.to_string().contains(TOO_MANY_MESH_PIECES), "{command}: {error}");
            assert!(s.doc().unwrap().doc.node(a).is_some_and(is_mesh), "{command}: the mesh stays");
        }
    }

    #[test]
    fn mesh_global_edit_expansion_rolls_back_when_peers_exceed_the_budget() {
        use std::sync::Arc;

        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        let a = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40}))["id"].as_u64().unwrap();
        let b = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 10, "width": 40, "height": 40}))["id"].as_u64().unwrap();
        run(&mut s, "select.set", json!({"ids": [a]}));
        assert_eq!(run(&mut s, "select.globalEdit", json!({}))["count"], 2);
        run(&mut s, "object.mesh.create", json!({"rows": 1, "cols": 1}));
        let (a, b) = (NodeId(a), NodeId(b));

        let before = s.doc().unwrap();
        let model = need(&before.doc, &[a]);
        let peer = need(&before.doc, &[b]);
        assert!(model.anchors > 0 && peer.anchors > 0);
        let _limits = SaveLimits::set(Some((usize::MAX, saved_size(&before.doc).1 + model.anchors)));
        let budget = mesh_budget(&before.doc);
        assert_eq!(budget.anchors, model.anchors, "the selected mesh fits on its own");
        assert!(budget.objects >= model.objects + peer.objects);

        let doc = before.doc.clone();
        let selection = before.selection.clone();
        let (undo, redo) = (before.history.undo.len(), before.history.redo.len());
        let error = s.execute("object.mesh.expand", &json!({})).unwrap_err();
        assert!(error.to_string().contains(TOO_MANY_MESH_PIECES), "{error}");
        let after = s.doc().unwrap();
        assert!(Arc::ptr_eq(&after.doc, &doc), "the whole document is restored");
        assert_eq!(after.selection, selection);
        assert_eq!((after.history.undo.len(), after.history.redo.len()), (undo, redo));
    }
}
