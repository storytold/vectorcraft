//! Live Paint groups: a group on `%_` lines holding the source paths, whose dictionary has the
//! planar map in an entry that starts with [`MAP`]; the painted faces, then the painted edges, on
//! plain lines; then the plug-in's `(name) … XP`, and the group's own name and transparency. The
//! file doesn't draw the source paths, and writes no path for an unpainted face or edge.
//!
//! The map's own fragments aren't read. The faces and edges are found from the source paths, and
//! each takes the paint of the drawn path that lies on it. The entries read are Gap Detection
//! ([`DETECT`]) and the widest gap it closes ([`LENGTH`]): the bits of a 32-bit float, as an
//! integer, in hundredths of a point.
//!
//! The group opens live only when its faces and edges draw what the file draws. Any other stays a
//! group of its drawn art, its source paths hidden.

use craft_geom::SubPath;
use craft_pathops as po;
use vectorcraft_doc::appearance::{AppearanceItem, FillLayer, LineCap, LineJoin, StrokeAlign, StrokeLayer};
use vectorcraft_doc::live_paint::{EDGE_NAME, FACE_NAME, LIVE_PAINT_NAME, SOURCES_NAME};
use vectorcraft_doc::{Appearance, GapOptions, GapSize, StrokeGradientMode};

use super::legacy_object::last_kept;
use super::trace::plain_group;
use super::types::MAX_NODES;
use super::{Arc, BezPath, BlendMode, FillRule, Knockout, Node, NodeId, NodeKind, Obj, Paint, PathData, Point, Reader, Rect, V};

/// The plug-in group that holds a Live Paint group.
pub(super) const PLUGIN: &str = "Adobe Planar Group"; // brand-ok: the plug-in group name the files use
/// What the key of the planar map in the source group's dictionary starts with.
const MAP: &str = "Adobe Planar Map Input"; // brand-ok: the key's name in the files
/// Gap Detection.
const DETECT: &str = "Adobe Planar Map Gap Detect On"; // brand-ok: the key's name in the files
/// The widest gap Gap Detection closes.
const LENGTH: &str = "Adobe Planar Map Gap Length 2"; // brand-ok: the key's name in the files
/// The planar map's units in a point.
const UNITS: f64 = 100.0;
/// The note for a Live Paint group that keeps its drawn art.
pub(super) const DRAWN: &str = "a Live Paint group VectorCraft couldn't read as live paint comes in as its drawn art, with its original paths hidden";

/// How far, in points, a drawn path may lie from the face or edge it paints.
const NEAR: f64 = 0.05;
/// How much of a stroke's corner, in square points, may go undrawn where two edges meet at it.
const CORNER: f64 = 0.25;
/// How many path segments and bounds the matching may look at in one file.
const MAX_WORK: usize = 40_000_000;

/// The Live Paint group being read, and the work spent on those before it.
#[derive(Debug, Default)]
pub(super) struct LivePaints {
    /// The one whose source paths were read last, waiting for its drawn art and its `XP`.
    pub(super) pending: Option<PendingLivePaint>,
    /// Matching work spent across the file and its definitions.
    pub(super) work: Work,
}

/// Source paths waiting for their drawn art and the group's `XP`.
#[derive(Debug)]
pub(super) struct PendingLivePaint {
    /// The group holding the source paths.
    source: NodeId,
    /// Where the container the group is in starts in the data ([`super::types::Frame::start`]).
    container: usize,
    /// `None` when the gap settings can't be read.
    gaps: Option<GapOptions>,
}

/// The segments and bounds looked at so far ([`MAX_WORK`]).
#[derive(Debug, Default)]
pub(super) struct Work(usize);

impl Work {
    /// Count `n` more; `None` past the limit.
    fn spend(&mut self, n: usize) -> Option<()> {
        self.0 = self.0.saturating_add(n);
        (self.0 <= MAX_WORK).then_some(())
    }
}

/// Read the source group's Gap Options at the document scale, defaulting omitted entries.
fn gap_options(o: &Obj, scale: f64) -> Option<GapOptions> {
    let mut options = GapOptions::default();
    if let Some(vals) = o.get(DETECT) {
        options.detect = match vals.iter().find_map(V::num)? {
            0.0 => false,
            1.0 => true,
            _ => return None,
        };
    }
    options.size = match o.get(LENGTH) {
        Some(vals) => gap_size(vals, scale, options.detect)?,
        // A default too wide at this scale matters only with detection on.
        None => sized(options.size.points() * scale).or((!options.detect).then_some(options.size))?,
    };
    Some(options)
}

/// The preset or custom size that closes gaps of `points`; `None` past the widest.
fn sized(points: f64) -> Option<GapSize> {
    if !(0.0..=GapSize::MAX).contains(&points) {
        return None;
    }
    let preset = GapSize::PRESETS.iter().map(|(size, _)| *size).find(|size| (size.points() - points).abs() < 0.0005);
    Some(preset.unwrap_or(GapSize::Custom(points)))
}

/// Decode the gap length, using the default for zero with detection off.
fn gap_size(vals: &[V], scale: f64, detect: bool) -> Option<GapSize> {
    let bits = vals.iter().find_map(|v| match v {
        V::Name(n) => n.parse::<u32>().ok(),
        V::Num(n) => (n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n)).then_some(*n as u32),
        _ => None,
    })?;
    let points = f64::from(f32::from_bits(bits)) / UNITS * scale;
    if points == 0.0 {
        return (!detect).then_some(GapSize::default());
    }
    sized(points)
}

/// A drawn path with a fill or a stroke that shows.
struct Drawn<'a> {
    node: &'a Node,
    path: PathData,
    rule: FillRule,
    outline: BezPath,
    bounds: Rect,
    segments: usize,
}

/// The outline of a path or compound path that is neither a guide nor a clipping path.
fn outline(n: &Node) -> Option<(PathData, FillRule)> {
    match &n.kind {
        NodeKind::Path { path, rule, guide: false, clipping: false, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            let subs = children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect();
            Some((PathData::new(subs), *rule))
        }
        _ => None,
    }
}

fn segments(path: &PathData) -> usize {
    path.subpaths.iter().map(|sp| sp.segment_count()).sum()
}

/// Does `i` draw: it is shown and has paint, and a stroke has a weight?
fn row_draws(i: &AppearanceItem) -> bool {
    match i {
        AppearanceItem::Fill(f) => f.visible && !f.paint.is_none() && f.opacity > 0.0,
        AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.opacity > 0.0 && s.width > 0.0,
    }
}

/// Does `i` draw, and can what is behind show through it? A gradient or a pattern can have clear
/// parts.
fn faint_row(i: &AppearanceItem) -> bool {
    row_draws(i) && (i.opacity() < 1.0 || i.blend() != BlendMode::Normal || i.paint().color().is_none())
}

/// Can what is behind show through a row that `n` draws?
fn faint(n: &Node) -> bool {
    n.opacity < 1.0 || n.blend != BlendMode::Normal || n.appearance.items.iter().any(faint_row)
}

