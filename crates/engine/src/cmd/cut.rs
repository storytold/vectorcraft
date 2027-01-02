//! Cutting tools' commands: Mirror & Cut, Line Cut and Rectangle Cut.
//!
//! They work on the selected paths and compound paths (inside groups too; a compound path is cut
//! as one shape): filled shapes through `craft-pathops` booleans against a half-plane or a
//! rectangle, open paths by splitting them where they cross the line or the rectangle's edge (the
//! Knife and Path Eraser helpers). Each command is one undo step; the tools in
//! `vectorcraft_tools::cut` preview it live while dragging.

use std::collections::VecDeque;

use craft_geom::{Affine, Anchor, BezPath, FillRule, PathData, Point, Rect, Shape, SubPath, Vec2};
use craft_pathops as po;
use craft_pathops::BoolOp;
use kurbo::CubicBez;
use serde_json::{Value, json};
use vectorcraft_doc::rounding::same_point;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::draw2::{
    clipping_targets, components, erase_outline, erase_outline_within, filled_areas, ids_json, keeps_pieces_in_one_path, replace_cut_pieces,
    running_like, same_segments,
};
use super::edit::selected_roots;
use super::pathops::{Beside, node_path};
use super::{CommandSpec, Result, Session, bad, cmd, finite_numbers, has_selection, point_param};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "path.mirrorCut",
            "Mirror & Cut",
            [],
            None,
            "{axis?: \"vertical\"|\"horizontal\"|\"free\" (vertical), from?: [x,y], to?: [x,y] (free: the axis through both; vertical/horizontal: the axis through `from`, default the selection's centre), keep?: \"left\"|\"right\"|\"top\"|\"bottom\" (the side kept; default left, or top for a horizontal-ish axis)} cut the selected paths and compound paths at the axis, reflect the kept half across it and join both halves into one closed shape (open paths are joined where they meet the axis); art wholly on the other side is deleted, and an object that has the resulting outline already stays as it is and among the ids; as one undo step, or none when no object changes → {ids, removed}",
            has_selection,
            mirror_cut
        ),
        cmd!(
            "path.lineCut",
            "Line Cut",
            [],
            None,
            "{from: [x,y], to: [x,y]} split the selected paths and compound paths along the line through both points, extended across the art: filled shapes become their pieces on each side (holes kept), open paths split where they cross, and a key of a blend or a compound clipping path stays one object with the pieces of this and earlier cuts as its subpaths; a line that splits nothing, such as one that only follows the edge of an earlier cut, changes nothing; as one undo step → {ids, removed: 0}",
            has_selection,
            line_cut
        ),
        cmd!(
            "path.rectCut",
            "Rectangle Cut",
            [],
            None,
            "{rect: [x, y, width, height]} or {from: [x,y], to: [x,y]} (opposite corners) crop the selected paths and compound paths to the rectangle as real geometry (not a clipping mask): filled shapes are intersected with it, open paths keep their parts inside, art wholly outside is deleted, and the pieces of an earlier cut in a key of a blend or a compound clipping path stay separate subpaths; as one undo step → {ids, removed}",
            has_selection,
            rect_cut
        ),
    ]
}

/// Largest coordinate the cut commands accept on a standard canvas (keeps the half-plane polygons
/// finite); an infinite canvas takes coordinates up to its own limit ([`max_coord`]).
const MAX_COORD: f64 = 1e7;

/// Largest coordinate the cut commands accept in the document they act on.
fn max_coord() -> f64 {
    crate::coord_limit().max(MAX_COORD)
}
/// How close an open path's end must be to the axis to be joined to its reflection.
const AXIS_TOL: f64 = 1e-3;

/// Contours no wider than this on average are left by rounding, not by the cut.
const SLIVER_WIDTH: f64 = 1e-5;

/// Closed outlines whose points differ by at most this distance count as the same. The difference is below the
/// resolution of the boolean operations ([`po::DEFAULT_PRECISION`]).
const SAME_OUTLINE: f64 = 1e-4;

/// A straight line through `p` along the unit vector `d`.
#[derive(Clone, Copy, Debug)]
struct Axis {
    p: Point,
    d: Vec2,
}

impl Axis {
    /// The line through `a` and `b` (`None` when they coincide). The direction of an upright or level
    /// line has a length of exactly 1.
    fn through(a: Point, b: Point) -> Option<Self> {
        let v = b - a;
        let len = v.hypot();
        let d = if v.x == 0.0 || v.y == 0.0 { Vec2::new(v.x / len, v.y / len) } else { v / len };
        (len > 1e-9 && len.is_finite()).then_some(Axis { p: a, d })
    }

    /// Signed distance of `q` from the line: positive on the side `d` points to when turned a
    /// quarter turn clockwise on screen (y pointing down).
    fn side(&self, q: Point) -> f64 {
        self.d.cross(q - self.p)
    }

    /// Whether `q` is on the side where [`Axis::side`] times `sign` is negative. A point that only the rounding of
    /// `side` puts there is on the line.
    fn behind(&self, q: Point, sign: f64) -> bool {
        let far = [q.x, q.y, self.p.x, self.p.y].into_iter().fold(0.0, |far: f64, v| far.max(v.abs()));
        self.side(q) * sign < -16.0 * f64::EPSILON * far
    }

