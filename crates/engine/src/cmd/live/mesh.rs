use std::collections::{BTreeMap, BTreeSet};

use craft_geom::{Affine, BezPath, FillRule, Line, ParamCurve, PathData, PathEl, PathSeg, Rect, Shape, Vec2};
use vectorcraft_doc::{LineCap, StrokeAlign, StrokeLayer};
use vectorcraft_render::effects::stroke::{Dot, aligned_width, dash, is_closed, stroke_pieces};

use super::common::{fix_ids, ids_json, is_mesh, replace_with, roots_param, selected_of};
use super::envelope::{outline_of, rows_cols};
use super::{
    Color, Document, EngineError, EnvelopeKind, GradientMesh, MeshAppearance, Node, NodeId, NodeKind, Paint, Point, Result, Session, Value, bad,
    check_numbers, color_param, f64_or, f64_req, finite_numbers, gradient_sampler, json, live, object_param, ok, str_param,
};

// ---------- Gradient mesh ----------

pub(super) fn mesh_create(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.create";
    let (rows, cols) = rows_cols(p, C, (4, 4))?;
    let app = match str_param(p, "appearance") {
        Some(a) => MeshAppearance::parse(a).ok_or_else(|| bad(C, "appearance must be flat|center|edge"))?,
        None => MeshAppearance::Flat,
    };
    check_numbers(p, &["highlight", "tolerance"], C)?;
    let highlight = f64_or(p, "highlight", 100.0).clamp(0.0, 100.0);
    let tol = f64_or(p, "tolerance", 0.0).max(0.0);
    let at = match p.get("at") {
        None => None,
        Some(v) => Some(finite_numbers(v).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(C, "`at` must be [x, y]"))?),
    };
    let (rows, cols) = if at.is_some() { (1, 1) } else { (rows, cols) };
    let roots = roots_param(s, p)?;
    // The objects left as they are, each with why, and for the warning each one's cause without its
    // id, so that objects left for one cause give one message.
    let mut skipped = vec![];
    let mut causes: Vec<String> = vec![];
    let (ids, index) = s.edit("Create Gradient Mesh", |d, sel| {
        let mut out = vec![];
        let mut index = None;
        let mut refused = None;
        skipped.clear();
        causes.clear();
        for id in &roots {
            let Some(n) = d.node(*id).cloned() else { continue };
            let m = if let NodeKind::Image(im) = &n.kind {
                if n.is_distorted_image() {
                    let e = super::super::xform::distorted_image_error(C, *id);
                    skipped.push(json!({"id": id.0, "reason": e.to_string()}));
                    causes.push("an image changed by Perspective Distort or Free Distort can't become a gradient mesh".into());
                    refused.get_or_insert(e);
                    continue;
                }
                // An embedded image: the points take the picture's colours there.
                match image_mesh(d, im, rows, cols) {
                    Ok(mut m) => {
                        m.highlight(app, highlight);
                        Some(m)
                    }
                    Err(why) => {
                        let e = bad(C, why);
                        skipped.push(json!({"id": id.0, "reason": e.to_string()}));
                        causes.push(e.to_string());
                        refused.get_or_insert(e);
                        continue;
                    }
                }
            } else {
                let Some(path) = outline_of(&n) else { continue };
                let rule = match &n.kind {
                    NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
                    _ => continue,
                };
                // A gradient mesh has one outline and no holes, so an object of more than one drawn
                // subpath stays as it is. A closed one-anchor subpath counts when a stroke draws a
                // dot there that shows ([`DotLook`]).
                let mut look = None;
                let drawable_subpaths = path.subpaths.iter().filter(|sp| match (sp.anchors.len(), sp.anchors.first()) {
                    (0, _) => false,
                    (1, Some(anchor)) => {
                        sp.closed && {
                            let look = look.get_or_insert_with(|| DotLook::new(&path, rule));
                            n.appearance.painted_strokes().enumerate().any(|(i, st)| look.shows_dot(i, st, anchor.p, &path))
                        }
                    }
                    _ => true,
                });
                if drawable_subpaths.take(2).count() > 1 {
                    let e = bad(
                        C,
                        if matches!(n.kind, NodeKind::Compound { .. }) {
                            "a compound path can't become a gradient mesh: release it first"
                        } else {
                            "a path of several subpaths can't become a gradient mesh: release it first"
                        },
                    );
                    skipped.push(json!({"id": id.0, "reason": e.to_string()}));
                    causes.push(e.to_string());
                    refused.get_or_insert(e);
                    continue;
                }
                match n.appearance.fill_paint() {
                    // The points take the colours the gradient paints there, over the box the
                    // renderer fits it to: the path's segments, without its lone anchors.
                    Paint::Gradient(g) => path
                        .drawn_bounds(false)
                        .and_then(|b| GradientMesh::for_path_shaded(&path, rows, cols, &*gradient_sampler(&g, b, d), app, highlight)),
                    p => GradientMesh::for_path_painted(&path, rows, cols, &p, app, highlight),
                }
            };
            let Some(mut m) = m else {
                let e = bad(C, "the path has no outline a gradient mesh can follow");
                skipped.push(json!({"id": id.0, "reason": e.to_string()}));
                causes.push(e.to_string());
                refused.get_or_insert(e);
                continue;
            };
            if let Some(q) = at {
                // A point the new mesh can't place its lines at leaves the object as it is.
                match m.add_lines_at(q, tol) {
                    Some(i) => index = Some(i),
                    None => {
                        let e = bad(C, "point is outside the object");
                        skipped.push(json!({"id": id.0, "reason": e.to_string()}));
                        causes.push(e.to_string());
                        refused.get_or_insert(e);
                        continue;
                    }
                }
            }
            let mut mn = Node::new(n.id, NodeKind::Mesh(m));
            mn.name = n.name.clone();
            mn.opacity = n.opacity;
            mn.blend = n.blend;
            mn.locked = n.locked;
            mn.visible = n.visible;
            *d.node_mut(*id).ok_or(EngineError::NoNode(*id))? = mn;
            out.push(*id);
        }
        if out.is_empty() {
            return Err(refused.unwrap_or_else(|| bad(C, "select a path, a compound path or an embedded image")));
        }
        sel.set(out.iter().copied());
        Ok((out, index))
    })?;
    let mut r = ids_json(&ids);
    if let Some(i) = index {
        r["index"] = json!(i);
    }
    if !skipped.is_empty() {
        // The status bar shows `warning`, so it also carries why the skipped objects stayed as they
        // are, each cause once: objects skipped for one cause give one message.
        let mut reasons: Vec<&str> = vec![];
        for reason in causes.iter().map(String::as_str) {
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
        r["warning"] = json!(reasons.join("; "));
        r["skipped"] = json!(skipped);
    }
    Ok(r)
}