/// The drawn faces and edges in `n`, back to front, and none where the drawn art has something
/// else in it, or a face in front of an edge.
fn drawn_parts<'a>(n: &'a Node, fills: &mut Vec<Drawn<'a>>, strokes: &mut Vec<Drawn<'a>>) -> Option<()> {
    if let NodeKind::Group { children, .. } = &n.kind {
        let before = strokes.len();
        children.iter().try_for_each(|c| drawn_parts(c, fills, strokes))?;
        // Without its group, a knockout group around the Live Paint group would knock out strokes
        // that show through each other here. Faces don't overlap.
        let shows_through = strokes.get(before..).is_some_and(|s| s.iter().any(|d| faint(d.node)));
        let plain = plain_group(n, Knockout::Neutral) || (plain_group(n, Knockout::Off) && !shows_through);
        return plain.then_some(());
    }
    let (path, rule) = outline(n)?;
    let effects = n.appearance.items.iter().any(|i| match i {
        AppearanceItem::Fill(f) => !f.effects.is_empty(),
        AppearanceItem::Stroke(s) => !s.effects.is_empty(),
    });
    if !n.visible || effects || !n.appearance.effects.is_empty() || !n.extras().only_ports() {
        return None;
    }
    let (mut fill, mut stroke) = (false, false);
    // Appearance rows paint from back to front.
    for row in n.appearance.items.iter().filter(|i| n.opacity > 0.0 && row_draws(i)) {
        if row.is_fill() {
            if stroke {
                return None;
            }
            fill = true;
        } else {
            stroke = true;
        }
    }
    // Apart, a fill and a stroke of one path would show through each other, and in a knockout group
    // the stroke would knock out the fill it shows. A fill under an opaque stroke draws the same.
    let see_through = || n.opacity < 1.0 || n.blend != BlendMode::Normal || n.appearance.items.iter().any(|i| !i.is_fill() && faint_row(i));
    if fill && stroke && see_through() {
        return None;
    }
    let Some(bounds) = path.bounds() else { return Some(()) };
    let part = || Drawn { node: n, outline: path.to_bezpath(), rule, bounds, segments: segments(&path), path: path.clone() };
    if fill {
        if !strokes.is_empty() {
            return None;
        }
        fills.push(part());
    }
    if stroke {
        strokes.push(part());
    }
    Some(())
}

/// The paths and compound paths among the source paths `n`, back to front, those that don't show
/// left out; `None` with an object that isn't one.
fn source_paths<'a>(n: &'a Node, out: &mut Vec<&'a Node>) -> Option<()> {
    match &n.kind {
        NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. } => {
            if n.visible {
                out.push(n);
            }
            Some(())
        }
        NodeKind::Group { children, clip: false } => {
            if n.visible {
                children.iter().try_for_each(|c| source_paths(c, out))?;
            }
            Some(())
        }
        _ => None,
    }
}

/// Does `d` fill the covered area within the tolerance?
fn drawn_area(d: &Drawn, covered: f64, tolerance: f64) -> bool {
    let matches = |area: f64| (area - covered).abs() <= tolerance;
    if let [only] = d.path.subpaths.as_slice()
        && only.closed
        && matches(kurbo::Shape::area(&d.outline).abs())
    {
        return true;
    }
    po::try_area(&d.path, d.rule).is_ok_and(matches)
}

/// The area of a face: its outer contour, which comes first, without its holes.
fn face_area(face: &PathData) -> f64 {
    let mut areas = face.subpaths.iter().map(|sp| {
        let mut outline = BezPath::new();
        sp.to_bezpath_into(&mut outline);
        kurbo::Shape::area(&outline).abs()
    });
    areas.next().unwrap_or(0.0) - areas.sum::<f64>()
}

/// Charge for finding a point inside a face.
fn spend_interior_point(path: &PathData, work: &mut Work) -> Option<()> {
    use kurbo::{ParamCurve, ParamCurveExtrema};

    // Match craft-pathops' scanlines. Each crossing can lead to a full winding pass.
    const FRACTIONS: [f64; 9] = [0.5, 0.25, 0.75, 0.125, 0.375, 0.625, 0.875, 0.0625, 0.9375];
    let n = segments(path) + path.subpaths.len();
    work.spend(n.saturating_mul(FRACTIONS.len()))?;
    let Some(bb) = path.bounds() else { return Some(()) };
    let lines = FRACTIONS.map(|f| bb.y0 + bb.height() * (f + 0.0061803));
    let crossings: usize = path
        .to_bezpath()
        .segments()
        .map(|seg| {
            let mut y0 = seg.start().y;
            seg.extrema()
                .into_iter()
                .chain([1.0])
                .map(|t| {
                    let y1 = if t < 1.0 { seg.eval(t).y } else { seg.end().y };
                    let hits = lines.iter().filter(|&&y| (y0 <= y) != (y1 <= y)).count();
                    y0 = y1;
                    hits
                })
                .sum::<usize>()
        })
        .sum();
    let closures = path.subpaths.iter().filter(|sp| !sp.closed).count() * lines.len();
    let crossings = crossings + closures;
    let sort = (usize::BITS - crossings.leading_zeros()) as usize;
    // A curve crossing takes up to 52 halvings before sorting and testing winding.
    work.spend(crossings.saturating_mul(n + sort + 54))
}

/// The drawn faces and edges, the scale they are drawn at and how near they have to be.
struct Matching<'a> {
    fills: Vec<Drawn<'a>>,
    strokes: Vec<Drawn<'a>>,
    scale: f64,
    near: f64,
}

/// A face or an edge, with the place of the drawn path that paints it, `None` for an unpainted one.
type Found = (Option<usize>, PathData);