    /// Tests whether `q` is on the axis within rounding.
    fn on_axis(&self, q: Point) -> bool {
        !self.behind(q, 1.0) && !self.behind(q, -1.0)
    }

    /// Whether all of `pd` lies on one side of the line, judged by the box around its anchors and handles.
    fn misses(&self, pd: &PathData) -> bool {
        pd.control_bounds().is_none_or(|b| {
            let sides = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(|c| self.side(c.into()));
            sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0)
        })
    }

    /// `q` moved onto the line. An upright line keeps the y of `q` exactly, and a level one its x.
    fn project(&self, q: Point) -> Point {
        if self.d.x == 0.0 {
            Point::new(self.p.x, q.y)
        } else if self.d.y == 0.0 {
            Point::new(q.x, self.p.y)
        } else {
            self.p + self.d * self.d.dot(q - self.p)
        }
    }

    /// The reflection across the line.
    fn reflection(&self) -> Affine {
        let (x, y) = (self.d.x, self.d.y);
        let (a, b, d) = (2.0 * x * x - 1.0, 2.0 * x * y, 2.0 * y * y - 1.0);
        let p = self.p;
        Affine::new([a, b, b, d, p.x - (a * p.x + b * p.y), p.y - (b * p.x + d * p.y)])
    }

    /// A polygon covering everything in `around` on one side of the line (`sign` > 0: where
    /// [`Axis::side`] is positive).
    fn half_plane(&self, sign: f64, around: Rect) -> PathData {
        let r = around.width() + around.height() + self.p.distance(around.center()) + 10.0;
        let n = Vec2::new(-self.d.y, self.d.x) * sign.signum() * 2.0 * r;
        let (a, b) = (self.p - self.d * r, self.p + self.d * r);
        polygon(&[a, b, b + n, a + n])
    }
}

fn polygon(pts: &[Point]) -> PathData {
    PathData::single(SubPath::new(pts.iter().map(|p| Anchor::corner(*p)).collect(), true))
}

/// A point param that must be finite and within [`max_coord`].
fn point_req(p: &Value, key: &str, cmd: &str) -> Result<Point> {
    let q = point_param(p, key).ok_or_else(|| bad(cmd, format!("missing point `{key}` ([x, y])")))?;
    if q.x.abs() > max_coord() || q.y.abs() > max_coord() {
        return Err(bad(cmd, format!("`{key}` is out of range")));
    }
    Ok(q)
}

/// The editable paths and compound paths in the selection (inside groups and layers too; a
/// compound path is one target; guides and clipping paths are left alone).
fn cut_targets(s: &Session) -> Result<Vec<NodeId>> {
    fn visit(n: &Node, out: &mut Vec<NodeId>) {
        match &n.kind {
            NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. } => out.push(n.id),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().for_each(|c| visit(c, out)),
            _ => {}
        }
    }
    let roots = selected_roots(s)?;
    let doc = &s.doc()?.doc;
    let mut out = vec![];
    for id in roots {
        if let Some(n) = doc.node(id) {
            visit(n, &mut out);
        }
    }
    out.dedup();
    let editable = doc.editable();
    out.retain(|id| editable(*id));
    Ok(out)
}

/// What a cut does to each object: its new pieces (none deletes it), or `None` when it has the outline that the cut makes.
type Plan = Vec<(NodeId, Option<Vec<PathData>>)>;

/// What a cut makes of one object: its pieces (`None`: unchanged), or the pathops refusal.
type Cut = std::result::Result<Option<Vec<PathData>>, po::PathOpsError>;

/// Run `cut` on every target's geometry (`None`: unchanged) and apply the result as one undo step. A shape the
/// booleans refuse (too complex, too far out) fails the command with the art untouched: it is not "nothing on that side".
/// With `cut_area`, an object that keeps its pieces in one path is cut piece by piece ([`cut_each_area`]). An object that
/// gets its own outline back ([`same_outline`]) is among the returned ids and stays as it is.
fn run_cut(
    s: &mut Session,
    cmd: &str,
    label: &str,
    cut: &dyn Fn(&PathData, FillRule) -> Cut,
    cut_area: Option<&dyn Fn(&PathData) -> Cut>,
) -> Result<Value> {
    let targets = cut_targets(s)?;
    if targets.is_empty() {
        return Err(bad(cmd, "select paths or compound paths"));
    }
    let doc = &s.doc()?.doc;
    let mut plan: Plan = vec![];
    for id in targets {
        let Some((pd, rule)) = doc.node(id).and_then(node_path) else { continue };
        if pd.subpaths.iter().flat_map(|sp| &sp.anchors).any(|a| !(a.p.x.is_finite() && a.p.y.is_finite())) {
            return Err(bad(cmd, "paths contain invalid coordinates"));
        }
        let refused = |e: String| bad(cmd, format!("the cut cannot be made on this art: {e}"));
        let Some(mut pieces) = cut(&pd, rule).map_err(|e| refused(e.to_string()))? else { continue };
        if let Some(cut_area) = cut_area
            && pd.is_closed()
            && keeps_pieces_in_one_path(doc, id)
        {
            let areas = filled_areas(&pd, rule, true).map_err(refused)?;
            // A single area is what `cut` has cut already.
            if areas.len() > 1 {
                match cut_each_area(areas, cut_area).map_err(|e| refused(e.to_string()))? {
                    Some(apart) => pieces = apart,
                    None => continue,
                }
            }
        }
        let same = matches!(pieces.as_slice(), [whole] if same_outline(&pd, whole));
        plan.push((id, (!same).then_some(pieces)));
    }
    apply(s, label, plan)
}