/// Stroke and fill geometry shared by all closed one-anchor subpaths of a path.
struct DotLook {
    bp: BezPath,
    closed: bool,
    rule: FillRule,
    fill: Option<DotFill>,
    /// For each painted stroke with a dash pattern, once read: whether the pattern draws the path
    /// solid (it is invalid, or too fine for the whole path).
    solid: Vec<Option<bool>>,
}

impl DotLook {
    fn new(path: &PathData, rule: FillRule) -> Self {
        let bp = path.to_bezpath();
        DotLook { closed: is_closed(&bp), bp, rule, fill: None, solid: vec![] }
    }

    /// Check whether a round or projecting cap paints at this closed one-anchor subpath.
    /// Invalid or too-fine dash patterns draw solid. A solid stroke with a width profile draws no dot.
    fn shows_dot(&mut self, i: usize, st: &StrokeLayer, at: Point, path: &PathData) -> bool {
        if !(st.width > 0.0 && st.opacity > 0.0 && matches!(st.cap, LineCap::Round | LineCap::Square)) {
            return false;
        }
        let solid_dot = Dot { at, dir: Vec2::new(1.0, 0.0), t: 0.0 };
        let dots = match &st.dash {
            None if st.profile.is_some() => return false,
            None => vec![solid_dot],
            Some(d) => {
                if self.solid.len() <= i {
                    self.solid.resize(i + 1, None);
                }
                let bp = &self.bp;
                if *self.solid[i].get_or_insert_with(|| dash(&stroke_pieces(bp, st).line, d).is_none()) {
                    if st.profile.is_some() {
                        return false;
                    }
                    vec![solid_dot]
                } else {
                    // The pattern restarts on every subpath, so the subpath's own dots are those
                    // the pattern puts on it alone.
                    let mut lone = BezPath::new();
                    lone.move_to(at);
                    lone.close_path();
                    let Some(dashed) = dash(&lone, d) else { return true };
                    dashed.dots
                }
            }
        };
        let width = aligned_width(st, self.closed);
        dots.into_iter().any(|dot| {
            let (left, right) = st.profile.as_ref().map_or((1.0, 1.0), |p| p.at(dot.t));
            let (left, right) = (left.max(0.0), right.max(0.0));
            let half = width * (left + right) / 4.0;
            let at = dot.at + Vec2::new(dot.dir.y, -dot.dir.x) * (width * (left - right) / 4.0);
            if !half.is_finite() || !at.is_finite() {
                return true;
            }
            if half <= 0.0 {
                return false;
            }
            if !self.closed || st.align == StrokeAlign::Center {
                return true;
            }
            let fill = self.fill.get_or_insert_with(|| DotFill::new(path, self.rule));
            fill.shows(at, dot.dir, half, st.cap, st.align == StrokeAlign::Inside, self.rule)
        })
    }
}