impl Matching<'_> {
    /// The front drawn face at `p`.
    fn fill_at(&self, p: Point, work: &mut Work) -> Option<Option<usize>> {
        work.spend(self.fills.len())?;
        for (i, d) in self.fills.iter().enumerate().rev().filter(|(_, d)| d.bounds.contains(p)) {
            work.spend(d.segments)?;
            let winding = kurbo::Shape::winding(&d.outline, p);
            let inside = if d.rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
            if inside {
                return Some(Some(i));
            }
        }
        Some(None)
    }

    /// The front drawn edge that all of `points` lie on.
    fn stroke_along(&self, points: &[Point], work: &mut Work) -> Option<Option<usize>> {
        work.spend(self.strokes.len())?;
        for (i, d) in self.strokes.iter().enumerate().rev() {
            work.spend(points.len())?;
            let bounds = d.bounds.inflate(self.near, self.near);
            if points.is_empty() || !points.iter().all(|p| bounds.contains(*p)) {
                continue;
            }
            work.spend(d.segments.saturating_mul(points.len()))?;
            if points.iter().all(|p| d.path.nearest(*p).is_some_and(|n| n.4 <= self.near)) {
                return Some(Some(i));
            }
        }
        Some(None)
    }

    /// The faces `regions` with the drawn face over each, when they cover what the drawn ones do.
    fn faces(&self, regions: Vec<po::Region>, work: &mut Work) -> Option<Vec<Found>> {
        if self.fills.is_empty() {
            return Some(regions.into_iter().map(|r| (None, r.path)).collect());
        }
        let mut under: Vec<Vec<usize>> = vec![vec![]; self.fills.len()];
        let mut found: Vec<Found> = vec![];
        for r in regions {
            spend_interior_point(&r.path, work)?;
            let at = match po::interior_point(&r.path) {
                Some(p) => self.fill_at(p, work)?,
                None => None,
            };
            if let Some(u) = at.and_then(|i| under.get_mut(i)) {
                u.push(found.len());
            }
            found.push((at, r.path));
        }
        for (d, under) in self.fills.iter().zip(&under) {
            let faces: Vec<&PathData> = under.iter().filter_map(|&f| found.get(f)).map(|(_, path)| path).collect();
            let covered: f64 = faces.iter().map(|f| face_area(f)).sum();
            if !drawn_area(d, covered, d.path.length() * self.near) || !self.outlined_by(&d.path, &faces, work)? {
                return None;
            }
        }
        Some(found)
    }

    /// Does each subpath of `drawn` run along the rebuilt paths?
    fn outlined_by(&self, drawn: &PathData, paths: &[&PathData], work: &mut Work) -> Option<bool> {
        let cost: usize = paths.iter().map(|p| segments(p) + p.subpaths.len()).sum();
        work.spend(drawn.subpaths.len())?;
        for p in drawn.subpaths.iter().flat_map(points_on) {
            work.spend(cost.max(1))?;
            if !paths.iter().any(|path| path.nearest(p).is_some_and(|n| n.4 <= self.near)) {
                return Some(false);
            }
        }
        Some(true)
    }

    /// The edges `shapes` with the drawn edge along each, when they draw what the drawn ones do.
    fn edges(&self, shapes: Vec<po::Shape>, work: &mut Work) -> Option<Vec<Found>> {
        let mut along: Vec<Vec<usize>> = vec![vec![]; self.strokes.len()];
        let mut found: Vec<Found> = vec![];
        for s in shapes {
            let points: Vec<Point> = s.path.subpaths.iter().flat_map(|sp| points_on(sp).chain(sp.anchors.iter().map(|a| a.p))).collect();
            let at = self.stroke_along(&points, work)?;
            if let Some(a) = at.and_then(|i| along.get_mut(i)) {
                a.push(found.len());
            }
            found.push((at, s.path));
        }
        for (d, along) in self.strokes.iter().zip(&along) {
            let paths: Vec<&PathData> = along.iter().filter_map(|&e| found.get(e)).map(|(_, path)| path).collect();
            let length: f64 = paths.iter().map(|path| path.length()).sum();
            let drawn = d.path.length();
            // A stroke too short for its length to tell can still draw a dot.
            if along.is_empty() || (drawn - length).abs() > 2.0 * self.near + drawn * 0.002 || !self.outlined_by(&d.path, &paths, work)? {
                return None;
            }
            match along.as_slice() {
                // One edge takes the drawn path itself, which its dashes, arrowheads and brush follow.
                [one] => {
                    let edge = &mut found.get_mut(*one)?.1;
                    *edge = joined_at_ends(&d.path, edge, self.near);
                }
                _ => {
                    let ends = paths.into_iter().flat_map(ends).collect::<Vec<_>>();
                    work.spend((d.segments + ends.len()).saturating_mul(ends.len()))?;
                    if !self.matches_open_ends(&d.path, &ends, work)? || !self.draws_in_pieces(d, &ends) {
                        return None;
                    }
                }
            }
        }
        Some(found)
    }

    /// Match each open end to an edge end or to an open end of another drawn subpath.
    fn matches_open_ends(&self, path: &PathData, ends: &[(Point, bool)], work: &mut Work) -> Option<bool> {
        work.spend(path.subpaths.len())?;
        let open: Vec<_> = path
            .subpaths
            .iter()
            .enumerate()
            .filter(|(_, sp)| !sp.closed)
            .flat_map(|(i, sp)| [sp.anchors.first(), sp.anchors.last()].into_iter().flatten().map(move |a| (i, a.p)))
            .collect();
        for &(i, p) in &open {
            work.spend(ends.len() + open.len())?;
            let near = |q: Point| (q - p).hypot() <= self.near;
            if !ends.iter().any(|&(q, _)| near(q)) && !open.iter().any(|&(j, q)| j != i && near(q)) {
                return Some(false);
            }
        }
        Some(true)
    }

    /// Does the drawn edge `d` look the same cut at the ends `ends` of its pieces ([`ends`])?
    fn draws_in_pieces(&self, d: &Drawn, ends: &[(Point, bool)]) -> bool {
        // Where the path crosses or touches itself, more than two pieces meet.
        let crossed = || ends.iter().any(|(p, _)| ends.iter().filter(|(q, _)| (*q - *p).hypot() <= self.near).count() > 2);
        let faint = faint(d.node);
        d.node.appearance.items.iter().filter(|i| row_draws(i)).all(|i| {
            let AppearanceItem::Stroke(s) = i else { return true };
            // The caps of two pieces overlap where they meet, and so do pieces that cross, which
            // shows through a faint stroke.
            let overlaps = faint && (s.cap != LineCap::Butt || crossed());
            let rounded = s.cap == LineCap::Round && s.join == LineJoin::Round;
            // Butt ends at a corner also overlap inside the turn, at any stroke width.
            let (width, limit) = if faint { (1.0, 0.001) } else { (s.width, CORNER * self.scale * self.scale) };
            !follows_path(s) && !overlaps && (rounded || !self.cuts_a_corner(&d.path, width, ends, limit))
        })
    }

    /// Does an open end cut a corner whose area at `width` exceeds `limit`?
    fn cuts_a_corner(&self, path: &PathData, width: f64, ends: &[(Point, bool)], limit: f64) -> bool {
        path.subpaths.iter().any(|sp| {
            let n = sp.segment_count();
            (usize::from(!sp.closed)..n).any(|i| {
                let (before, after) = (sp.segment((i + n - 1) % n), sp.segment(i));
                let from = [before.p2, before.p1, before.p0].into_iter().map(|p| before.p3 - p).find(|v| v.hypot() > 1e-9);
                let to = [after.p1, after.p2, after.p3].into_iter().map(|p| p - after.p0).find(|v| v.hypot() > 1e-9);
                let (Some(from), Some(to)) = (from, to) else { return false };
                // The area between the two flat ends and the miter: the tangent of half the turn,
                // times half the weight squared.
                let half_turn = from.cross(to).abs() / (from.dot(to) + from.hypot() * to.hypot());
                let open = width * width / 4.0 * half_turn;
                (open.is_nan() || open > limit) && ends.iter().any(|(p, open)| *open && (*p - after.p0).hypot() <= self.near)
            })
        })
    }
}

/// Does stroke `s` have settings that depend on the whole path it is on: a piece of the path
/// would draw it differently?
fn follows_path(s: &StrokeLayer) -> bool {
    s.dash.is_some()
        || s.start_arrow.is_some()
        || s.end_arrow.is_some()
        || s.profile.is_some()
        || s.brush.is_some()
        || s.align != StrokeAlign::Center
        || s.gradient_mode != StrokeGradientMode::Within
        || (s.pressure.is_some() || s.tilt.is_some() || s.wheel.is_some())
        || (s.bearing.is_some() || s.rotation.is_some())
}

/// Three points inside each segment of `sp`, or the point of a closed dot.
fn points_on(sp: &SubPath) -> impl Iterator<Item = Point> + '_ {
    let count = sp.segment_count();
    let dot = sp.anchors.first().filter(|_| sp.closed && count == 0).map(|a| a.p);
    (0..count).flat_map(move |i| [0.25, 0.5, 0.75].map(|t| kurbo::ParamCurve::eval(&sp.segment(i), t))).chain(dot)
}

/// The two ends of an edge, the same point twice for a closed one, each with whether it is open.
fn ends(edge: &PathData) -> impl Iterator<Item = (Point, bool)> {
    let ends = edge.subpaths.first().map(|sp| {
        let last = if sp.closed { sp.anchors.first() } else { sp.anchors.last() };
        [sp.anchors.first(), last].map(|a| a.map(|a| (a.p, !sp.closed)))
    });
    ends.into_iter().flatten().flatten()
}

/// The drawn path `drawn` with its ends on those of `edge`, the edge it paints, where they are within
/// `near`: the other edges at a junction end there, and are followed from this one only when it does
/// too. An end stays as drawn when moving it would turn its segment by more than about half a degree.
fn joined_at_ends(drawn: &PathData, edge: &PathData, near: f64) -> PathData {
    let mut path = drawn.clone();
    for sp in &mut path.subpaths {
        let Some(last) = sp.segment_count().checked_sub(1) else { continue };
        // Each end, with the segments that start or stop at it.
        let at = if sp.closed { vec![(0, [0, last])] } else { vec![(0, [0, 0]), (last + 1, [last, last])] };
        for (end, beside) in at {
            let p = sp.anchors[end].p;
            let Some(by) = ends(edge).map(|(q, _)| q - p).min_by(|a, b| a.hypot2().total_cmp(&b.hypot2())) else { continue };
            let long = |i: usize| {
                let segment = sp.segment(i);
                (segment.p3 - segment.p0).hypot() >= 100.0 * by.hypot()
            };
            if by.hypot() <= near && beside.into_iter().all(long) {
                let anchor = &mut sp.anchors[end];
                anchor.p += by;
                anchor.h_in += by;
                anchor.h_out += by;
            }
        }
    }
    path
}