/// Whether `a` and `b` have the same contours. Closed paths use [`SAME_OUTLINE`], and open paths allow only rounding
/// differences. Short segments of a closed contour do not count ([`without_short_segments`]). Each contour of `a` is
/// compared with the next 64 unmatched contours of `b`.
fn same_outline(a: &PathData, b: &PathData) -> bool {
    let near: fn(Point, Point) -> bool = if a.is_closed() { |p, q| p.distance(q) <= SAME_OUTLINE } else { same_point };
    let mut left: VecDeque<(&SubPath, Option<SubPath>)> = b.subpaths.iter().map(|sp| (sp, without_short_segments(sp))).collect();
    a.subpaths.len() == left.len()
        && a.subpaths.iter().all(|sp| {
            let long = without_short_segments(sp);
            let found = left.iter().take(64).position(|(other, other_long)| {
                let shorter = long.is_some() || other_long.is_some();
                same_contour(sp, other, near) || (shorter && same_contour(long.as_ref().unwrap_or(sp), other_long.as_ref().unwrap_or(other), near))
            });
            found.and_then(|k| left.remove(k)).is_some()
        })
}

/// The closed contour `sp` without its short segments, those whose points all lie within [`SAME_OUTLINE`] of the anchor
/// that is kept before them. The boolean operations can leave such a segment where a contour touches the line of the cut.
/// `None` when the contour is open, has no such segment or consists of them.
fn without_short_segments(sp: &SubPath) -> Option<SubPath> {
    let n = sp.anchors.len();
    if !sp.closed || n < 2 {
        return None;
    }
    let short = |from: Point, i: usize| {
        let c = sp.segment(i);
        [c.p1, c.p2, c.p3].iter().all(|q| from.distance(*q) <= SAME_OUTLINE)
    };
    // The walk starts at the end of a segment that is not short, and that segment closes the new contour.
    let start = (0..n).find(|&i| !short(sp.anchors[i].p, i))? + 1;
    let mut anchors = vec![sp.anchors[start % n]];
    for i in start..start + n - 1 {
        let next = sp.anchors[(i + 1) % n];
        match anchors.last_mut() {
            Some(kept) if short(kept.p, i) => kept.h_out = next.h_out,
            _ => anchors.push(next),
        }
    }
    (anchors.len() < n).then(|| SubPath::new(anchors, true))
}

/// Whether the anchors and segment handles of two contours match according to `near`. Closed contours may start at
/// different anchors and run in opposite directions.
fn same_contour(a: &SubPath, b: &SubPath, near: fn(Point, Point) -> bool) -> bool {
    let n = a.anchors.len();
    if !(a.closed && b.closed) || n == 0 || n != b.anchors.len() {
        return same_segments(a, b, &near);
    }
    let same_from = |start: usize, back: bool| {
        (0..n).all(|i| {
            let x = a.segment(i);
            let y = if back {
                let c = b.segment((start + n - 1 - i) % n);
                CubicBez::new(c.p3, c.p2, c.p1, c.p0)
            } else {
                b.segment((start + i) % n)
            };
            near(x.p0, y.p0) && near(x.p1, y.p1) && near(x.p2, y.p2) && near(x.p3, y.p3)
        })
    };
    let first = a.segment(0).p0;
    // A contour can go through the place of its first anchor more than once.
    b.anchors.iter().enumerate().filter(|(_, other)| near(first, other.p)).take(8).any(|(k, _)| same_from(k, false) || same_from(k, true))
}

/// What `cut_area` makes of `areas` ([`filled_areas`] of one object), `None` when it changes none of them. The pieces of
/// an earlier cut share an edge, and a cut of the whole object would unite them.
fn cut_each_area(areas: Vec<PathData>, cut_area: &dyn Fn(&PathData) -> Cut) -> Cut {
    let mut changed = false;
    let mut out = vec![];
    for area in areas {
        match cut_area(&area)? {
            Some(pieces) => {
                changed = true;
                // All contours run the way the areas do, which the next cut needs to tell a hole from a piece in it.
                out.extend(pieces.into_iter().map(|piece| running_like(piece, &area)));
            }
            None => out.push(area),
        }
    }
    Ok(changed.then_some(out))
}