enum DotFill {
    Empty,
    Edges(DotEdges),
    Invalid,
}

impl DotFill {
    fn new(path: &PathData, rule: FillRule) -> Self {
        let mut fill = BezPath::new();
        for sp in path.subpaths.iter().filter(|sp| sp.anchors.len() > 1) {
            sp.to_bezpath_into(&mut fill);
            if !sp.closed {
                fill.close_path();
            }
        }
        if !fill.is_finite() {
            return Self::Invalid;
        }
        // Merge straight retraces before counting edges so a split return contributes no winding.
        let mut segments = Vec::new();
        for mut seg in fill.segments().filter(craft_geom::bez::has_length) {
            while let (Some(&PathSeg::Line(prev)), PathSeg::Line(next)) = (segments.last(), seg) {
                let (a, b, c) = (prev.p0, prev.p1, next.p1);
                let turns_back = b.x < a.x.min(c.x) || b.x > a.x.max(c.x) || b.y < a.y.min(c.y) || b.y > a.y.max(c.y);
                if b != next.p0 || !turns_back || !exactly_collinear(a, b, c) {
                    break;
                }
                segments.pop();
                seg = PathSeg::Line(Line::new(a, c));
            }
            if craft_geom::bez::has_length(&seg) {
                segments.push(seg);
            }
        }
        // Exact coincident edges cancel in pairs for EvenOdd, or in opposite directions for NonZero.
        let mut counts = BTreeMap::new();
        for seg in segments {
            let (forward, reverse) = (edge_key(seg), edge_key(seg.reverse()));
            let (key, seg, sign) = if forward <= reverse { (forward, seg, 1) } else { (reverse, seg.reverse(), -1) };
            counts.entry(key).or_insert((seg, 0_i64)).1 += sign;
        }
        let mut edges: Vec<_> = counts
            .into_values()
            .filter(|&(_, count)| match rule {
                FillRule::NonZero => count != 0,
                FillRule::EvenOdd => count % 2 != 0,
            })
            .map(|(seg, count)| DotEdge { bounds: edge_bounds(seg), seg, count })
            .collect();
        if edges.is_empty() { Self::Empty } else { Self::Edges(DotEdges::build(&mut edges)) }
    }