/// The face or edge along `path`, painted as `drawn` is, or with the unpainted row `bare`.
fn part(id: NodeId, path: PathData, drawn: Option<&Drawn>, bare: AppearanceItem) -> Node {
    let (fill, name) = if bare.is_fill() { (true, FACE_NAME) } else { (false, EDGE_NAME) };
    let mut n = Node::path(id, path, Appearance { items: vec![bare], ..Appearance::default() });
    n.name = Some(name.into());
    if let Some(d) = drawn {
        // A gradient fitted to the drawn path keeps that fit on a part of it.
        let mut look = d.node.clone();
        look.pin_gradients();
        let items = look.appearance.items.iter().filter(|i| i.is_fill() == fill && row_draws(i)).cloned().collect();
        n.appearance = Appearance { items, ..Appearance::default() }.into();
        (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape) = (look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape);
    }
    n
}

/// The faces, then the edges, that the paths in `source` make, back to front, with the paint of
/// `drawn`, the drawn art, `scale` times as large as in the file; `None` when they can't draw it.
fn faces_and_edges(
    source: &Node,
    drawn: Option<&Node>,
    gaps: &GapOptions,
    scale: f64,
    work: &mut Work,
    id: &mut impl FnMut() -> NodeId,
) -> Option<Vec<Node>> {
    let mut paths = vec![];
    source.children()?.iter().try_for_each(|n| source_paths(n, &mut paths))?;
    let mut shapes = vec![];
    let mut widths = vec![];
    for n in paths {
        let Some((path, rule)) = outline(n).filter(|(path, _)| !path.is_empty()) else { continue };
        work.spend(segments(&path))?;
        shapes.push(po::Shape::new(path, rule, widths.len() as u64));
        widths.push(n.appearance.stroke().map_or(1.0, |s| s.width));
    }
    let side = shapes.iter().filter_map(|s| s.path.bounds()).reduce(|a, b| a.union(b)).map(|b| b.width().max(b.height()))?;
    let (mut fills, mut strokes) = (vec![], vec![]);
    drawn.into_iter().flat_map(|d| d.children().into_iter().flatten()).try_for_each(|c| drawn_parts(c, &mut fills, &mut strokes))?;
    let (regions, edges) = match gaps.max_gap() {
        Some(gap) => po::try_live_paint_with_gaps(&shapes, gap).map(|(regions, edges, _)| (regions, edges)),
        None => po::try_live_paint(&shapes),
    }
    .ok()?;
    if regions.is_empty() && edges.is_empty() {
        return None;
    }
    // The map's pieces follow the paths less closely on larger art.
    let matching = Matching { fills, strokes, scale, near: (NEAR * scale).max(side / 10_000.0) };
    let weights: Vec<f64> = edges.iter().map(|e| usize::try_from(e.key).ok().and_then(|k| widths.get(k)).copied().unwrap_or(1.0)).collect();
    let mut faces = matching.faces(regions, work)?;
    let mut edges: Vec<(Found, f64)> = matching.edges(edges, work)?.into_iter().zip(weights).collect();
    // In the order they are drawn, the unpainted ones first.
    faces.sort_by_key(|(at, _)| *at);
    edges.sort_by_key(|((at, _), _)| *at);
    let mut parts = vec![];
    for (at, path) in faces {
        let bare = AppearanceItem::Fill(FillLayer::new(Paint::None));
        parts.push(part(id(), path, at.and_then(|i| matching.fills.get(i)), bare));
    }
    for ((at, path), width) in edges {
        let bare = AppearanceItem::Stroke(StrokeLayer::new(Paint::None, width));
        parts.push(part(id(), path, at.and_then(|i| matching.strokes.get(i)), bare));
    }
    Some(parts)
}