/// Gives the objects of `plan` their new pieces as one undo step and selects what is left. When every object stays as it
/// is, there is no step and the selection stays.
fn apply(s: &mut Session, label: &str, plan: Plan) -> Result<Value> {
    let changed: Vec<NodeId> = plan.iter().filter(|(_, pieces)| pieces.is_some()).map(|(id, _)| *id).collect();
    let (ids, removed): (Vec<NodeId>, usize) = if changed.is_empty() {
        (plan.into_iter().map(|(id, _)| id).collect(), 0)
    } else {
        s.edit(label, |d: &mut Document, sel| {
            let clipping = clipping_targets(d, changed.iter().copied());
            let (mut all, mut removed) = (vec![], 0);
            let mut cut = Beside::replacing(d, &changed);
            for (id, pieces) in plan {
                let Some(pieces) = pieces else {
                    all.push(id);
                    continue;
                };
                let made = replace_cut_pieces(d, &mut cut, id, pieces, clipping.contains(&id))?;
                removed += made.is_empty() as usize;
                all.extend(made);
            }
            cut.finish(d)?;
            sel.set(all.iter().copied());
            Ok((all, removed))
        })?
    };
    let mut out = ids_json(&ids);
    out["removed"] = json!(removed);
    Ok(out)
}

/// Bounds of `pd` grown a little (the reference box of the half-planes).
fn reach(pd: &PathData) -> Rect {
    pd.control_bounds().unwrap_or_default().inflate(1.0, 1.0)
}

/// `pd ∩ region`, dropping slivers.
pub(super) fn intersect(pd: &PathData, rule: FillRule, region: &PathData) -> std::result::Result<PathData, po::PathOpsError> {
    let mut r = po::try_boolean(pd, rule, region, FillRule::NonZero, BoolOp::Intersect, po::DEFAULT_PRECISION)?;
    // Where the region ends along a slanted edge of the art, rounding leaves strips up to about 1e-6 pt wide.
    r.subpaths.retain(|sp| {
        let mut outline = BezPath::new();
        sp.to_bezpath_into(&mut outline);
        sp.area().abs() > SLIVER_WIDTH * outline.perimeter(1e-3) / 2.0
    });
    Ok(if po::try_area(&r, FillRule::NonZero)? <= 1e-6 { PathData::default() } else { r })
}

// ---------- Line Cut ----------

fn line_cut(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.lineCut";
    let axis = Axis::through(point_req(p, "from", C)?, point_req(p, "to", C)?).ok_or_else(|| bad(C, "`from` and `to` must differ"))?;
    let cut_area = |area: &PathData| if axis.misses(area) { Ok(None) } else { split_by_line(area, FillRule::NonZero, &axis) };
    run_cut(s, C, "Line Cut", &|pd, rule| split_by_line(pd, rule, &axis), Some(&cut_area))
}

/// `pd` split by the line: the pieces on both sides, `None` when the line misses it.
fn split_by_line(pd: &PathData, rule: FillRule, axis: &Axis) -> Cut {
    if pd.is_closed() {
        let around = reach(pd);
        let a = intersect(pd, rule, &axis.half_plane(1.0, around))?;
        let b = intersect(pd, rule, &axis.half_plane(-1.0, around))?;
        if a.is_empty() || b.is_empty() {
            return Ok(None);
        }
        return Ok(Some(components(&a).into_iter().chain(components(&b)).collect()));
    }
    // Open paths: each contour becomes its parts on each side (each pass removes the other side). A contour that is on
    // one side stays as it is.
    let mut split = false;
    let mut subs = vec![];
    for sp in &pd.subpaths {
        let contour = PathData::single(sp.clone());
        let a = erase_outline(&contour, f64::INFINITY, &|q| axis.behind(q, 1.0)).filter(|a| !a.is_empty());
        let b = erase_outline(&contour, f64::INFINITY, &|q| !axis.behind(q, 1.0)).filter(|b| !b.is_empty());
        if let (Some(a), Some(b)) = (a, b) {
            split = true;
            subs.extend(a.into_iter().chain(b).flat_map(|p| p.subpaths));
        } else {
            subs.push(sp.clone());
        }
    }
    if !split {
        return Ok(None);
    }
    Ok(Some(if pd.subpaths.len() == 1 { subs.into_iter().map(PathData::single).collect() } else { vec![PathData::new(subs)] }))
}

// ---------- Rectangle Cut ----------

fn rect_cut(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.rectCut";
    let rect = match p.get("rect") {
        Some(v) => {
            // All four or nothing: a malformed entry dropped would cut a different region.
            let [x, y, w, h] = finite_numbers(v).ok_or_else(|| bad(C, "rect must be [x, y, width, height]"))?;
            Rect::new(x, y, x + w, y + h).abs()
        }
        None => Rect::from_points(point_req(p, "from", C)?, point_req(p, "to", C)?),
    };
    let finite = [rect.x0, rect.y0, rect.x1, rect.y1].iter().all(|v| v.is_finite() && v.abs() <= max_coord());
    if !finite || rect.width() <= 1e-9 || rect.height() <= 1e-9 {
        return Err(bad(C, "the rectangle must have a width and a height"));
    }
    run_cut(s, C, "Rectangle Cut", &|pd, rule| crop(pd, rule, rect), Some(&|area| crop(area, FillRule::NonZero, rect)))
}