    fn shows(&self, at: Point, dir: Vec2, half: f64, cap: LineCap, inside: bool, rule: FillRule) -> bool {
        let edges = match self {
            Self::Invalid => return true,
            Self::Empty => return !inside,
            Self::Edges(edges) => edges,
        };
        let square = cap == LineCap::Square;
        let reach = if square { half * (dir.x.abs() + dir.y.abs()) } else { half };
        let bounds = Rect::new(at.x - reach, at.y - reach, at.x + reach, at.y + reach);
        if !bounds.is_finite() || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            return true;
        }
        if !meets_cap(edges.bounds, bounds) {
            return !inside;
        }
        let translate = Affine::translate(-at.to_vec2());
        let rotate = if square { Affine::new([dir.x, -dir.y, dir.y, dir.x, 0.0, 0.0]) } else { Affine::IDENTITY };
        // An edge through the interior of the cap can leave paint on either side. If the cap
        // meets no edge, its center classifies the entire cap. Treat unresolved crossings as visible.
        if edges.any_edge(bounds, &|seg| edge_meets_cap(rotate * (translate * seg), half, square, 0)) {
            return true;
        }
        let winding = edges.winding(at);
        let filled = match rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        };
        inside == filled
    }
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
    (len, points.map(|p| [p.x, p.y].map(|v| if v == 0.0 { 0 } else { v.to_bits() })))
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

fn edge_meets_cap(seg: PathSeg, half: f64, square: bool, depth: u8) -> bool {
    if !seg.is_finite() {
        return true;
    }
    let bounds = edge_bounds(seg);
    let nearest_axis = |lo: f64, hi: f64| lo.max(-hi).max(0.0);
    let (dx, dy) = (nearest_axis(bounds.x0, bounds.x1), nearest_axis(bounds.y0, bounds.y1));
    let norm = |x: f64, y: f64| if square { x.abs().max(y.abs()) } else { x.hypot(y) };
    if norm(dx, dy) >= half {
        return false;
    }
    if [seg.start(), seg.end()].into_iter().any(|p| norm(p.x, p.y) < half) {
        return true;
    }
    if let PathSeg::Line(line) = seg {
        if square {
            // Intersect the open intervals where the segment is inside each pair of square sides.
            let (mut start, mut end) = (0.0_f64, 1.0_f64);
            for (a, b) in [(line.p0.x, line.p1.x), (line.p0.y, line.p1.y)] {
                if a != b {
                    let delta = b - a;
                    let (u, v) = ((-half - a) / delta, (half - a) / delta);
                    if !(delta.is_finite() && u.is_finite() && v.is_finite()) {
                        return true;
                    }
                    start = start.max(u.min(v));
                    end = end.min(u.max(v));
                }
            }
            if start == end {
                // A rounded tie can hide a narrow crossing. Require exact corner contact.
                let y = if (line.p1.x > line.p0.x) == (line.p1.y > line.p0.y) { half } else { -half };
                return ![Point::new(-half, y), Point::new(half, -y)].into_iter().any(|p| exactly_collinear(p, line.p0, line.p1));
            }
            return start < end;
        }
        let axis = line.p1 - line.p0;
        let length = axis.hypot();
        if !length.is_finite() || length == 0.0 {
            return true;
        }
        let dir = axis / length;
        let from_start = -line.p0.to_vec2();
        let (along, across) = (from_start.dot(dir), from_start.cross(dir));
        return !(along.is_finite() && across.is_finite()) || (along > 0.0 && along < length && across.abs() < half);
    }
    // The control box encloses the curve. Subdivide uncertain boxes without flattening at a
    // fixed tolerance that could discard a thin overlap.
    depth == 12
        || edge_meets_cap(seg.subsegment(0.0..0.5), half, square, depth + 1)
        || edge_meets_cap(seg.subsegment(0.5..1.0), half, square, depth + 1)
}