impl Reader<'_> {
    /// The planar map in the last object's dictionary `o` makes a group on `%_` lines the source
    /// paths of a Live Paint group, which are hidden as the file doesn't draw them.
    pub(super) fn live_paint_dictionary(&mut self, o: &Obj) {
        if !o.entries.iter().any(|(key, _)| key.as_deref().is_some_and(|k| k.starts_with(MAP))) {
            return;
        }
        let gaps = gap_options(o, self.space_scale());
        let Some(id) = self.last_object().map(|n| n.id).filter(|id| self.hidden_ids.contains(id)) else { return };
        let Some(source) = self.last_object() else { return };
        let NodeKind::Group { clip, .. } = source.kind else { return };
        source.visible = false;
        let gaps = if clip { None } else { gaps };
        let Some(container) = self.frames.last().map(|f| f.start) else { return };
        if self.live_paint.pending.replace(PendingLivePaint { source: id, container, gaps }).is_some() {
            self.warn(DRAWN);
        }
    }

    /// The `XP` of a Live Paint group: the source paths waiting in this container and the art drawn
    /// after them become one Live Paint group, or, where they can't, the drawn art stays. Whether
    /// the group is live.
    pub(super) fn end_live_paint(&mut self) -> bool {
        let Some(container) = self.frames.last().map(|f| f.start) else { return false };
        let Some(waiting) = self.live_paint.pending.take_if(|p| p.container == container) else { return false };
        let live = self.make_live_paint(&waiting).is_some();
        if !live {
            self.warn(DRAWN);
        }
        // Live or not, the art drawn after the source paths is what shows.
        self.leave_to_drawn_art(waiting.source);
        live
    }

    fn make_live_paint(&mut self, waiting: &PendingLivePaint) -> Option<()> {
        let f = self.frames.last()?;
        let before = |end: usize| f.children.get(..end).and_then(|c| last_kept(c, &self.legacy_left_out));
        // Nothing is drawn after the source paths of a group without paint.
        let last = before(f.children.len())?;
        let is_source = |at: &usize| f.children.get(*at).is_some_and(|n| n.id == waiting.source);
        let (at, drawn_at) = if is_source(&last) { (last, None) } else { (before(last).filter(is_source)?, Some(last)) };
        let source = f.children.get(at)?.clone();
        let drawn = drawn_at.and_then(|at| f.children.get(at)).cloned();
        // The name and state after the `XP` are the Live Paint group's, live or not.
        self.after_object = true;
        let gaps = waiting.gaps?;
        // Objects the reader couldn't read come in as the page's art in their place, and the source paths can lack some.
        let lacks_objects = self.missing_in.get(&source.id).is_some_and(|lacks| lacks.missing.objects > 0);
        let unread = lacks_objects || self.unread.any_in(&source) || drawn.as_ref().is_some_and(|d| self.unread.any_in(d));
        let group = drawn.as_ref().is_none_or(|d| matches!(d.kind, NodeKind::Group { clip: false, .. }));
        if unread || !group || self.in_compound() {
            return None;
        }
        let scale = self.space_scale();
        let doc = &mut self.doc;
        let parts = faces_and_edges(&source, drawn.as_ref(), &gaps, scale, &mut self.live_paint.work, &mut || doc.alloc_id())?;
        let nodes = self.nodes.saturating_add(parts.len() + usize::from(drawn.is_none()));
        if nodes > MAX_NODES {
            return None;
        }
        self.nodes = nodes;
        source.walk(&mut |n| {
            self.hidden_ids.remove(&n.id);
        });
        let mut sources = source;
        sources.name = Some(SOURCES_NAME.into());
        sources.locked = false;
        let mut group = drawn.unwrap_or_else(|| Node::group(self.doc.alloc_id(), vec![]));
        *group.children_mut()? = std::iter::once(sources).chain(parts).map(Arc::new).collect();
        group.name.get_or_insert_with(|| LIVE_PAINT_NAME.into());
        // They mark the group as Live Paint under any name.
        group.extras_mut().live_paint_gaps = Some(Box::new(gaps));
        let f = self.frames.last_mut()?;
        *f.children.get_mut(drawn_at.unwrap_or(at))? = group;
        if drawn_at.is_some() {
            super::containers::remove_group(f, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_testkit::ai;

    use super::*;

    const RED: &str = "0 0 0 0 1 0 0";
    const BLUE: &str = "0 0 0 0 0 0 1";

    /// The dictionary entries of Gap Detection, `on` or off, with a widest gap of `points`.
    fn gaps(on: bool, points: f32) -> String {
        let bits = (points * 100.0).to_bits();
        format!("%_{} /Bool ({DETECT}) ,\n%_/{bits} /Int ({LENGTH}) ,\n", u8::from(on))
    }

    /// The source paths `paths` (each a path without its paint operator) with the entries `gaps`.
    fn source(paths: &[String], gaps: &str) -> String {
        let point = |line: Option<&str>| line.map(|l| l.trim_end_matches([' ', 'm', 'L']).to_string());
        let stroked = |p: &String| {
            let paint = if point(p.lines().next()) == point(p.lines().last()) { "s" } else { "S" };
            p.lines().chain([paint]).map(|l| format!("%_{l}\n")).collect::<String>()
        };
        let paths: String = paths.iter().map(stroked).collect();
        format!("%_0 Ae\n%_u\n%_0 0 0 1 0 0 0 XA\n%_0.5 w\n{paths}%_U\n%_/ArtDictionary :\n{gaps}%_/Array :\n%_; ({MAP} 2) ,\n%_;\n%_9 () XW\n")
    }

    /// The drawn faces and edges, each in a group where there are any, then the plug-in's end and a
    /// name.
    fn drawn(faces: &str, edges: &str) -> String {
        let faces = if faces.is_empty() { String::new() } else { format!("u\n{faces}U\n0 0 Xd\n6 () XW\n") };
        let edges = if edges.is_empty() { String::new() } else { format!("u\n{edges}U\n9 () XW\n") };
        format!("0 Ae\nu\n{faces}{edges}U\n9 () XW\n0 Ae\n({PLUGIN}) 1 0 0 XP\n{}9 () XW\n", ai::named("Badge"))
    }

    fn line(points: &[(f64, f64)]) -> String {
        points.iter().enumerate().map(|(i, (x, y))| format!("{x} {y} {}\n", if i == 0 { "m" } else { "L" })).collect()
    }

    fn read(art: &str) -> (Vec<Arc<Node>>, Vec<String>) {
        let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", art));
        let s = crate::import::ai::read(data.as_bytes(), true).unwrap();
        (s.doc.layers[0].children().unwrap().clone(), s.warnings)
    }

    /// Two squares that overlap in the square from 40 to 60.
    fn squares() -> [String; 2] {
        [ai::rect(20.0, 20.0, 60.0, 60.0), ai::rect(40.0, 40.0, 80.0, 80.0)]
    }

    /// The parts of the live group `n` named `name`.
    fn parts<'a>(n: &'a Node, name: &str) -> Vec<&'a Arc<Node>> {
        n.children().unwrap().iter().filter(|c| c.name.as_deref() == Some(name)).collect()
    }

    /// The drawn art stays beside its hidden source paths, with a note.
    fn stays_drawn(art: &str) {
        let (art, warnings) = read(art);
        let [source, drawn] = art.as_slice() else { panic!("the source paths and the drawn art: {art:#?}") };
        assert_eq!((source.visible, drawn.visible, drawn.name.as_deref()), (false, true, Some("Badge")));
        assert!(drawn.extras().live_paint_gaps.is_none() && parts(drawn, SOURCES_NAME).is_empty());
        assert_eq!(warnings.iter().filter(|w| *w == DRAWN).count(), 1, "{warnings:?}");
    }

    #[test]
    fn a_live_paint_group_opens_live_with_the_paint_of_its_faces_and_edges() {
        let corner = line(&[(60.0, 40.0), (60.0, 20.0), (20.0, 20.0), (20.0, 60.0), (40.0, 60.0)]);
        let first = line(&[(60.0, 40.0), (60.0, 20.0), (20.0, 20.0), (20.0, 60.0), (40.0, 60.0), (40.0, 40.0), (60.0, 40.0)]);
        let faces = format!("{RED} Xa\n{first}f\n{BLUE} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        let edges = format!("{RED} XA\n2 w\n{corner}S\n{BLUE} XA\n1 w\n{}s\n", squares()[1]);
        let (art, warnings) = read(&(source(&squares(), &gaps(true, 6.0)) + &drawn(&faces, &edges)));
        let [group] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        assert!(!warnings.iter().any(|w| w == DRAWN), "{warnings:?}");
        assert_eq!((group.name.as_deref(), group.visible), (Some("Badge"), true));
        assert_eq!(group.gap_options(), GapOptions { detect: true, size: GapSize::Medium, ..GapOptions::default() });
        let sources = &group.children().unwrap()[0];
        assert_eq!((sources.name.as_deref(), sources.visible, sources.children().map(Vec::len)), (Some(SOURCES_NAME), false, Some(2)));
        // The far part of the second square and the piece of the first inside it have no paint.
        let color = |n: &Node| match n.appearance.items.as_slice() {
            [AppearanceItem::Fill(f)] => (f.paint.color().map(|c| c.to_rgb()), 0.0),
            [AppearanceItem::Stroke(s)] => (s.paint.color().map(|c| c.to_rgb()), s.width),
            items => panic!("one row: {items:?}"),
        };
        let (red, blue) = (Some([1.0, 0.0, 0.0]), Some([0.0, 0.0, 1.0]));
        let faces = parts(group, FACE_NAME);
        assert_eq!(faces.iter().map(|n| color(n)).collect::<Vec<_>>(), [(None, 0.0), (red, 0.0), (blue, 0.0)]);
        let edges = parts(group, EDGE_NAME);
        assert_eq!(edges.iter().map(|n| color(n)).collect::<Vec<_>>(), [(None, 0.5), (red, 2.0), (blue, 1.0), (blue, 1.0)]);
        let overlap = faces[2].geometric_bounds().unwrap();
        assert!((overlap.width() - 20.0).abs() < 0.01 && (overlap.height() - 20.0).abs() < 0.01, "{overlap:?}");
    }

    #[test]
    fn a_live_paint_group_without_paint_opens_live() {
        let art = source(&squares(), &gaps(false, 0.0)) + &format!("({PLUGIN}) 1 0 0 XP\n");
        let (art, warnings) = read(&art);
        let [group] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        assert_eq!((group.name.as_deref(), group.visible, group.gap_options()), (Some(LIVE_PAINT_NAME), true, GapOptions::default()));
        let (faces, edges) = (parts(group, FACE_NAME), parts(group, EDGE_NAME));
        assert_eq!((faces.len(), edges.len()), (3, 4));
        assert!(faces.iter().chain(&edges).all(|n| !n.appearance.items.iter().any(row_draws)));
    }

    #[test]
    fn gap_detection_closes_an_open_contour() {
        let contour = [line(&[(20.0, 20.0), (80.0, 20.0), (80.0, 80.0), (20.0, 80.0), (20.0, 22.0)])];
        for (detect, faces) in [(false, 0), (true, 1)] {
            let (art, warnings) = read(&(source(&contour, &gaps(detect, 3.0)) + &format!("({PLUGIN}) 1 0 0 XP\n")));
            let [group] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
            assert!(group.extras().live_paint_gaps.is_some(), "{warnings:?}");
            assert_eq!(parts(group, FACE_NAME).len(), faces);
        }
    }

    #[test]
    fn a_clipping_group_among_the_sources_keeps_the_drawn_art() {
        let clip = ai::rect(10.0, 10.0, 90.0, 90.0);
        let clipped = format!("0 Ae\nq\n{clip}W\nn\n{}S\nQ\n", squares()[0]).replace('\n', "\n%_");
        let sources = source(&squares(), "").replacen("%_U\n", &format!("%_{clipped}U\n"), 1);
        let face = format!("{RED} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        stays_drawn(&(sources + &drawn(&face, "")));
    }

    #[test]
    fn a_source_that_is_not_read_keeps_the_drawn_art() {
        // GUARDS: the group was live, without the symbol among its source paths.
        let symbol = "%_/SymbolInstance :\n%_(Absent) /SymbolRef ,\n%_;\n";
        let sources = source(&squares(), "").replacen("%_U\n", &format!("{symbol}%_U\n"), 1);
        let face = format!("{RED} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        stays_drawn(&(sources + &drawn(&face, "")));
    }

    #[test]
    fn a_clipping_source_group_stays_hidden() {
        let clip: String = format!("{}W\nn\n", ai::rect(10.0, 10.0, 90.0, 90.0)).lines().map(|l| format!("%_{l}\n")).collect();
        let sources = source(&squares(), "").replacen("%_u\n", &format!("%_q\n{clip}"), 1).replacen("%_U\n", "%_Q\n", 1);
        let face = format!("{RED} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        stays_drawn(&(sources + &drawn(&face, "")));
    }

    #[test]
    fn a_nested_plugin_end_leaves_the_outer_source_pending() {
        let face = format!("({PLUGIN}) 1 0 0 XP\n{RED} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        let (art, warnings) = read(&(source(&squares(), "") + &drawn(&face, "")));
        let [group] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        assert!(group.extras().live_paint_gaps.is_some() && !warnings.iter().any(|w| w == DRAWN), "{warnings:?}");
    }

    #[test]
    fn a_source_group_without_its_plugin_end_stays_hidden() {
        let orphan = source(&squares(), "");
        let face = format!("{RED} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        let valid = source(&squares(), "") + &drawn(&face, "");
        for (body, orphan_first) in [(orphan.clone() + &valid, true), (valid + &orphan, false)] {
            let (art, warnings) = read(&body);
            let [first, last] = art.as_slice() else { panic!("two objects: {art:#?} {warnings:?}") };
            let (orphan, live) = if orphan_first { (first, last) } else { (last, first) };
            assert!(!orphan.visible && orphan.extras().live_paint_gaps.is_none());
            assert!(live.visible && live.extras().live_paint_gaps.is_some());
            assert_eq!(warnings.iter().filter(|w| *w == DRAWN).count(), 1, "{warnings:?}");
        }
    }

    #[test]
    fn an_unclosed_live_paint_group_in_a_definition_warns() {
        let art = source(&squares(), "") + &format!("{RED} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        for def in [
            format!("%AI3_BeginPattern: (Tile)\n(Tile) 0 0 100 100\n0 A\n{art}E\n%AI3_EndPattern\n"),
            format!("%AI14_BeginSymbol\n(Badge) 0 A 0 Xw 0 Ae\nu\n{art}U\n9 () XW\n%AI10_EndSymbol\n"),
        ] {
            let data = ai::editing_data(200.0, 100.0, &format!("{def}{}", ai::layer("Art", "")));
            let s = crate::import::ai::read(data.as_bytes(), true).unwrap();
            assert_eq!(s.warnings.iter().filter(|w| *w == DRAWN).count(), 1, "{def}\n{:?}", s.warnings);
        }
    }

    #[test]
    fn a_symbol_definition_shares_the_live_paint_work_budget() {
        let art = source(&squares(), "") + &format!("({PLUGIN}) 1 0 0 XP\n");
        let def = format!("%AI14_BeginSymbol\n(Badge) 0 A 0 Xw 0 Ae\nu\n{art}U\n9 () XW\n%AI10_EndSymbol\n");
        for spent in [0, MAX_WORK] {
            let mut reader = Reader::new(def.as_bytes());
            reader.live_paint.work = Work(spent);
            reader.run().unwrap();
            assert!(reader.live_paint.work.0 > spent);
            // The notes on a symbol's art come once the symbols are checked.
            reader.check_symbols();
            assert_eq!(reader.warnings.iter().any(|w| w == DRAWN), spent == MAX_WORK);
        }
    }

    #[test]
    fn source_paths_that_make_no_faces_or_edges_stay_hidden() {
        let point = [line(&[(20.0, 20.0), (20.0, 20.0)])];
        let (art, warnings) = read(&(source(&point, "") + &format!("({PLUGIN}) 1 0 0 XP\n")));
        let [source] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        assert!(!source.visible && source.extras().live_paint_gaps.is_none());
        assert!(warnings.iter().any(|w| w == DRAWN), "{warnings:?}");
    }

    #[test]
    fn a_live_paint_group_in_a_compound_path_stays_a_compound_path() {
        let face = format!("{RED} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        let (art, warnings) = read(&format!("*u\n{}{}*U\n", source(&squares(), ""), drawn(&face, "")));
        let [compound] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        assert!(matches!(compound.kind, NodeKind::Compound { .. }));
        compound.walk(&mut |n| assert!(n.extras().live_paint_gaps.is_none()));
        assert!(warnings.iter().any(|w| w == DRAWN), "{warnings:?}");
    }

    #[test]
    fn a_hidden_source_subgroup_does_not_make_faces() {
        let hidden = format!("1 Xw\n0 Ae\nu\n{}s\nU\n0 Xw\n", ai::rect(100.0, 20.0, 140.0, 60.0)).replace('\n', "\n%_");
        let sources = source(&squares(), "").replacen("%_U\n", &format!("%_{hidden}U\n"), 1);
        let (art, warnings) = read(&(sources + &format!("({PLUGIN}) 1 0 0 XP\n")));
        let [group] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        let sources = parts(group, SOURCES_NAME);
        let [sources] = sources.as_slice() else { panic!("one source group: {sources:#?} {warnings:?}") };
        let hidden = sources.children().unwrap().last().unwrap();
        assert!(matches!(hidden.kind, NodeKind::Group { clip: false, .. }) && !hidden.visible);
        assert_eq!(parts(group, FACE_NAME).len(), 3);
    }

    #[test]
    fn a_bow_tie_fill_paints_both_rebuilt_faces() {
        let bow_tie = [line(&[(20.0, 20.0), (80.0, 80.0), (20.0, 80.0), (80.0, 20.0), (20.0, 20.0)])];
        let face = format!("{RED} Xa\n{}f\n", bow_tie[0]);
        let (art, warnings) = read(&(source(&bow_tie, "") + &drawn(&face, "")));
        let [group] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        let faces = parts(group, FACE_NAME);
        assert_eq!(faces.len(), 2);
        assert!(faces.iter().all(|f| f.appearance.items.iter().any(row_draws)));
    }

    #[test]
    fn drawn_art_that_the_faces_or_edges_dont_match_stays() {
        let source = source(&squares(), &gaps(false, 3.0));
        let face = format!("{RED} Xa\n{}f\n", ai::rect(20.0, 20.0, 50.0, 50.0));
        stays_drawn(&(source.clone() + &drawn(&face, "")));
        let edge = format!("{RED} XA\n1 w\n{}S\n", line(&[(20.0, 20.0), (60.0, 20.0)]));
        stays_drawn(&(source.clone() + &drawn("", &edge)));
        // A dot that a round cap makes of a stroke with almost no length.
        let dot = format!("{RED} XA\n1 J 10 w\n{}S\n", line(&[(100.0, 50.0), (100.04, 50.0)]));
        stays_drawn(&(source + &drawn("", &dot)));
        // As large as the one face, and over its middle, but elsewhere.
        let square = [ai::rect(20.0, 20.0, 60.0, 60.0)];
        let shifted = format!("{RED} Xa\n{}f\n", ai::rect(30.0, 20.0, 70.0, 60.0));
        stays_drawn(&(self::source(&square, &gaps(false, 3.0)) + &drawn(&shifted, "")));
    }

    #[test]
    fn a_compound_stroke_must_match_on_every_subpath() {
        let whole = line(&[(20.0, 20.0), (80.0, 20.0)]);
        let source = source(std::slice::from_ref(&whole), &gaps(false, 3.0));
        let compound = |first: &str, second: &str| source.clone() + &drawn("", &format!("{RED} XA\n1 J 10 w\n*u\n{first}S\n{second}S\n*U\n"));
        let mark = line(&[(100.0, 50.0), (100.04, 50.0)]);
        stays_drawn(&compound(&whole, &mark));

        let first = line(&[(20.0, 20.0), (50.0, 20.0)]);
        let second = line(&[(50.0, 20.0), (80.0, 20.0)]);
        let (art, warnings) = read(&compound(&first, &second));
        let [group] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        let edges = parts(group, EDGE_NAME);
        let [edge] = edges.as_slice() else { panic!("one edge: {edges:#?}") };
        assert_eq!(edge.path_data().unwrap().subpaths.len(), 2);
    }

    #[test]
    fn overlapping_stroke_intervals_that_miss_a_junction_keep_the_drawn_art() {
        let whole = [line(&[(20.0, 20.0), (50.0, 20.0), (50.0, 50.0)])];
        // The overlap makes up the length missing at the corner between the samples.
        let first = line(&[(20.0, 20.0), (48.0, 20.0)]);
        let second = line(&[(50.0, 22.0), (50.0, 50.0)]);
        let overlap = line(&[(30.0, 20.0), (34.0, 20.0)]);
        let stroke = format!("{RED} XA\n1 J 10 w\n*u\n{first}S\n{second}S\n{overlap}S\n*U\n");
        stays_drawn(&(source(&whole, "") + &drawn("", &stroke)));
    }

    #[test]
    fn overlapping_subpaths_that_hide_a_gap_keep_the_drawn_stroke() {
        let paths = [line(&[(20.0, 20.0), (80.0, 20.0)]), line(&[(50.0, 20.0), (50.0, 50.0)])];
        let stroke = |spans: &[(f64, f64)]| {
            let pieces: String = spans.iter().map(|&(a, b)| line(&[(a, 20.0), (b, 20.0)]) + "S\n").collect();
            source(&paths, "") + &drawn("", &format!("{RED} XA\n0 J 1 w\n*u\n{pieces}*U\n"))
        };
        let (art, warnings) = read(&stroke(&[(20.0, 31.0), (31.0, 80.0)]));
        let [group] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        assert!(group.extras().live_paint_gaps.is_some());
        stays_drawn(&stroke(&[(20.0, 31.0), (34.0, 80.0), (23.0, 26.0)]));
    }

    #[test]
    fn a_fill_above_a_stroke_keeps_the_drawn_art() {
        let path = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(0.0, 10.0)], true);
        let paint = Paint::solid(vectorcraft_color::Color::BLACK);
        let fill = AppearanceItem::Fill(FillLayer::new(paint.clone()));
        let mut hidden = FillLayer::new(paint.clone());
        hidden.visible = false;
        let stroke = AppearanceItem::Stroke(StrokeLayer::new(paint, 1.0));
        let node = |items| Node::path(NodeId(1), PathData::new(vec![path.clone()]), Appearance { items, ..Appearance::default() });

        let reversed = node(vec![stroke.clone(), fill.clone()]);
        assert!(drawn_parts(&reversed, &mut vec![], &mut vec![]).is_none());

        let ordered = node(vec![fill, stroke, AppearanceItem::Fill(hidden)]);
        // Scaling a path sets the axes of its connector ports, which draw nothing.
        let mut scaled = ordered.clone();
        scaled.transform(kurbo::Affine::scale(2.0), false);
        for art in [ordered, scaled] {
            let (mut fills, mut strokes) = (vec![], vec![]);
            assert!(drawn_parts(&art, &mut fills, &mut strokes).is_some());
            assert_eq!((fills.len(), strokes.len()), (1, 1));
        }
    }

    #[test]
    fn face_matching_spends_work_only_when_there_are_drawn_fills() {
        let path = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0), Point::new(0.0, 10.0)], true);
        let region = po::Region { path: PathData::new(vec![path]), sources: vec![0] };
        let mut matching = Matching { fills: vec![], strokes: vec![], scale: 1.0, near: NEAR };
        let faces = matching.faces(vec![region.clone()], &mut Work(MAX_WORK)).unwrap();
        assert_eq!(faces, vec![(None, region.path.clone())]);

        let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(vectorcraft_color::Color::BLACK)));
        let node = Node::path(NodeId(1), region.path.clone(), Appearance { items: vec![fill], ..Appearance::default() });
        drawn_parts(&node, &mut matching.fills, &mut matching.strokes).unwrap();
        assert!(matching.faces(vec![region.clone()], &mut Work(MAX_WORK - 64)).is_none());
        assert_eq!(matching.faces(vec![region.clone()], &mut Work::default()).unwrap(), vec![(Some(0), region.path)]);
    }

    #[test]
    fn faint_paint_that_would_show_through_in_parts_keeps_the_drawn_art() {
        // One line that crosses itself, half clear.
        let line = [line(&[(20.0, 20.0), (80.0, 80.0), (80.0, 20.0), (20.0, 80.0)])];
        let crossed = |opacity: f64| {
            let edge = format!("{RED} XA\n0 {opacity} 0 0 0 Xy\n0 J 4 w\n{}S\n", line[0]);
            source(&line, &gaps(false, 3.0)) + &drawn("", &edge)
        };
        assert_eq!(read(&crossed(1.0)).0.len(), 1);
        stays_drawn(&crossed(0.5));
        // Clear strokes in a group with Knockout Group off, as a state after the group sets it.
        let edges = |opacity: f64| {
            let edge = format!("{RED} XA\n0 {opacity} 0 0 0 Xy\n1 w\n{}s\n", squares()[0]);
            let group =
                format!("0 Ae\nu\nu\n{edge}U\n0 1 0 0 0 Xy\n0 0 Xd\n6 () XW\nU\n9 () XW\n({PLUGIN}) 1 0 0 XP\n{}9 () XW\n", ai::named("Badge"));
            source(&squares(), &gaps(false, 3.0)) + &group
        };
        assert_eq!(read(&edges(1.0)).0.len(), 1);
        stays_drawn(&edges(0.5));
        // One path with a fill and a stroke.
        let square = [ai::rect(20.0, 20.0, 60.0, 60.0)];
        let both = |opacity: f64| {
            let part = format!("{RED} Xa\n{BLUE} XA\n0 {opacity} 0 0 0 Xy\n4 w\n{}b\n", square[0]);
            source(&square, &gaps(false, 3.0)) + &drawn("", &part)
        };
        assert_eq!(read(&both(1.0)).0.len(), 1);
        stays_drawn(&both(0.5));
    }

    #[test]
    fn a_stroke_that_would_draw_differently_in_pieces_keeps_the_drawn_art() {
        let source = source(&squares(), &gaps(false, 3.0));
        let edge = |dash: &str| drawn("", &format!("{RED} XA\n1 w\n{dash}{}s\n", squares()[0]));
        let (art, _) = read(&(source.clone() + &edge("[]0 d\n")));
        assert_eq!((art.len(), parts(&art[0], EDGE_NAME).len()), (1, 4));
        stays_drawn(&(source + &edge("[4 2]0 d\n")));
    }

    #[test]
    fn a_wide_strokes_corner_where_another_path_ends_keeps_the_drawn_art() {
        let square = ai::rect(20.0, 20.0, 60.0, 60.0);
        // The second line leaves the square at a corner, so the square's edge starts and ends there.
        let two = [square.clone(), line(&[(60.0, 60.0), (90.0, 90.0)]), line(&[(20.0, 20.0), (5.0, 5.0)])];
        let source = source(&two, &gaps(false, 3.0));
        let edge = |width: f64| drawn("", &format!("{RED} XA\n0 j {width} w\n{square}s\n"));
        let (art, warnings) = read(&(source.clone() + &edge(0.5)));
        assert_eq!((art.len(), parts(&art[0], EDGE_NAME).len()), (1, 4), "{warnings:?}");
        stays_drawn(&(source + &edge(10.0)));
    }

    #[test]
    fn a_thin_faint_strokes_corner_where_pieces_meet_keeps_the_drawn_art() {
        let tail = line(&[(50.0, 20.0), (50.0, 10.0)]);
        let stroke = |y, opacity| {
            let path = line(&[(20.0, 20.0), (50.0, 20.0), (80.0, y)]);
            let edge = format!("{RED} XA\n0 {opacity} 0 0 0 Xy\n0 J 0 j 0.001 w\n{path}S\n");
            source(&[path, tail.clone()], "") + &drawn("", &edge)
        };
        assert_eq!(read(&stroke(50.0, 1.0)).0.len(), 1);
        assert_eq!(read(&stroke(20.00000001, 0.5)).0.len(), 1);
        stays_drawn(&stroke(50.0, 0.5));
    }

    #[test]
    fn gap_detection_with_a_size_that_isnt_read_keeps_the_drawn_art() {
        let face = format!("{BLUE} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        for (entries, size) in [
            (gaps(true, 4.5), GapSize::Custom(4.5)),
            (gaps(true, 4.5 + 1.0 / 256.0), GapSize::Custom(450.390625 / UNITS)),
            (gaps(true, 12.0), GapSize::Large),
            (format!("%_1 /Bool ({DETECT}) ,\n"), GapSize::Small),
        ] {
            let (art, _) = read(&(source(&squares(), &entries) + &drawn(&face, "")));
            assert_eq!(art[0].gap_options(), GapOptions { detect: true, size, ..GapOptions::default() });
        }
        for entries in [
            gaps(true, 100.0),
            gaps(false, 100.0),
            gaps(true, 72.00031),
            gaps(true, f32::NAN),
            gaps(false, f32::NAN),
            gaps(false, -1.0),
            format!("%_/bad /Int ({LENGTH}) ,\n"),
        ] {
            stays_drawn(&(source(&squares(), &entries) + &drawn(&face, "")));
        }
    }

    #[test]
    fn a_gap_size_the_file_leaves_out_scales_with_the_art() {
        let options = |detect: bool, scale: f64| {
            let entries = vec![(Some(DETECT.to_string()), vec![V::Num(f64::from(u8::from(detect)))])];
            gap_options(&Obj { entries, ..Obj::default() }, scale)
        };
        let sized = |detect, size| Some(GapOptions { detect, size, ..GapOptions::default() });
        assert_eq!(options(true, 1.0), sized(true, GapSize::Small));
        assert_eq!(options(true, 2.0), sized(true, GapSize::Medium));
        assert_eq!(options(true, 10.0), sized(true, GapSize::Custom(30.0)));
        // Past the widest size, only a group that detects gaps can't open live.
        assert_eq!(options(true, 30.0), None);
        assert_eq!(options(false, 30.0), sized(false, GapSize::Small));
    }

    #[test]
    fn a_faint_stroke_row_over_a_fill_of_the_same_path_keeps_the_drawn_art() {
        let path = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(0.0, 10.0)], true);
        let drawn = |fill_opacity: f32, stroke_opacity: f32, blend: BlendMode| {
            let paint = Paint::solid(vectorcraft_color::Color::BLACK);
            let fill = FillLayer { opacity: fill_opacity, ..FillLayer::new(paint.clone()) };
            let stroke = StrokeLayer { opacity: stroke_opacity, blend, ..StrokeLayer::new(paint, 1.0) };
            let items = vec![AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)];
            let node = Node::path(NodeId(1), PathData::new(vec![path.clone()]), Appearance { items, ..Appearance::default() });
            let (mut fills, mut strokes) = (vec![], vec![]);
            drawn_parts(&node, &mut fills, &mut strokes).map(|()| (fills.len(), strokes.len()))
        };
        assert_eq!(drawn(1.0, 1.0, BlendMode::Normal), Some((1, 1)));
        assert_eq!(drawn(0.5, 1.0, BlendMode::Normal), Some((1, 1)), "the stroke hides the fill under it");
        assert_eq!(drawn(1.0, 0.5, BlendMode::Normal), None);
        assert_eq!(drawn(1.0, 1.0, BlendMode::Multiply), None);
    }

    #[test]
    fn an_edge_drawn_a_little_short_of_a_junction_ends_at_it() {
        let paths = [line(&[(20.0, 20.0), (50.0, 20.0)]), line(&[(50.0, 20.0), (50.0, 60.0)])];
        let strokes = format!("{RED} XA\n1 w\n{}S\n{}S\n", line(&[(20.0, 20.0), (49.99, 20.0)]), paths[1]);
        let (art, warnings) = read(&(source(&paths, "") + &drawn("", &strokes)));
        let [group] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        let edges = parts(group, EDGE_NAME);
        let [first, second] = edges.as_slice() else { panic!("two edges: {edges:#?}") };
        let [first, second] = [first, second].map(|n| ends(n.path_data().unwrap()).map(|(p, _)| p).collect::<Vec<_>>());
        let apart = first.iter().flat_map(|p| second.iter().map(move |q| (*q - *p).hypot())).fold(f64::INFINITY, f64::min);
        assert!(apart < 1e-6, "{apart} pt between {first:?} and {second:?}");
    }

    #[test]
    fn only_a_long_segment_moves_its_end_onto_the_junction() {
        let run = |to: f64| PathData::new(vec![SubPath::polyline(&[Point::ZERO, Point::new(to, 0.0)], false)]);
        assert_eq!(joined_at_ends(&run(30.0), &run(30.01), NEAR), run(30.01));
        assert_eq!(joined_at_ends(&run(0.5), &run(0.51), NEAR), run(0.5), "it would turn too far");
        assert_eq!(joined_at_ends(&run(30.0), &run(30.1), NEAR), run(30.0), "too far away");
        let closed = |x: f64| PathData::new(vec![SubPath::polyline(&[Point::new(x, 0.0), Point::new(30.0, 0.0), Point::new(0.0, 30.0)], true)]);
        assert_eq!(joined_at_ends(&closed(0.0), &closed(0.01), NEAR), closed(0.01));
    }

    #[test]
    fn a_malformed_gap_flag_keeps_the_drawn_art() {
        let face = format!("{BLUE} Xa\n{}f\n", ai::rect(40.0, 40.0, 60.0, 60.0));
        for value in ["(bad)", "2"] {
            let flag = format!("%_{value} /Bool ({DETECT}) ,\n");
            stays_drawn(&(source(&squares(), &flag) + &drawn(&face, "")));
        }
    }
}