/// `pd` cropped to `rect`: `None` when it lies inside, no pieces when it lies outside.
fn crop(pd: &PathData, rule: FillRule, rect: Rect) -> Cut {
    let Some(b) = pd.bounds() else { return Ok(None) };
    if rect.inflate(1e-9, 1e-9).contains_rect(b) {
        return Ok(None);
    }
    if pd.is_closed() {
        // Wholly outside: nothing is left, whatever the booleans would make of the rectangle's coordinates.
        if rect.intersect(b).is_zero_area() {
            return Ok(Some(vec![]));
        }
        let r = intersect(
            pd,
            rule,
            &polygon(&[rect.origin(), Point::new(rect.x1, rect.y0), Point::new(rect.x1, rect.y1), Point::new(rect.x0, rect.y1)]),
        )?;
        return Ok(Some(if r.is_empty() { vec![] } else { vec![r] }));
    }
    let inside = rect.inflate(1e-9, 1e-9);
    // Aim for samples every half of the rectangle's shorter side. Segments exceeding the sampling
    // limit also use edge crossings and their midpoints to find narrow retained pieces.
    let step = rect.width().min(rect.height()) / 2.0;
    let corners = [rect.origin(), Point::new(rect.x1, rect.y0), Point::new(rect.x1, rect.y1), Point::new(rect.x0, rect.y1)];
    let edges: Vec<kurbo::Line> = (0..4).map(|k| kurbo::Line::new(corners[k], corners[(k + 1) % 4])).collect();
    let outside = |q: Point| !(q.x >= inside.x0 && q.x <= inside.x1 && q.y >= inside.y0 && q.y <= inside.y1);
    let Some(pieces) = erase_outline_within(pd, step, &outside, &edges) else {
        return Ok(None);
    };
    Ok(Some(if pd.subpaths.len() == 1 || pieces.is_empty() {
        pieces
    } else {
        vec![PathData::new(pieces.into_iter().flat_map(|p| p.subpaths).collect())]
    }))
}

// ---------- Mirror & Cut ----------

fn mirror_cut(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.mirrorCut";
    let kind = super::recorded_text(p, "axis", C)?.unwrap_or("vertical");
    let at = || -> Result<Point> {
        match p.get("from") {
            Some(_) => point_req(p, "from", C),
            None => {
                let roots = selected_roots(s)?;
                let b = s.doc()?.doc.bounds_of(&roots, false).ok_or_else(|| bad(C, "the selection has no bounds"))?;
                Ok(b.center())
            }
        }
    };
    let axis = match kind {
        "vertical" => {
            let a = at()?;
            Axis { p: a, d: Vec2::new(0.0, 1.0) }
        }
        "horizontal" => {
            let a = at()?;
            Axis { p: a, d: Vec2::new(1.0, 0.0) }
        }
        "free" => Axis::through(point_req(p, "from", C)?, point_req(p, "to", C)?).ok_or_else(|| bad(C, "`from` and `to` must differ"))?,
        other => return Err(bad(C, format!("unknown axis `{other}` (vertical|horizontal|free)"))),
    };
    let sign = keep_sign(&axis, super::recorded_text(p, "keep", C)?).map_err(|e| bad(C, e))?;
    // Joins both halves into one shape, so the pieces of an earlier cut are united too.
    run_cut(s, C, "Mirror & Cut", &|pd, rule| mirror(pd, rule, &axis, sign).map(Some), None)
}

/// The sign of [`Axis::side`] on the side `keep` names (default: left, or top when the axis runs
/// more across than down).
fn keep_sign(axis: &Axis, keep: Option<&str>) -> std::result::Result<f64, String> {
    let keep = keep.unwrap_or(if axis.d.x.abs() > axis.d.y.abs() { "top" } else { "left" });
    let toward = match keep {
        "left" => Vec2::new(-1.0, 0.0),
        "right" => Vec2::new(1.0, 0.0),
        "top" => Vec2::new(0.0, -1.0),
        "bottom" => Vec2::new(0.0, 1.0),
        other => return Err(format!("unknown side `{other}` (left|right|top|bottom)")),
    };
    let s = axis.d.cross(toward);
    if s.abs() < 1e-6 {
        return Err(format!("`{keep}` is not a side of this axis"));
    }
    Ok(s.signum())
}

/// The kept half of `pd` and its reflection, joined (no pieces when nothing is on the kept side).
fn mirror(pd: &PathData, rule: FillRule, axis: &Axis, sign: f64) -> std::result::Result<Vec<PathData>, po::PathOpsError> {
    let m = axis.reflection();
    if pd.is_closed() {
        let kept = intersect(pd, rule, &axis.half_plane(sign, reach(pd)))?;
        if kept.is_empty() {
            return Ok(vec![]);
        }
        // The booleans do not always join edges whose ends are a rounding error apart, so both halves get the same
        // points on the axis.
        let (mut half, mut other) = (vec![], vec![]);
        for sp in &kept.subpaths {
            let (a, b): (Vec<Anchor>, Vec<Anchor>) = sp.anchors.iter().map(|a| with_reflection(a, axis, m, SLIVER_WIDTH)).unzip();
            half.push(SubPath::new(a, sp.closed));
            other.push(SubPath::new(b, sp.closed));
        }
        let (half, other) = (PathData::new(half), PathData::new(other));
        let joined = po::try_boolean(&half, FillRule::NonZero, &other, FillRule::NonZero, BoolOp::Union, po::DEFAULT_PRECISION)?;
        return Ok(if joined.is_empty() { vec![] } else { vec![joined] });
    }
    let subs: Vec<SubPath> = pd.subpaths.iter().flat_map(|sp| mirror_open_contour(sp, axis, m, sign)).collect();
    Ok(if subs.is_empty() { vec![] } else { vec![PathData::new(subs)] })
}