#[derive(Clone, Copy)]
struct DotEdge {
    bounds: Rect,
    seg: PathSeg,
    count: i64,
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

    fn any_edge(&self, cap: Rect, test: &impl Fn(PathSeg) -> bool) -> bool {
        meets_cap(self.bounds, cap)
            && match &self.children {
                Some(children) => children.iter().any(|child| child.any_edge(cap, test)),
                None => self.edges.iter().any(|e| meets_cap(e.bounds, cap) && test(e.seg)),
            }
    }

    fn winding(&self, at: Point) -> i64 {
        let crosses_ray = |b: Rect| b.x0 <= at.x && b.y0 <= at.y && at.y <= b.y1;
        if !crosses_ray(self.bounds) {
            return 0;
        }
        match &self.children {
            Some(children) => children.iter().map(|child| child.winding(at)).sum(),
            None => self
                .edges
                .iter()
                .filter(|e| crosses_ray(e.bounds))
                .map(|e| {
                    let path = [PathEl::MoveTo(e.seg.start()), e.seg.as_path_el()];
                    i64::from(path.as_slice().winding(at)) * e.count
                })
                .sum(),
        }
    }
}

/// Create Gradient Mesh on an embedded image: a `rows` × `cols` mesh over the picture's rectangle
/// (placed with the image's transform), each point taking the average colour and opacity of the
/// area around it. Linked images are refused: the documentation allows embedded ones only.
fn image_mesh(d: &Document, im: &vectorcraft_doc::ImageObject, rows: u32, cols: u32) -> std::result::Result<GradientMesh, &'static str> {
    if im.link.is_some() {
        return Err("a linked image can't become a gradient mesh: embed it first");
    }
    let xf = im.xf.as_coeffs();
    if im.width == 0 || im.height == 0 || !xf.iter().all(|k| k.is_finite()) {
        return Err("the image has no usable size or position");
    }
    let samples = d.images.get(&im.key).and_then(|b| b.grid_samples(rows, cols)).ok_or("the image's pixels can't be read")?;
    let (w, h) = (im.width as f64, im.height as f64);
    let at = |u: f64, v: f64| im.xf * Point::new(u * w, v * h);
    if ![at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0)].iter().all(|p| p.x.abs() < 1e15 && p.y.abs() < 1e15) {
        return Err("the image has no usable size or position");
    }
    let cols_n = cols as usize + 1;
    let steps = |n: u32| (0..=n).map(|i| i as f64 / n as f64).collect::<Vec<_>>();
    Ok(GradientMesh::from_grid(&steps(cols), &steps(rows), &at, &|r, c, _| {
        let [pr, pg, pb, pa] = samples.get(r * cols_n + c).copied().unwrap_or([0; 4]);
        (Color::rgb8(pr, pg, pb), pa as f32 / 255.0)
    }))
}

/// Run `f` on the gradient mesh `p.id` (one undo step `label`); with `envelopes`, a mesh
/// envelope's grid too (see [`edit_grid`]).
fn with_mesh<T>(s: &mut Session, p: &Value, cmd: &str, label: &str, envelopes: bool, f: impl FnOnce(&mut GradientMesh) -> Result<T>) -> Result<T> {
    let id = object_param(p, "id", cmd)?.ok_or_else(|| bad(cmd, "missing `id`"))?;
    s.edit(label, move |d, _| edit_grid(d, id, cmd, envelopes, f))
}