/// Clips a contour to the kept side and reflects its runs across the axis.
fn mirror_open_contour(sp: &SubPath, axis: &Axis, m: Affine, sign: f64) -> Vec<SubPath> {
    // Sampling a shallow crossing can leave a short segment past the on-axis anchor of a joined reflection.
    if joined_near_axis(sp, axis, m) {
        return vec![sp.clone()];
    }
    let contour = PathData::single(sp.clone());
    match erase_outline(&contour, f64::INFINITY, &|q| axis.behind(q, sign)) {
        Some(pieces) => pieces.iter().flat_map(|p| &p.subpaths).flat_map(|run| mirror_open(run, axis, m)).collect(),
        None => mirror_open(sp, axis, m),
    }
}

/// Tests whether a narrow open contour consists of a run on one side and its reflection joined at the middle anchor.
fn joined_near_axis(sp: &SubPath, axis: &Axis, m: Affine) -> bool {
    let segments = sp.segment_count();
    if sp.closed || segments == 0 || !segments.is_multiple_of(2) {
        return false;
    }
    let middle = segments / 2;
    let start = sp.anchors[0].p;
    let side = axis.side(start).signum();
    if axis.on_axis(start) || !axis.on_axis(sp.anchors[middle].p) || !axis.behind(sp.anchors[segments].p, side) {
        return false;
    }
    (0..middle).all(|i| {
        let a = sp.segment(i);
        let b = sp.segment(segments - 1 - i);
        [a.p0, a.p1, a.p2, a.p3]
            .into_iter()
            .zip([b.p3, b.p2, b.p1, b.p0])
            .all(|(p, q)| axis.side(p).abs() <= AXIS_TOL && !axis.behind(p, side) && !axis.behind(q, -side) && same_point(m * p, q))
    })
}

/// An anchor and its reflection. An anchor no further than `reach` from the axis is moved onto it with its handles, and
/// its reflection has exactly the same point.
fn with_reflection(a: &Anchor, axis: &Axis, m: Affine, reach: f64) -> (Anchor, Anchor) {
    if axis.side(a.p).abs() > reach {
        return (*a, a.transform(m));
    }
    let p = axis.project(a.p);
    let here = Anchor::with_handles(p, p + (a.h_in - a.p), p + (a.h_out - a.p));
    let across = |h: Point| if h == p { p } else { m * h };
    (here, Anchor::with_handles(p, across(here.h_in), across(here.h_out)))
}

/// Returns an open run and its reflection, joining ends within [`AXIS_TOL`] of the axis. When the whole run is
/// within that tolerance, only ends on the axis within rounding are joined. A run entirely on the axis within
/// rounding is its own reflection and is returned alone.
fn mirror_open(sp: &SubPath, axis: &Axis, m: Affine) -> Vec<SubPath> {
    let near = |q: Point| axis.side(q).abs() <= AXIS_TOL;
    let on_axis = |q| axis.on_axis(q);
    let all_points = |test: &dyn Fn(Point) -> bool| {
        sp.anchors.iter().all(|a| test(a.p))
            && (0..sp.segment_count()).all(|i| {
                let c = sp.segment(i);
                test(c.p1) && test(c.p2)
            })
    };
    if all_points(&on_axis) {
        return vec![sp.clone()];
    }
    let all_near = all_points(&near);
    let on = |a: Option<&Anchor>| a.is_some_and(|a| if all_near { on_axis(a.p) } else { near(a.p) });
    let (start_on, end_on) = (on(sp.anchors.first()), on(sp.anchors.last()));
    if sp.closed || sp.anchors.len() < 2 || !(start_on || end_on) {
        return vec![sp.clone(), SubPath::new(sp.anchors.iter().map(|a| a.transform(m)).collect(), sp.closed)];
    }
    // The run ends on the axis; the reflection comes back from there.
    let mut run = sp.clone();
    if !end_on {
        run.reverse();
    }
    let run = run.anchors.into_vec();
    let Some((last, body)) = run.split_last() else { return vec![] };
    let (end, back) = with_reflection(last, axis, m, AXIS_TOL);
    let mut anchors = body.to_vec();
    anchors.push(Anchor::with_handles(end.p, end.h_in, back.h_in));
    anchors.extend(body.iter().rev().map(|a| Anchor::with_handles(m * a.p, m * a.h_out, m * a.h_in)));
    let closed = start_on && end_on && anchors.len() > 2;
    if closed && let Some(first) = anchors.first_mut() {
        // The start and its reflection meet on the axis: one closed shape.
        let (start, back) = with_reflection(first, axis, m, AXIS_TOL);
        *first = Anchor::with_handles(start.p, back.h_out, start.h_out);
        anchors.pop();
    }
    vec![SubPath::new(anchors, closed)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflection_maps_across_the_axis() {
        let a = Axis::through(Point::new(0.0, 0.0), Point::new(10.0, 10.0)).unwrap();
        let q = a.reflection() * Point::new(5.0, 0.0);
        assert!((q.x - 0.0).abs() < 1e-9 && (q.y - 5.0).abs() < 1e-9, "{q:?}");
        let v = Axis { p: Point::new(100.0, 0.0), d: Vec2::new(0.0, 1.0) };
        let q = v.reflection() * Point::new(90.0, 7.0);
        assert!((q.x - 110.0).abs() < 1e-9 && (q.y - 7.0).abs() < 1e-9);
    }

    #[test]
    fn points_that_give_no_direction_give_no_axis() {
        let from = Point::new(50.2, 500.1);
        for by in [Vec2::ZERO, Vec2::new(0.0, 1e-10), Vec2::new(1e-10, 1e-10), Vec2::new(f64::INFINITY, 0.0)] {
            assert!(Axis::through(from, from + by).is_none(), "{by:?}");
        }
    }

    #[test]
    fn keep_names_a_side_of_the_axis() {
        let v = Axis { p: Point::ZERO, d: Vec2::new(0.0, 1.0) };
        let left = keep_sign(&v, Some("left")).unwrap();
        assert!(v.side(Point::new(-5.0, 0.0)) * left > 0.0);
        assert_eq!(keep_sign(&v, None).unwrap(), left);
        assert!(keep_sign(&v, Some("top")).is_err());
        let h = Axis { p: Point::ZERO, d: Vec2::new(1.0, 0.0) };
        let top = keep_sign(&h, None).unwrap();
        assert!(h.side(Point::new(0.0, -5.0)) * top > 0.0);
    }

    #[test]
    fn a_line_misses_art_on_one_side_of_it() {
        let square = |x: f64| polygon(&[Point::new(x, 0.0), Point::new(x + 10.0, 0.0), Point::new(x + 10.0, 10.0), Point::new(x, 10.0)]);
        let axis = Axis { p: Point::new(20.0, 0.0), d: Vec2::new(0.0, 1.0) };
        // Beside the line, and touching it from either side.
        for x in [0.0, 10.0, 20.0, 30.0] {
            assert!(axis.misses(&square(x)), "{x}");
        }
        assert!(!axis.misses(&square(15.0)));
    }

    /// Segments within 0.0001 pt of an anchor do not change an outline, wherever the contour starts and whichever way it
    /// runs. A longer one does, and so do short ones that add up to more, and a loop that comes back to its anchor.
    #[test]
    fn short_segments_beside_an_anchor_leave_an_outline_the_same() {
        let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(Point::from);
        let square = polygon(&corners);
        for (after, added, same) in [
            (1, vec![(10.0, 3e-5)], true),
            (1, vec![(10.0, 3e-5), (10.0, 6e-5)], true),
            (3, vec![(0.0, 3e-5)], true),
            (1, vec![(10.0, 2e-4)], false),
            (1, vec![(10.0, 4e-5), (10.0, 8e-5), (10.0, 1.2e-4), (10.0, 1.6e-4)], false),
        ] {
            let between: Vec<Point> = added.iter().copied().map(Point::from).collect();
            let mut points = [&corners[..=after], &between, &corners[after + 1..]].concat();
            for turn in 0..points.len() {
                points.rotate_left(1);
                let back: Vec<Point> = points.iter().rev().copied().collect();
                for other in [polygon(&points), polygon(&back)] {
                    assert_eq!(same_outline(&square, &other), same, "{added:?} after {after}, turned by {turn}");
                    assert_eq!(same_outline(&other, &square), same, "{added:?} after {after}, turned by {turn}");
                }
            }
        }
        let mut anchors: Vec<Anchor> = corners.iter().map(|p| Anchor::corner(*p)).collect();
        anchors[1].h_out = Point::new(14.0, -4.0);
        anchors.insert(2, Anchor::with_handles(Point::new(10.0, 3e-5), Point::new(14.0, 4.0), Point::new(10.0, 3e-5)));
        let looped = PathData::single(SubPath::new(anchors, true));
        assert!(!same_outline(&square, &looped) && !same_outline(&looped, &square));
        let dot = polygon(&corners.map(|p| Point::new(p.x * 1e-6, p.y * 1e-6)));
        assert!(same_outline(&dot, &dot) && !same_outline(&dot, &square));
    }

    #[test]
    fn intersect_drops_slivers_along_a_long_edge() {
        let strip = |x0: f64, x1: f64| polygon(&[Point::new(x0, 0.0), Point::new(x1, 0.0), Point::new(x1, 100.0), Point::new(x0, 100.0)]);
        let region = strip(10.0, 50.0);
        let kept = |art: &PathData| intersect(art, FillRule::NonZero, &region).unwrap().subpaths.len();
        // 2e-6 pt of the art lies in the region: 2e-4 square points.
        assert_eq!(kept(&strip(0.0, 10.000002)), 0);
        assert_eq!(kept(&strip(0.0, 10.1)), 1);
    }

    #[test]
    fn open_half_mirrors_into_a_closed_shape() {
        // An arch from the axis and back to it: its reflection closes it.
        let axis = Axis { p: Point::new(50.0, 0.0), d: Vec2::new(0.0, 1.0) };
        let sp = SubPath::new(
            vec![Anchor::corner(Point::new(50.0, 0.0)), Anchor::corner(Point::new(10.0, 50.0)), Anchor::corner(Point::new(50.0, 100.0))],
            false,
        );
        let out = mirror_open(&sp, &axis, axis.reflection());
        assert_eq!(out.len(), 1);
        assert!(out[0].closed);
        assert_eq!(out[0].anchors.len(), 4);
        assert!(out[0].anchors.iter().any(|a| (a.p.x - 90.0).abs() < 1e-9));
        // One end on the axis: one open path through it.
        let sp = SubPath::new(vec![Anchor::corner(Point::new(10.0, 0.0)), Anchor::corner(Point::new(50.0, 40.0))], false);
        let out = mirror_open(&sp, &axis, axis.reflection());
        assert_eq!((out.len(), out[0].closed, out[0].anchors.len()), (1, false, 3));
    }

    /// The line cut at the axis meets its reflection in one anchor that is exactly on the line and on the axis.
    #[test]
    fn a_level_or_upright_line_mirrors_exactly_onto_itself() {
        let (at, line) = (50.2, 0.37);
        for level in [true, false] {
            // The other coordinate of the axis' point is far from the line, so a sum over the distance rounds.
            let place = |along: f64, across: f64| if level { Point::new(along, across) } else { Point::new(across, along) };
            let named = Axis { p: place(at, 500.1), d: if level { Vec2::new(0.0, 1.0) } else { Vec2::new(1.0, 0.0) } };
            // Its length times the reciprocal of the length is just below 1.
            let free = Axis::through(place(at, 500.1), place(at, 549.1)).unwrap();
            for axis in [named, free] {
                let points = mirrored_line(&axis, place(10.3, line), place(83.7, line));
                assert_eq!(points[1], place(at, line), "{axis:?}");
                for p in [points[0], points[2]] {
                    assert_eq!(if level { p.y } else { p.x }, line, "{p:?} across {axis:?}");
                }
            }
        }
    }

    /// The three anchors of the open line from `from` to `to`, cut at `axis` and joined with its reflection.
    fn mirrored_line(axis: &Axis, from: Point, to: Point) -> [Point; 3] {
        let pd = PathData::single(SubPath::polyline(&[from, to], false));
        let out = mirror(&pd, FillRule::NonZero, axis, keep_sign(axis, None).unwrap()).unwrap();
        let [one] = out.as_slice() else { panic!("one path: {out:?}") };
        let points: Vec<Point> = one.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)).collect();
        points.try_into().unwrap()
    }

    #[test]
    fn a_line_cut_at_a_diagonal_axis_joins_its_reflection_there() {
        let axis = Axis::through(Point::ZERO, Point::new(100.0, 100.0)).unwrap();
        let [first, middle, last] = mirrored_line(&axis, Point::new(10.0, 50.0), Point::new(60.0, 20.0));
        assert!(middle.distance(Point::new(35.0, 35.0)) < 1e-6, "{middle:?}");
        assert!(last.distance(Point::new(first.y, first.x)) < 1e-9, "{first:?} and {last:?}");
    }

    /// Rounded points of the line would lie on both sides of the cut.
    #[test]
    fn a_line_along_the_cut_stays_whole() {
        let across = 0.37;
        for (from, to) in [((10.3, across), (83.7, across)), ((across, 10.3), (across, 83.7))] {
            let (from, to) = (Point::from(from), Point::from(to));
            let axis = Axis::through(from, to).unwrap();
            let pd = PathData::single(SubPath::polyline(&[from, to], false));
            assert_eq!(split_by_line(&pd, FillRule::NonZero, &axis).unwrap(), None);
        }
    }

    /// A shape the booleans refuse (here: so far from the origin that the sweep tolerance exceeds the precision) is an error,
    /// not "no pieces": that would make Mirror & Cut delete it and Rectangle Cut crop it to nothing.
    #[test]
    fn a_shape_the_booleans_refuse_is_an_error_not_no_pieces() {
        let far = polygon(&[
            Point::new(1e15, 1e15),
            Point::new(1e15 + 100.0, 1e15),
            Point::new(1e15 + 100.0, 1e15 + 100.0),
            Point::new(1e15, 1e15 + 100.0),
        ]);
        let axis = Axis { p: Point::ZERO, d: Vec2::new(0.0, 1.0) };
        let refused = Some(po::PathOpsError::Degenerate);
        assert_eq!(mirror(&far, FillRule::NonZero, &axis, 1.0).err(), refused);
        assert_eq!(split_by_line(&far, FillRule::NonZero, &axis).err(), refused);
        // A rectangle that far out, against art near the origin, still crops it to nothing.
        let far_rect = Rect::new(1e15, 1e15, 1e15 + 100.0, 1e15 + 100.0);
        let near_art = polygon(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0), Point::new(0.0, 10.0)]);
        assert_eq!(crop(&near_art, FillRule::NonZero, far_rect).unwrap(), Some(vec![]));
        // Near the origin the same cuts work.
        let near = polygon(&[Point::new(-50.0, 0.0), Point::new(50.0, 0.0), Point::new(50.0, 100.0), Point::new(-50.0, 100.0)]);
        assert_eq!(mirror(&near, FillRule::NonZero, &axis, 1.0).unwrap().len(), 1);
        assert_eq!(split_by_line(&near, FillRule::NonZero, &axis).unwrap().map(|p| p.len()), Some(2));
    }
}