/// The grid an edit of envelope `n`'s points starts from: a mesh envelope's own grid, or a warp's
/// grid ([`live::warp_grid`]), which the edit turns into a mesh envelope. `None` for other nodes.
pub(super) fn envelope_edit_grid(n: &Node, cmd: &str) -> Option<Result<GradientMesh>> {
    let NodeKind::Envelope { kind, .. } = &n.kind else { return None };
    match &**kind {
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
        return f(m);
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

/// Most mesh points one command names, over all its meshes.
const MAX_POINTS: usize = 1 << 20;

/// The mesh points `p` names: `{id, index}`, `{id, points: [index…]}` or `{items: [{id, index |
/// points}…]}`. Each mesh comes once, with its points in order and without repeats.
fn point_items(p: &Value, cmd: &str) -> Result<Vec<(NodeId, BTreeSet<usize>)>> {
    let one = |q: &Value| -> Result<(NodeId, BTreeSet<usize>)> {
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
    let items: Vec<(NodeId, BTreeSet<usize>)> = match p.get("items") {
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

/// Run `f` on each mesh point `items` names, as one undo step `label` (an index out of range
/// fails it, changing nothing); with `envelopes`, on warp and mesh envelopes' points too. When `f`
/// changes no point, nothing changes and no undo step is recorded.
fn with_points(
    s: &mut Session,
    items: &[(NodeId, BTreeSet<usize>)],
    cmd: &str,
    label: &str,
    envelopes: bool,
    mut f: impl FnMut(&mut live::MeshPoint) -> Result<()>,
) -> Result<()> {
    let doc = &s.doc()?.doc;
    let mut changes = false;
    for (id, points) in items {
        let mut m = grid_to_edit(doc, *id, cmd, envelopes)?;
        for i in points {
            let q = m.points.get_mut(*i).ok_or_else(|| bad(cmd, "index out of range"))?;
            let before = q.clone();
            f(q)?;
            changes |= *q != before;
        }
    }
    if !changes {
        return Ok(());
    }
    s.edit(label, |d, _| {
        for (id, points) in items {
            edit_grid(d, *id, cmd, envelopes, |m| {
                for i in points {
                    f(m.points.get_mut(*i).ok_or_else(|| bad(cmd, "index out of range"))?)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    })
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
    with_points(s, &items, C, "Mesh Point Color", false, |pt| {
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

pub(super) fn mesh_move_points(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.movePoints";
    let items = point_items(p, C)?;
    let (dx, dy) = (f64_req(p, "dx", C)?, f64_req(p, "dy", C)?);
    // `Session::edit` refuses a move past the canvas's coordinate range.
    with_points(s, &items, C, "Move Mesh Points", true, |pt| {
        pt.p = Point::new(pt.p.x + dx, pt.p.y + dy);
        Ok(())
    })?;
    ok()
}

pub(super) fn mesh_add_line(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.addLine";
    let q = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    crate::cmd::paint::check_keep_model(p, C)?;
    check_numbers(p, &["tolerance"], C)?;
    let tol = f64_or(p, "tolerance", 0.0).max(0.0);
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
        n.kind = node.kind;
        Ok(i)
    })?;
    Ok(json!({ "index": index }))
}

pub(super) fn mesh_delete_point(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.mesh.deletePoint";
    let index = index_param(p, "index", C)?;
    with_mesh(s, p, C, "Delete Mesh Point", true, |m| {
        if m.remove_point_lines(index) { Ok(()) } else { Err(bad(C, "only interior mesh lines can be deleted")) }
    })?;
    ok()
}

pub(super) fn mesh_expand(s: &mut Session, _: &Value) -> Result<Value> {
    let meshes = selected_of(s, is_mesh);
    let ids = s.edit("Expand Gradient Mesh", |d, sel| {
        let mut out = vec![];
        for m in &meshes {
            let Some(n) = d.node(*m).cloned() else { continue };
            let mut g = live::expanded_group(&n, None);
            fix_ids(d, &mut g);
            out.extend(replace_with(d, *m, vec![g])?);
        }
        sel.set(out.iter().copied());
        Ok(out)
    })?;
    Ok(ids_json(&ids))
}
