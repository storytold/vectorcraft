//! Picking and dragging mesh points and their handles on the canvas, shared by the Mesh tool and
//! Direct Selection: gradient meshes, mesh envelopes and warp envelopes alike, and the anchors of a
//! top object envelope's outline ([`EditPoints`]). A click on a point picks it alone
//! and focuses it: its handles show and can be dragged too. Shift-clicks add points to the picked
//! ones or take them away, and Direct Selection's marquee and its clicks on a gradient mesh's line
//! or patch pick points too ([`part_points`]). The picked points show filled; a drag of one of
//! them moves them all (`object.mesh.movePoint` for one, `object.mesh.movePoints` for several)
//! and the arrow keys nudge them. On a gradient mesh a solid fill color recolors them and the
//! Transparency panel's opacity fades them (the tool's `meshPoints` option). Delete removes the
//! mesh lines through the picked points, or the picked anchors of an outline (`edit.clear`).

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{HitOptions, drawn_transform, hits_without_own_effects};
use vectorcraft_doc::live::{GradientMesh, envelope_grid, envelope_outline, outline_anchor, outline_handles, warp_grid};
use vectorcraft_doc::{Document, EnvelopeKind, Node, NodeId, NodeKind, Selection};

use crate::drawn::on_canvas;
use crate::select::past_mark;
use crate::{Action, Mods, Overlay, ToolContext, ToolKey, in_isolation};

const FEEDBACK: [u8; 3] = [0x4f, 0x9d, 0xff];

/// The editable grid of `n`: a gradient mesh, a mesh envelope's grid or a warp envelope's
/// ([`warp_grid`], which its first edit makes a mesh envelope of); not while an envelope's contents
/// are being edited. A top object envelope has an outline instead ([`EditPoints`]).
pub fn grid_of(n: &Node) -> Option<Cow<'_, GradientMesh>> {
    match &n.kind {
        NodeKind::Mesh(m) => Some(Cow::Borrowed(m)),
        NodeKind::Envelope { kind, editing: false, .. } => match &**kind {
            EnvelopeKind::Mesh { rows, cols, points, handles } => envelope_grid(*rows, *cols, points, handles).map(Cow::Owned),
            EnvelopeKind::Warp { .. } => warp_grid(n).map(Cow::Owned),
            EnvelopeKind::TopObject { .. } => None,
        },
        _ => None,
    }
}

/// The editable grid of object `id` ([`grid_of`]) where the canvas draws it.
pub(crate) fn drawn_grid(doc: &Document, id: NodeId) -> Option<Cow<'_, GradientMesh>> {
    let n = doc.node(id).filter(|n| may_have_grid(n))?;
    #[cfg(test)]
    crate::drawn::OBJECT_READS.with(|n| n.set(n.get() + 1));
    grid_drawn_by(n, drawn_transform(doc, id))
}

/// The editable grid of `n` ([`grid_of`]) taken by `m` from where it is stored to where it is drawn.
pub(crate) fn grid_drawn_by(n: &Node, m: Affine) -> Option<Cow<'_, GradientMesh>> {
    let mut grid = grid_of(n)?;
    if m != Affine::IDENTITY {
        grid.to_mut().transform(m);
    }
    Some(grid)
}

/// The `{id, index}` entries of a `meshPoints` option ([`MeshEdit::options`]); malformed entries
/// are left out.
pub fn points_of(value: &Value) -> Vec<(NodeId, usize)> {
    let Some(v) = value.as_array() else { return vec![] };
    v.iter().filter_map(|p| Some((NodeId(p.get("id")?.as_u64()?), usize::try_from(p.get("index")?.as_u64()?).ok()?))).collect()
}

/// Can `n` have an editable grid ([`grid_of`])? Its kind alone answers, without building the grid.
pub fn may_have_grid(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Mesh(_) => true,
        NodeKind::Envelope { kind, editing: false, .. } => matches!(**kind, EnvelopeKind::Mesh { .. } | EnvelopeKind::Warp { .. }),
        _ => false,
    }
}

/// The points of a node that [`MeshEdit`] picks and drags by number: those of its grid
/// ([`grid_of`]), or the anchors of a top object envelope's outline
/// ([`vectorcraft_doc::live::outline_anchor`]).
pub enum EditPoints<'a> {
    /// The points of a gradient mesh or an envelope's grid.
    Grid(Cow<'a, GradientMesh>),
    /// The anchors of a top object envelope's outline.
    Outline(Cow<'a, PathData>),
}

/// What the numbers of a node's [`EditPoints`] depend on: two versions of the node with other layouts number
/// other points ([`EditPoints::keeps_numbers`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointLayout {
    /// A grid's rows and columns of patches.
    Grid(u32, u32),
    /// The anchors in each subpath of an outline.
    Outline(Vec<usize>),
}

impl<'a> EditPoints<'a> {
    /// The points of `n`; none while an envelope's contents are edited.
    pub fn of(n: &'a Node) -> Option<Self> {
        grid_of(n).map(Self::Grid).or_else(|| envelope_outline(n).map(Cow::Borrowed).map(Self::Outline))
    }

    /// The points of object `id` of `doc` ([`Self::of`]) where the canvas draws them.
    pub(crate) fn drawn(doc: &'a Document, id: NodeId) -> Option<Self> {
        let n = doc.node(id).filter(|n| Self::may_be_on(n))?;
        Self::drawn_by(n, drawn_transform(doc, id))
    }

    /// The points of `n` ([`Self::of`]) taken by `m` from where they are stored to where they are drawn.
    pub(crate) fn drawn_by(n: &'a Node, m: Affine) -> Option<Self> {
        let mut points = Self::of(n)?;
        if m != Affine::IDENTITY {
            match &mut points {
                Self::Grid(g) => g.to_mut().transform(m),
                Self::Outline(path) => path.to_mut().transform(m),
            }
        }
        Some(points)
    }

    /// Can `n` have points to edit ([`Self::of`])? Its kind alone answers.
    pub fn may_be_on(n: &Node) -> bool {
        may_have_grid(n) || envelope_outline(n).is_some()
    }

    /// How many points there are.
    pub fn count(&self) -> usize {
        match self {
            Self::Grid(g) => g.points.len(),
            Self::Outline(path) => path.anchor_count(),
        }
    }

    /// Where point `index` is, and its handles as offsets from it.
    pub fn get(&self, index: usize) -> Option<(Point, [Vec2; 4])> {
        match self {
            Self::Grid(g) => g.points.get(index).map(|q| (q.p, q.handles)),
            Self::Outline(path) => {
                let (si, ai) = outline_anchor(path, index)?;
                let sp = path.subpaths.get(si)?;
                sp.anchors.get(ai).map(|a| (a.p, outline_handles(sp, ai)))
            }
        }
    }

    /// Every point, in the order of their numbers.
    fn each(&self) -> impl Iterator<Item = Point> + '_ {
        let (grid, outline) = match self {
            Self::Grid(g) => (g.points.as_slice(), &[][..]),
            Self::Outline(path) => (&[][..], path.subpaths.as_slice()),
        };
        grid.iter().map(|q| q.p).chain(outline.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)))
    }

    /// The numbers of the points `keep` accepts.
    pub fn filter(&self, mut keep: impl FnMut(Point) -> bool) -> Vec<usize> {
        self.each().enumerate().filter(|(_, q)| keep(*q)).map(|(i, _)| i).collect()
    }

    /// The point nearest `p` within `tol`.
    fn near(&self, p: Point, tol: f64) -> Option<usize> {
        let near = self.each().enumerate().map(|(i, q)| (i, q.distance(p))).filter(|(_, d)| *d <= tol);
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
    }

    /// The layout the points' numbers depend on.
    pub fn layout(&self) -> PointLayout {
        match self {
            Self::Grid(g) => PointLayout::Grid(g.rows, g.cols),
            Self::Outline(path) => PointLayout::Outline(path.subpaths.iter().map(|sp| sp.anchors.len()).collect()),
        }
    }

    /// Whether the numbers of these points still name the same ones in `now`, another version of the object: the
    /// layouts are equal, and while the first and the last point stay, no line of a grid has the place of another one
    /// (`line_renumbered`) and no anchor of an outline is found under the number of another one, as when a line or an
    /// anchor was removed and another added. An object moved, turned or reflected keeps its numbers, and so do points
    /// moved together by one distance, or that traded places, inside it. Positions alone can't tell a line removed and
    /// added from the same lines moved to those places one by one.
    pub fn keeps_numbers(&self, now: &EditPoints<'_>) -> bool {
        if self.layout() != now.layout() {
            return false;
        }
        let points: Vec<(Point, Point)> = self.each().zip(now.each()).collect();
        let stays = |ends: Option<&(Point, Point)>| ends.is_none_or(|(then, now)| then == now);
        if !stays(points.first()) || !stays(points.last()) {
            return true;
        }
        let place = |p: Point| (p.x.to_bits(), p.y.to_bits());
        let moved: Vec<_> = points.iter().filter(|(then, now)| then != now).collect();
        let Some((from, to)) = moved.first() else { return true };
        let by = *to - *from;
        if moved.iter().all(|(then, now)| (*now - *then - by).hypot() < 1e-6) {
            return true;
        }
        if let (Self::Grid(was), EditPoints::Grid(is)) = (self, now) {
            return !line_renumbered(was, is);
        }
        let left: HashSet<_> = moved.iter().map(|(then, _)| place(*then)).collect();
        let taken: HashSet<_> = moved.iter().map(|(_, now)| place(*now)).collect();
        left == taken || left.is_disjoint(&taken)
    }
}

/// Whether a row or column line of the grid `was` has another number in `now`, a grid with as many: both its ends
/// are the ends of that line. The ends are on the grid's border, so they stay when lines across it are removed or
/// added, and a point moved alone takes only one end along. Lines found in another order were moved: removing and
/// adding lines keeps the order of the others.
fn line_renumbered(was: &GradientMesh, now: &GradientMesh) -> bool {
    if !was.is_valid() || !now.is_valid() {
        return false;
    }
    let (rows, cols) = (was.rows as usize, was.cols as usize);
    // The last line's number, the step from one line to the next, and the one from a line's first point to its last.
    [(rows, cols + 1, cols), (cols, 1, rows * (cols + 1))].into_iter().any(|(last, step, across)| {
        let ends = |grid: &GradientMesh, line: usize| {
            let (a, b) = (grid.points[line * step].p, grid.points[line * step + across].p);
            [a.x, a.y, b.x, b.y].map(f64::to_bits)
        };
        let numbers: HashMap<_, usize> = (0..=last).map(|line| (ends(now, line), line)).collect();
        // A line that stays has its own number, also where another one has the same ends.
        let number = |line: usize| if ends(was, line) == ends(now, line) { Some(line) } else { numbers.get(&ends(was, line)).copied() };
        let found: Vec<(usize, usize)> = (0..=last).filter_map(|line| Some((line, number(line)?))).collect();
        found.iter().any(|(before, after)| before != after) && found.is_sorted_by_key(|(_, after)| *after)
    })
}

/// The points of gradient mesh `m` a Direct Selection click at `p` picks: the point within
/// `point_tol`, else the two ends of the mesh line within `line_tol`, else the four points around
/// the patch under `p`.
pub fn part_points(m: &GradientMesh, p: Point, point_tol: f64, line_tol: f64) -> Option<Vec<usize>> {
    if let Some(i) = m.point_near(p, point_tol) {
        return Some(vec![i]);
    }
    // `lines` lists the rows' edges, then the columns' (and nothing for a malformed mesh).
    let (rows, cols) = (m.rows.max(1) as usize, m.cols.max(1) as usize);
    if let Some((si, ..)) = m.lines().nearest(p).filter(|n| n.4 <= line_tol) {
        let across = (rows + 1) * cols;
        return Some(if si < across {
            let (r, c) = (si / cols, si % cols);
            vec![m.idx(r, c), m.idx(r, c + 1)]
        } else {
            let (c, r) = ((si - across) / rows, (si - across) % rows);
            vec![m.idx(r, c), m.idx(r + 1, c)]
        });
    }
    let (r, c, ..) = m.locate(p)?;
    Some(vec![m.idx(r, c), m.idx(r, c + 1), m.idx(r + 1, c), m.idx(r + 1, c + 1)])
}

/// The points of gradient mesh `id` of `doc` that a color dropped at `p`, or an Eyedropper click
/// there, recolors: the point within `point_tol`, else the four points around the patch under `p`. A
/// mesh that a blend moves as its key is taken where the blend draws it ([`drawn_transform`]). `None`
/// for objects other than gradient meshes.
pub fn color_points(doc: &Document, id: NodeId, p: Point, point_tol: f64) -> Option<Vec<usize>> {
    let NodeKind::Mesh(m) = &doc.node(id)?.kind else { return None };
    let p = drawn_transform(doc, id).inverse() * p;
    if let Some(i) = m.point_near(p, point_tol) {
        return Some(vec![i]);
    }
    let (r, c, ..) = m.locate(p)?;
    Some(vec![m.idx(r, c), m.idx(r, c + 1), m.idx(r + 1, c), m.idx(r + 1, c + 1)])
}

/// The frontmost of the selected objects that `counts` holds for whose own place a click at `p` lands
/// on, when geometry effects of its own draw it away from there ([`hits_without_own_effects`]): the
/// place where the grid of a gradient mesh or an envelope is shown and edited. In isolation mode
/// (`opt.scope`) only the isolated object and what it holds count. `None` when `hit`, the object drawn
/// under `p`, is that object or lies in front of it.
pub fn moved_grid_at(
    doc: &Document,
    selection: &Selection,
    p: Point,
    opt: HitOptions,
    hit: Option<NodeId>,
    counts: fn(&Node) -> bool,
) -> Option<NodeId> {
    let editable = doc.editable();
    let takes = |id: &NodeId| {
        doc.node(*id).is_some_and(counts)
            && editable(*id)
            && in_isolation(doc, opt.scope, *id)
            && hits_without_own_effects(doc, *id, p, opt) == Some(true)
    };
    let found: Vec<NodeId> = selection.objects.iter().copied().filter(takes).collect();
    if found.is_empty() {
        return None;
    }
    doc.paint_order(found.into_iter().chain(hit)).last().copied().filter(|id| hit != Some(*id))
}

/// Is `n` a gradient mesh?
pub fn is_gradient_mesh(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Mesh(_))
}

/// What a press on a mesh grabs: the mesh, the point and (on the focused point) a handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshGrab {
    pub id: NodeId,
    pub index: usize,
    pub handle: Option<usize>,
}

/// Mesh points, each mesh with its points.
type MeshPoints = Vec<(NodeId, Vec<usize>)>;

/// A snapshot of the tool's picked mesh points, ordered by mesh and point index.
pub type MeshPointSelection = Arc<BTreeSet<(NodeId, usize)>>;

/// An in-progress mesh point or handle drag.
struct ActiveDrag {
    grab: MeshGrab,
    /// Where the press was.
    start: Point,
    /// Where the grabbed point or handle was when the drag began (where the press was, on a mesh
    /// line or patch).
    origin: Point,
    /// How far `grab` lies from where the press found it ([`MeshEdit::on_resized`]): a drag of it alone keeps that
    /// offset.
    offset: Vec2,
    /// The current drag position (preview target); set on the first `drag_to`.
    at: Option<Point>,
    moved: bool,
    /// The pointer went as far from the press as a drag has to go: it is no click, wherever it ends.
    dragged: bool,
    /// The picked points, when the drag moves several of them by its offset; empty when it moves
    /// `grab` alone to the pointer.
    many: MeshPoints,
    /// A handle of a top object envelope's outline is dragged: Alt frees it from the other one.
    outline_handle: bool,
}

impl ActiveDrag {
    fn is_click(&self, select_group_objects: bool) -> bool {
        if select_group_objects { !self.moved } else { !self.dragged }
    }
}

/// The params of `object.mesh.movePoints` moving `items` by `d` on the canvas.
fn move_params(cx: &ToolContext, items: &[(NodeId, Vec<usize>)], d: Vec2) -> Value {
    let params = match items {
        [(id, points)] => json!({"id": id.0, "points": points, "dx": d.x, "dy": d.y}),
        _ => {
            let items: Vec<Value> = items.iter().map(|(id, v)| json!({"id": id.0, "points": v})).collect();
            json!({"items": items, "dx": d.x, "dy": d.y})
        }
    };
    on_canvas(cx, items.iter().map(|(id, _)| *id), params)
}

/// How the points were picked, which decides whether the rest of the selection moves with them.
#[derive(Clone, Copy, Default, PartialEq)]
enum PickedWith {
    /// By a press without Shift: they move without the rest of the selection.
    Alone,
    /// By clicks of another tool or by Shift-clicks: direct-selected path anchors move with them, and objects
    /// selected whole move only with those anchors.
    #[default]
    Anchors,
    /// Together with the selection (by a marquee or a Lasso loop): everything selected moves with them.
    Selection,
}

/// The picked points [`MeshEdit::let_go`] gave up, for [`MeshEdit::take_back`] and [`MeshEdit::pick_again`].
#[derive(Clone)]
pub(crate) struct LetGo {
    focus: Option<(NodeId, usize)>,
    picked: MeshPointSelection,
    picked_with: PickedWith,
}

impl LetGo {
    /// Are any points of an object in `ids` among them?
    pub(crate) fn picks_any(&self, ids: &[NodeId]) -> bool {
        self.picked.iter().any(|(id, _)| ids.contains(id))
    }

    /// Are all the points `points` of mesh `id` among them?
    pub(crate) fn picks_all(&self, id: NodeId, points: &[usize]) -> bool {
        points.iter().all(|i| self.picked.contains(&(id, *i)))
    }
}

/// Mesh point picks and point and handle drags on meshes.
#[derive(Default)]
pub struct MeshEdit {
    /// The point last clicked: its handles show and can be dragged.
    focus: Option<(NodeId, usize)>,
    /// The focused point dropped by a change to the picks.
    lost_focus: Option<(NodeId, usize)>,
    /// The picked points (the focused one among them).
    picked: MeshPointSelection,
    picked_with: PickedWith,
    drag: Option<ActiveDrag>,
    /// Pressed without Shift on points already picked among others: a click (no drag) picks
    /// these alone, as a drag moves every picked point.
    click: Option<(NodeId, Vec<usize>)>,
    /// A pending click dropped by a change to the picks.
    lost_click: Option<(NodeId, Vec<usize>)>,
    select_group_objects: bool,
}

impl MeshEdit {
    pub(super) fn for_mesh_tool() -> Self {
        Self { select_group_objects: true, ..Self::default() }
    }

    /// Can a single-point slide start without silently dropping other picked points?
    pub fn alone_for_slide(&self, id: NodeId, index: usize) -> bool {
        self.picked.iter().all(|p| *p == (id, index))
    }

    /// The handle of the focused point, else the mesh point, under `p` among the meshes `ids`
    /// (editable ones, in order).
    pub fn hit(&self, cx: &ToolContext, ids: &[NodeId], p: Point) -> Option<MeshGrab> {
        self.hit_shown(cx, ids, p, &|_| true)
    }

    /// [`Self::hit`] among the meshes that `shown` accepts, which is asked only for those with a handle or
    /// point under `p`.
    pub(crate) fn hit_shown(&self, cx: &ToolContext, ids: &[NodeId], p: Point, shown: &dyn Fn(NodeId) -> bool) -> Option<MeshGrab> {
        let tol = cx.tol(5.0);
        if let Some((id, index)) = self.focus
            && ids.contains(&id)
            && let Some(points) = EditPoints::drawn(cx.doc, id)
            && let Some((q, handles)) = points.get(index)
            && let Some(h) = handles.iter().position(|h| h.hypot() > 1e-6 && (q + *h).distance(p) <= tol)
            && shown(id)
        {
            return Some(MeshGrab { id, index, handle: Some(h) });
        }
        let editable = cx.doc.editable();
        ids.iter().filter(|id| editable(**id)).find_map(|id| {
            let index = EditPoints::drawn(cx.doc, *id)?.near(p, tol)?;
            shown(*id).then_some(MeshGrab { id: *id, index, handle: None })
        })
    }

    /// The picked points that still apply: of editable meshes `shown` accepts, in range.
    fn live(&self, cx: &ToolContext, shown: &dyn Fn(NodeId) -> bool) -> MeshPoints {
        let editable = cx.doc.editable();
        let mut out = MeshPoints::new();
        let mut current_id = None;
        let mut len = 0;
        for &(id, i) in self.picked.iter() {
            if current_id != Some(id) {
                len = if shown(id) && editable(id) { cx.doc.node(id).and_then(EditPoints::of).map_or(0, |q| q.count()) } else { 0 };
                current_id = Some(id);
            }
            if i >= len {
                continue;
            }
            if let Some((last, indices)) = out.last_mut()
                && *last == id
            {
                indices.push(i);
            } else {
                out.push((id, vec![i]));
            }
        }
        out
    }

    /// A press at `p` on `grab`, among the meshes `ids`: a handle drag, or a point picked as
    /// [`Self::press_points`] picks it.
    pub fn press(&mut self, cx: &ToolContext, ids: &[NodeId], grab: MeshGrab, p: Point, shift: bool) -> Vec<Action> {
        let Some(h) = grab.handle else { return self.press_points(cx, ids, grab.id, &[grab.index], p, shift) };
        let Some(points) = EditPoints::drawn(cx.doc, grab.id) else { return vec![] };
        let Some((q, handles)) = points.get(grab.index) else { return vec![] };
        let Some(offset) = handles.get(h).filter(|h| h.hypot() > 1e-6) else { return vec![] };
        let origin = q + *offset;
        let outline_handle = matches!(points, EditPoints::Outline(_));
        self.start(ActiveDrag { grab, start: p, origin, offset: Vec2::ZERO, at: None, moved: false, dragged: false, many: vec![], outline_handle })
    }

    /// Carries the drag a press began to the mesh as it is `now`, when the press also resized it
    /// ([`crate::Tool::press_shown`]). Several points move by the pointer's travel, so theirs stays as it is.
    pub fn on_resized(&mut self, now: &ToolContext) {
        let Some(d) = self.drag.as_mut().filter(|d| d.many.is_empty()) else { return };
        let Some((q, handles)) = EditPoints::drawn(now.doc, d.grab.id).and_then(|points| points.get(d.grab.index)) else { return };
        let at = match d.grab.handle {
            Some(h) => handles.get(h).map(|h| q + *h),
            None => Some(q),
        };
        if let Some(at) = at {
            (d.offset, d.origin) = (at - d.origin, at);
        }
    }

    /// A press at `p` on the points `points` of mesh `id` (one point, a mesh line's ends or a
    /// patch's corners), among the meshes `ids`. Shift takes them away from the picked points when
    /// all of them are picked (no drag), else adds them; without it they are picked alone unless
    /// all of them already are. A drag then moves every picked point.
    pub fn press_points(&mut self, cx: &ToolContext, ids: &[NodeId], id: NodeId, points: &[usize], p: Point, shift: bool) -> Vec<Action> {
        self.lost_focus = None;
        self.lost_click = None;
        let keys: Vec<(NodeId, usize)> = points.iter().map(|i| (id, *i)).collect();
        let all = keys.iter().all(|k| self.picked.contains(k));
        self.click = None;
        if !shift && !all {
            self.picked_with = PickedWith::Alone;
        } else if self.picked.is_empty() || (shift && self.picked_with == PickedWith::Alone) {
            self.picked_with = PickedWith::Anchors;
        }
        if shift && all {
            let picked = Arc::make_mut(&mut self.picked);
            for k in &keys {
                picked.remove(k);
            }
            self.focus = self.focus.filter(|f| !keys.contains(f));
            return vec![];
        }
        if !shift && !all {
            self.picked = Arc::new(keys.iter().copied().collect());
        } else if !all {
            Arc::make_mut(&mut self.picked).extend(keys.iter().copied());
        }
        self.focus = keys.first().copied().filter(|_| keys.len() == 1);
        let many = self.live(cx, &|m| m == id || ids.contains(&m));
        let count: usize = many.iter().map(|(_, v)| v.len()).sum();
        if count == 0 {
            return vec![];
        }
        if !shift && all && count > keys.len() {
            self.click = Some((id, points.to_vec()));
        }
        let grab = MeshGrab { id, index: points.first().copied().unwrap_or_default(), handle: None };
        // The Mesh tool moves groups across objects by the pointer's offset, as do line and patch drags.
        let origin = match points {
            [i] if !self.select_group_objects || many.len() <= 1 => EditPoints::drawn(cx.doc, id).and_then(|q| q.get(*i)).map_or(p, |(q, _)| q),
            _ => p,
        };
        let many = if count == 1 && keys.len() == 1 { vec![] } else { many };
        self.start(ActiveDrag { grab, start: p, origin, offset: Vec2::ZERO, at: None, moved: false, dragged: false, many, outline_handle: false })
    }

    fn start(&mut self, d: ActiveDrag) -> Vec<Action> {
        let label = if d.many.is_empty() { "Move Mesh Point" } else { "Move Mesh Points" };
        self.drag = Some(d);
        vec![Action::Begin(label.into())]
    }

    /// The preview of a drag to `p` (`None` when nothing is being dragged). With `alt`, a handle of
    /// an outline's smooth anchor moves without turning the other one.
    pub fn drag_to(&mut self, cx: &ToolContext, p: Point, alt: bool) -> Option<Vec<Action>> {
        let d = self.drag.as_mut()?;
        d.dragged |= p.distance(d.start) >= cx.tol(3.0);
        // While it may still be a click that picks fewer points, nothing moves.
        let select_group_objects = self.select_group_objects && d.many.len() > 1;
        if self.click.is_some() && !select_group_objects && !d.dragged {
            return Some(vec![]);
        }
        d.at = Some(p);
        d.moved |= p != d.start;
        if !d.many.is_empty() {
            return Some(vec![Action::Preview("object.mesh.movePoints".into(), move_params(cx, &d.many, p - d.origin))]);
        }
        let (g, p) = (d.grab, p + d.offset);
        let mut params = json!({"id": g.id.0, "index": g.index, "x": p.x, "y": p.y});
        if let Some(h) = g.handle {
            params["handle"] = json!(h);
        }
        if alt && d.outline_handle {
            params["independent"] = json!(true);
        }
        Some(vec![Action::Preview("object.mesh.movePoint".into(), on_canvas(cx, [g.id], params))])
    }

    /// End a drag (`None` when nothing was being dragged). A click on one of several picked
    /// points picks it alone.
    pub fn release(&mut self) -> Option<Vec<Action>> {
        self.lost_click = None;
        let d = self.drag.take()?;
        let select_group_objects = self.select_group_objects && d.many.len() > 1;
        if let Some((id, points)) = self.click.take()
            && d.is_click(select_group_objects)
        {
            if select_group_objects {
                return Some(vec![Action::CommitMeshClick { id, points }]);
            }
            self.pick_alone(id, points);
        }
        Some(vec![Action::Commit])
    }

    fn pick_alone(&mut self, id: NodeId, points: Vec<usize>) {
        self.picked = Arc::new(points.into_iter().map(|i| (id, i)).collect());
        self.picked_with = PickedWith::Alone;
    }

    /// A press on `grab`, a picked point that moves with the rest of the selection: where the point is, for a
    /// drag of the selection by it. A click ([`Self::end_press_with_selection`]) picks it alone. `None` for a
    /// handle, a point not picked, and picks that move without the selection.
    pub(crate) fn press_with_selection(&mut self, cx: &ToolContext, grab: MeshGrab) -> Option<Point> {
        let key = (grab.id, grab.index);
        if grab.handle.is_some() || !self.picked.contains(&key) || !self.takes_selection_along(cx) {
            return None;
        }
        let (at, _) = EditPoints::drawn(cx.doc, grab.id)?.get(grab.index)?;
        (self.lost_focus, self.lost_click) = (None, None);
        self.focus = Some(key);
        self.click = Some((grab.id, vec![grab.index]));
        Some(at)
    }

    /// [`Self::press_with_selection`] for a press on a mesh line or patch between the picked points `points` of mesh
    /// `id`: does it move the rest of the selection? A click picks those points alone.
    pub(crate) fn press_part_with_selection(&mut self, cx: &ToolContext, id: NodeId, points: &[usize]) -> bool {
        if !points.iter().all(|i| self.picked.contains(&(id, *i))) || !self.takes_selection_along(cx) {
            return false;
        }
        (self.focus, self.lost_focus, self.lost_click) = (None, None, None);
        self.click = Some((id, points.to_vec()));
        true
    }

    /// Where the picked point that [`Self::press_with_selection`] took is in the art of `cx`, until that press ends.
    pub(crate) fn pressed_with_selection(&self, cx: &ToolContext) -> Option<Point> {
        let (id, points) = self.click.as_ref()?;
        EditPoints::drawn(cx.doc, *id)?.get(*points.first()?).map(|(at, _)| at)
    }

    /// Were the points unpicked ([`Self::keep`]) that a press which moves the selection took? Forgets that press.
    pub(crate) fn lost_press_with_selection(&mut self) -> bool {
        self.drag.is_none() && self.lost_click.take().is_some()
    }

    /// The end of a press on a picked point that [`Self::press_with_selection`] took; a click (no drag, not
    /// `dragged`) picks the point alone. Was there such a press?
    pub(crate) fn end_press_with_selection(&mut self, dragged: bool) -> bool {
        self.lost_click = None;
        let Some((id, points)) = self.click.take() else { return false };
        if !dragged {
            self.pick_alone(id, points);
        }
        true
    }

    /// Does a drag of a picked point, or an arrow key, move what else is selected too?
    pub(crate) fn takes_selection_along(&self, cx: &ToolContext) -> bool {
        if self.picked.is_empty() {
            return false;
        }
        let anchors = !cx.selection.anchors.is_empty();
        match self.picked_with {
            PickedWith::Alone => false,
            PickedWith::Anchors => anchors,
            PickedWith::Selection => anchors || !cx.selection.guides.is_empty() || cx.selection.objects.iter().any(|id| !self.picks(*id)),
        }
    }

    /// Do the picked points move, instead of their whole meshes, in a drag that moves the selection? The meshes
    /// move whole when only whole objects are selected and the points were not picked together with them.
    fn move_with_selection(&self, cx: &ToolContext) -> bool {
        self.picked_with == PickedWith::Selection || !cx.selection.anchors.is_empty()
    }

    /// The picked points that a drag of the selection moves instead of their whole meshes, as the `meshPoints`
    /// of `path.moveAnchors`.
    pub(crate) fn moving_with_selection(&self, cx: &ToolContext) -> Vec<Value> {
        if self.picked.is_empty() || !self.move_with_selection(cx) {
            return vec![];
        }
        let points = self.live(cx, &|id| cx.selection.contains(id));
        points.into_iter().map(|(id, points)| json!({"id": id.0, "points": points})).collect()
    }

    /// The meshes with picked points.
    pub(crate) fn picked_meshes(&self) -> impl Iterator<Item = NodeId> + '_ {
        let mut last = None;
        self.picked.iter().map(|(id, _)| *id).filter(move |id| last.replace(*id) != Some(*id))
    }

    /// [`Self::unfocus`] for a press that may turn out to move the selection, which gives the points back
    /// ([`Self::take_back`]).
    pub(crate) fn let_go(&mut self) -> LetGo {
        let held = LetGo { focus: self.focus, picked: self.picked.clone(), picked_with: self.picked_with };
        self.unfocus();
        held
    }

    /// Pick the points of `held` again, as they were picked, for a press on a mesh line or patch between them.
    pub(crate) fn pick_again(&mut self, held: LetGo) {
        (self.picked, self.picked_with) = (held.picked, held.picked_with);
    }

    /// Pick the points of `held` again after a press that moves the selection. They stay let go when their meshes
    /// move whole ([`Self::move_with_selection`]).
    pub(crate) fn take_back(&mut self, cx: &ToolContext, held: LetGo) {
        if held.picked.is_empty() {
            return;
        }
        (self.focus, self.picked, self.picked_with) = (held.focus, held.picked, held.picked_with);
        if !self.move_with_selection(cx) {
            self.unfocus();
        }
    }

    /// A Shift-press outside the meshes, or a Shift marquee or Lasso loop, added to the selection, and the points
    /// picked before belong to it.
    pub(crate) fn join_selection(&mut self) {
        if !self.picked.is_empty() {
            self.picked_with = PickedWith::Selection;
        }
    }

    /// Were the points picked together with the selection ([`crate::Tool::mesh_points_join_selection`])?
    pub(crate) fn joins_selection(&self) -> bool {
        self.picked_with == PickedWith::Selection
    }

    /// Take over from another tool whether the points were picked together with the selection, also while a
    /// preview leaves none picked: canceling it picks them again ([`Self::keep`]).
    pub(crate) fn set_joins_selection(&mut self, join: bool) {
        if join {
            self.picked_with = PickedWith::Selection;
        } else if self.joins_selection() {
            self.picked_with = PickedWith::default();
        }
    }

    /// Cancel a drag: the point or handle goes back (`None` when nothing was being dragged).
    pub fn cancel(&mut self) -> Option<Vec<Action>> {
        self.click = None;
        self.lost_click = None;
        self.drag.take().map(|_| vec![Action::Cancel])
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The meshes whose points the drag under way names by index, from its press on.
    pub fn dragged_meshes(&self) -> Vec<NodeId> {
        let Some(d) = &self.drag else { return vec![] };
        std::iter::once(d.grab.id).chain(d.many.iter().map(|(id, _)| *id).filter(|id| *id != d.grab.id)).collect()
    }

    /// Forget the focused and the picked points.
    pub fn unfocus(&mut self) {
        (self.focus, self.lost_focus, self.click, self.lost_click) = (None, None, None, None);
        (self.picked, self.picked_with) = (Arc::default(), PickedWith::default());
    }

    /// A marquee's picks: the points `inside` it are picked (with `toggle`, those picked are
    /// taken away and the others added). Returns each mesh with points inside and whether any of
    /// its points are picked now. With `toggle`, one that only takes points away leaves the others
    /// picked as they were.
    pub fn marquee(&mut self, inside: &[(NodeId, usize)], toggle: bool) -> Vec<(NodeId, bool)> {
        self.lost_focus = None;
        self.lost_click = None;
        if !toggle || inside.iter().any(|k| !self.picked.contains(k)) {
            self.picked_with = PickedWith::Selection;
        }
        if !toggle {
            self.picked = Arc::new(inside.iter().copied().collect());
        } else if !inside.is_empty() {
            let picked = Arc::make_mut(&mut self.picked);
            for k in inside {
                if !picked.remove(k) {
                    picked.insert(*k);
                }
            }
        }
        self.focus = self.picked.first().copied().filter(|_| self.picked.len() == 1);
        self.selection_results(inside)
    }

    /// A Lasso's picks: the points `inside` it are picked alone, or added to the picked points
    /// (`add`), or taken away from them (`sub`). Returns each mesh with points inside and whether
    /// any of its points are picked now.
    pub fn lasso(&mut self, inside: &[(NodeId, usize)], add: bool, sub: bool) -> Vec<(NodeId, bool)> {
        self.lost_focus = None;
        self.lost_click = None;
        if !add && !sub {
            return self.marquee(inside, false);
        }
        if !inside.is_empty() {
            let picked = Arc::make_mut(&mut self.picked);
            if sub {
                for k in inside {
                    picked.remove(k);
                }
            } else {
                picked.extend(inside.iter().copied());
            }
        }
        self.click = None;
        self.focus = self.focus.filter(|f| self.picked.contains(f));
        self.selection_results(inside)
    }

    /// Report each contiguous run of the same mesh in the input order.
    fn selection_results(&self, inside: &[(NodeId, usize)]) -> Vec<(NodeId, bool)> {
        inside
            .chunk_by(|a, b| a.0 == b.0)
            .map(|run| {
                let id = run[0].0;
                (id, self.picks(id))
            })
            .collect()
    }

    /// Are any points of mesh `id` picked?
    pub fn picks(&self, id: NodeId) -> bool {
        self.picked.range((id, 0)..=(id, usize::MAX)).next().is_some()
    }

    /// Borrow the current point selection so readers can keep a snapshot without copying points.
    pub(crate) fn selection(&self) -> &MeshPointSelection {
        &self.picked
    }

    /// An arrow key's nudge of the picked points of the meshes `shown` accepts
    /// (`object.mesh.movePoints`); `None` during a drag, for other keys or without picked points.
    pub fn nudge(&self, cx: &ToolContext, key: ToolKey, mods: Mods, shown: &dyn Fn(NodeId) -> bool) -> Option<Vec<Action>> {
        if self.drag.is_some() {
            return None;
        }
        let d = cx.arrow_nudge(key, mods)?;
        let live = self.live(cx, shown);
        (!live.is_empty()).then(|| vec![Action::Exec("object.mesh.movePoints".into(), move_params(cx, &live, d))])
    }

    /// `{meshPoints: [{id, index}…]}`: the picked points, which a solid fill colour recolours
    /// (`paint.setFill`) and the Transparency panel's opacity fades (`transparency.set`) on a
    /// gradient mesh.
    pub fn options(&self) -> Value {
        json!({"meshPoints": self.picked.iter().map(|(id, index)| json!({"id": id.0, "index": index})).collect::<Vec<_>>()})
    }

    /// Pick the points a `meshPoints` option lists (see [`points_of`]), with none focused: the
    /// points the tool chosen before (another mesh-point tool or the Eyedropper) held.
    pub fn set_options(&mut self, value: &Value) {
        if self.drag.is_some() {
            return;
        }
        self.picked = Arc::new(points_of(value).into_iter().collect());
        self.picked_with = PickedWith::default();
        (self.focus, self.lost_focus, self.click, self.lost_click) = (None, None, None, None);
    }

    /// Replace the picked points with `picked`, during a drag too. Whether they move with the selection stays as it
    /// was ([`Self::set_joins_selection`]). The focused point and a click that waits
    /// for its release stay when their points are among them. A dropped focus comes back when
    /// the picks grow to include it again and no other point is focused, and a dropped click comes
    /// back during the same drag when its points come back.
    pub fn keep(&mut self, picked: MeshPointSelection) {
        if self.focus.is_some_and(|point| !picked.contains(&point)) {
            self.lost_focus = self.focus.take();
        }
        if picked.len() > self.picked.len() && self.focus.is_none() && self.lost_focus.is_some_and(|point| picked.contains(&point)) {
            self.focus = self.lost_focus.take();
        }
        let contains_click = |(id, points): &(NodeId, Vec<usize>)| points.iter().all(|i| picked.contains(&(*id, *i)));
        if self.click.as_ref().is_some_and(|click| !contains_click(click)) {
            self.lost_click = self.click.take();
        }
        if self.drag.is_some() && self.click.is_none() && self.lost_click.as_ref().is_some_and(contains_click) {
            self.click = self.lost_click.take();
        }
        self.picked = picked;
    }

    /// The picked points of the meshes `shown` accepts, filled, and the focused point's handles
    /// (lines and ends).
    pub fn overlays(&self, cx: &ToolContext, shown: &dyn Fn(NodeId) -> bool) -> Vec<Overlay> {
        let mut out = vec![];
        for (id, points) in self.live(cx, shown) {
            let Some(at) = EditPoints::drawn(cx.doc, id) else { continue };
            let mut anchors = at.each();
            let mut next = 0;
            for i in points {
                let Some(p) = anchors.nth(i - next) else { break };
                out.push(Overlay::Anchor { p, color: FEEDBACK, filled: true, size: 5.0 });
                next = i + 1;
            }
        }
        if let Some((id, index)) = self.focus.filter(|(id, _)| shown(*id))
            && let Some((q, handles)) = EditPoints::drawn(cx.doc, id).and_then(|at| at.get(index))
        {
            for h in handles.iter().filter(|h| h.hypot() > 1e-6) {
                out.push(Overlay::Line { a: q, b: q + *h, color: FEEDBACK, dashed: false });
                out.push(Overlay::Handle { p: q + *h, color: FEEDBACK });
            }
        }
        if cx.measurement_labels
            && let Some(d) = &self.drag
            && let Some(at) = d.at
        {
            let delta = at + d.offset - d.origin;
            out.push(Overlay::Measure { p: past_mark(cx, at), text: cx.offset_label(delta.x, delta.y) });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testutil::*;
    use crate::{PointerEvent, PointerKind, Tool};
    use craft_geom::{Affine, Rect, Shape as _};
    use vectorcraft_doc::live::{EnvelopeOptions, grid_points};

    #[test]
    fn selection_results_keep_contiguous_mesh_runs_in_input_order() {
        let a = NodeId(1);
        let b = NodeId(2);
        let mut edit = MeshEdit::default();
        assert_eq!(edit.marquee(&[(a, 0), (a, 1), (b, 0)], false), [(a, true), (b, true)]);
        let interleaved = [(a, 0), (a, 1), (b, 0), (a, 2)];
        let selected = [(a, true), (b, true), (a, true)];
        assert_eq!(edit.marquee(&interleaved, false), selected);
        edit.unfocus();
        assert_eq!(edit.lasso(&interleaved, true, false), selected);
        assert_eq!(edit.selection().len(), 4);
        assert_eq!(edit.lasso(&interleaved, false, true), [(a, false), (b, false), (a, false)]);
    }

    /// A grid whose lines were removed and added has other numbers. One whose points were moved one by one keeps
    /// them, also when a point is now where another one was.
    #[test]
    fn a_grid_keeps_its_numbers_when_points_move_and_not_when_lines_change() {
        let grid = |us: &[f64], vs: &[f64]| {
            let color = |_: usize, _: usize, _: Point| (vectorcraft_color::Color::WHITE, 1.0);
            GradientMesh::from_grid(us, vs, &|u, v| Point::new(20.0 * u, 10.0 * v), &color)
        };
        let keeps = |was: &GradientMesh, now: &GradientMesh| {
            let [was, now] = [was, now].map(|mesh| EditPoints::Grid(Cow::Borrowed(mesh)));
            [was.keeps_numbers(&now), now.keeps_numbers(&was)]
        };
        let was = grid(&[0.0, 0.5, 1.0], &[0.0, 1.0]);
        let mut now = was.clone();
        now.points[1].p = Point::new(20.0, 0.0);
        now.points[2].p = Point::new(30.0, 5.0);
        assert_eq!(keeps(&was, &now), [true, true], "two points moved");

        // The points of the line at 0.25 move to those of the line at 0.5, which move to its.
        let was = grid(&[0.0, 0.25, 0.5, 1.0], &[0.0, 0.5, 1.0]);
        let mut now = was.clone();
        for row in 0..3 {
            let (a, b) = (was.idx(row, 1), was.idx(row, 2));
            (now.points[a].p, now.points[b].p) = (was.points[b].p, was.points[a].p);
        }
        now.points[4].p.y += 1.0;
        assert_eq!(keeps(&was, &now), [true, true], "two lines traded places");

        // The line at 0.25 goes and one at 0.8 comes, alone or together with a change of the rows.
        let across = [0.0, 0.5, 0.8, 1.0];
        assert_eq!(keeps(&was, &grid(&across, &[0.0, 0.5, 1.0])), [false, false], "a column");
        assert_eq!(keeps(&was, &grid(&across, &[0.0, 0.7, 1.0])), [false, false], "a column and a row");
    }

    #[test]
    fn keep_restores_focus_when_picks_come_back() {
        let point = (NodeId(1), 2);
        let mut edit = MeshEdit::default();
        edit.marquee(&[point], false);
        let picked = edit.selection().clone();
        assert_eq!(edit.focus, Some(point));
        edit.keep(Arc::default());
        assert_eq!(edit.focus, None);
        edit.keep(picked);
        assert_eq!(edit.focus, Some(point));
        assert_eq!(edit.lost_focus, None);
    }

    #[test]
    fn keep_restores_click_when_picks_come_back() {
        let (d, e) = doc_with_envelope();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut edit = MeshEdit::default();
        edit.marquee(&[(e, 0), (e, 1)], false);
        let picked = edit.selection().clone();
        edit.press_points(&c, &[e], e, &[0], Point::new(100.0, 100.0), false);
        edit.keep(Arc::new([(e, 1)].into()));
        edit.keep(picked);
        assert_eq!(edit.release(), Some(vec![Action::Commit]));
        assert_eq!(edit.options()["meshPoints"], json!([{"id": e.0, "index": 0}]));
    }

    /// The rectangle of [`doc_with_rect`] (100..200 square) in a 1×1 mesh envelope.
    fn doc_with_envelope() -> (Document, NodeId) {
        let (mut d, a) = doc_with_rect();
        let rect = d.node(a).cloned().unwrap();
        d.remove(a).unwrap();
        let id = d.alloc_id();
        let kind = EnvelopeKind::Mesh { rows: 1, cols: 1, points: grid_points(Rect::new(100.0, 100.0, 200.0, 200.0), 1, 1), handles: vec![] };
        let env = NodeKind::Envelope {
            content: vec![Arc::new(rect)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions::NEW,
            frame: Box::new(Affine::IDENTITY),
        };
        let l = d.layers[0].id;
        d.insert(Some(l), 0, Node::new(id, env)).unwrap();
        (d, id)
    }

    #[test]
    fn the_mesh_tool_drags_envelope_points_and_adds_lines() {
        let (d, e) = doc_with_envelope();
        let (mut s, p) = (Selection::default(), paint());
        // A press on a point of an envelope that isn't selected selects it, and adds it with Shift.
        let select = |cmd: &str| Action::Exec(cmd.into(), json!({"ids": [e.0]}));
        let mut t = crate::meshblend::create("mesh").unwrap();
        let pressed = t.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 200.0, 100.0));
        assert_eq!(pressed, vec![select("select.set"), Action::Begin("Move Mesh Point".into())]);
        let mut t = crate::meshblend::create("mesh").unwrap();
        assert_eq!(t.pointer(&cx(&d, &s, &p), &shift(PointerKind::Down, 200.0, 100.0)).first(), Some(&select("select.add")));
        s.set([e]);
        let c = cx(&d, &s, &p);
        let mut t = crate::meshblend::create("mesh").unwrap();
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 100.0)), vec![Action::Begin("Move Mesh Point".into())]);
        assert_eq!(
            t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 210.0, 90.0)),
            vec![Action::Preview("object.mesh.movePoint".into(), json!({"id": e.0, "index": 1, "x": 210.0, "y": 90.0}))]
        );
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 210.0, 90.0)), vec![Action::Commit]);
        // The clicked point shows its handles (the smooth mesh's) and they can be dragged.
        assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Handle { .. })));
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 133.33333)), vec![Action::Begin("Move Mesh Point".into())]);
        let drag = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 220.0, 140.0));
        assert!(matches!(&drag[..], [Action::Preview(id, p)] if id == "object.mesh.movePoint" && p["handle"] == json!(2)), "{drag:?}");
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 220.0, 140.0));
        // Inside the envelope: a new row and column.
        assert_eq!(
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 160.0)),
            vec![Action::Exec("object.mesh.addLine".into(), json!({"id": e.0, "x": 150.0, "y": 160.0, "tolerance": c.hit_options().tol}))]
        );
    }

    #[test]
    fn shift_dragging_an_envelope_explains_the_unsupported_slide_without_moving_it() {
        for (d, id) in [doc_with_envelope(), doc_with_warp()] {
            let mut selection = Selection::default();
            selection.set([id]);
            let paint = paint();
            let cx = cx(&d, &selection, &paint);
            let p = grid_of(d.node(id).unwrap()).unwrap().points[0].p;
            let mut tool = crate::meshblend::create("mesh").unwrap();
            let mut actions = tool.pointer(&cx, &shift(PointerKind::Down, p.x, p.y));
            actions.extend(tool.pointer(&cx, &shift(PointerKind::Drag, p.x + 15.0, p.y + 10.0)));
            assert!(matches!(actions.as_slice(), [Action::Status(_)]), "unsupported dragging never begins or previews an edit: {actions:?}");
            assert!(tool.pointer(&cx, &shift(PointerKind::Up, p.x + 15.0, p.y + 10.0)).is_empty());
            assert!(picked(&*tool).is_empty(), "refusing a drag does not change point selection");
            tool.pointer(&cx, &shift(PointerKind::Down, p.x, p.y));
            tool.pointer(&cx, &shift(PointerKind::Up, p.x, p.y));
            assert_eq!(picked(&*tool), vec![0], "Shift-click on the envelope still selects its point");
        }
    }

    /// Escape during a drag of a mesh point or handle, with the Mesh tool or Direct Selection,
    /// cancels it, and the release after it does nothing; the point stays the focused one.
    #[test]
    fn escape_cancels_a_mesh_point_drag() {
        let (d, e) = doc_with_envelope();
        let mut s = Selection::default();
        s.set([e]);
        let p = paint();
        let c = cx(&d, &s, &p);
        let tools: [(&str, Box<dyn Tool>); 2] =
            [("mesh", crate::meshblend::create("mesh").unwrap()), ("directSelection", Box::new(crate::direct::DirectSelectionTool::new(false)))];
        for (what, mut t) in tools {
            // A point, then (once the point is focused) its handle.
            for (x, y) in [(200.0, 100.0), (200.0, 133.33333)] {
                assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, x, y)), vec![Action::Begin("Move Mesh Point".into())], "{what}");
                t.pointer(&c, &PointerEvent::new(PointerKind::Drag, x + 10.0, y - 10.0));
                assert!(t.key(&c, crate::ToolKey::Enter, crate::Mods::default()).is_empty(), "{what}: Enter leaves the drag alone");
                assert!(t.busy(), "{what}");
                assert_eq!(t.key(&c, crate::ToolKey::Escape, crate::Mods::default()), vec![Action::Cancel], "{what}: Escape cancels the drag");
                assert!(!t.busy(), "{what}");
                assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, x + 20.0, y - 20.0)).is_empty(), "{what}: the drag is over");
                assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, x + 20.0, y - 20.0)).is_empty(), "{what}: the release does nothing");
                assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Handle { .. })), "{what}: the point stays focused");
            }
            assert!(t.key(&c, crate::ToolKey::Escape, crate::Mods::default()).is_empty(), "{what}: nothing to cancel");
        }
    }

    #[test]
    fn direct_selection_drags_a_selected_envelopes_points() {
        let (d, e) = doc_with_envelope();
        let mut s = Selection::default();
        let p = paint();
        let mut t = crate::direct::DirectSelectionTool::new(false);
        // Not selected: its points aren't handles to grab.
        let c = cx(&d, &s, &p);
        assert_ne!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 200.0)), vec![Action::Begin("Move Mesh Point".into())]);
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 200.0));
        s.set([e]);
        let c = cx(&d, &s, &p);
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 200.0)), vec![Action::Begin("Move Mesh Point".into())]);
        assert_eq!(
            t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 90.0, 210.0)),
            vec![Action::Preview("object.mesh.movePoint".into(), json!({"id": e.0, "index": 2, "x": 90.0, "y": 210.0}))]
        );
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 90.0, 210.0)), vec![Action::Commit]);
    }

    /// Highlight anchors on mouse over marks points on selected mesh and warp envelopes.
    /// On the mesh envelope, the focused point's handle takes the press and clears the ring.
    #[test]
    fn direct_selection_highlights_a_selected_envelopes_point_but_not_a_handle() {
        let (d, e) = doc_with_envelope();
        let mut s = Selection::default();
        s.set([e]);
        let p = paint();
        let c = cx(&d, &s, &p);
        let point = Point::new(200.0, 100.0);
        let ring_at_point = |t: &crate::direct::DirectSelectionTool, c: &ToolContext, point: Point| {
            t.overlays(c).iter().any(|o| matches!(o, Overlay::Path { path, .. } if path.bounding_box().center().distance(point) < 1e-6))
        };
        let mut t = crate::direct::DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, 202.0, 101.0));
        assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Anchor { p, filled: false, .. } if *p == point)));
        assert!(ring_at_point(&t, &c, point), "hovering the mesh envelope point shows its ring");
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, point.x, point.y));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, point.x, point.y));
        let handle = t.overlays(&c).into_iter().find_map(|o| match o {
            Overlay::Handle { p, .. } => Some(p),
            _ => None,
        });
        let handle = handle.expect("the clicked point is focused and shows a handle");
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, point.x, point.y));
        assert!(ring_at_point(&t, &c, point), "the focused point still shows its ring on hover");
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, handle.x, handle.y));
        assert!(!ring_at_point(&t, &c, point), "hovering the focused point's handle clears the ring");

        let (d, e) = doc_with_warp();
        s.set([e]);
        let c = cx(&d, &s, &p);
        let point = grid_of(d.node(e).unwrap()).unwrap().points[6].p;
        let mut t = crate::direct::DirectSelectionTool::new(false);
        assert!(!ring_at_point(&t, &c, point), "the warp envelope point has no ring before hovering");
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, point.x, point.y));
        assert!(ring_at_point(&t, &c, point), "hovering the warp envelope point shows its ring");
    }

    /// The rectangle of [`doc_with_rect`] in an arc warp envelope.
    fn doc_with_warp() -> (Document, NodeId) {
        let (mut d, e) = doc_with_envelope();
        if let Some(NodeKind::Envelope { kind, .. }) = d.node_mut(e).map(|n| &mut n.kind) {
            **kind =
                EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: vectorcraft_doc::live::WARP_NET };
        }
        (d, e)
    }

    /// The Mesh tool and Direct Selection drag a warp envelope's points (on its grid) and the
    /// clicked point's handles, as they do a mesh envelope's; while its contents are edited, its
    /// points take no press.
    #[test]
    fn the_mesh_tool_and_direct_selection_drag_warp_envelope_points() {
        let (mut d, e) = doc_with_warp();
        let grid = grid_of(d.node(e).unwrap()).unwrap().into_owned();
        assert_eq!(Some(&grid), warp_grid(d.node(e).unwrap()).as_ref());
        let mut s = Selection::default();
        s.set([e]);
        let p = paint();
        let c = cx(&d, &s, &p);
        let tools: [(&str, Box<dyn Tool>); 2] =
            [("mesh", crate::meshblend::create("mesh").unwrap()), ("directSelection", Box::new(crate::direct::DirectSelectionTool::new(false)))];
        let (i, q) = (6, grid.points[6].clone());
        for (what, mut t) in tools {
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, q.p.x, q.p.y)), vec![Action::Begin("Move Mesh Point".into())], "{what}");
            assert_eq!(
                t.pointer(&c, &PointerEvent::new(PointerKind::Drag, q.p.x + 10.0, q.p.y - 10.0)),
                vec![Action::Preview("object.mesh.movePoint".into(), json!({"id": e.0, "index": i, "x": q.p.x + 10.0, "y": q.p.y - 10.0}))],
                "{what}"
            );
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, q.p.x + 10.0, q.p.y - 10.0)), vec![Action::Commit], "{what}");
            // The clicked point's handle.
            let end = q.p + q.handles[0];
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, end.x, end.y)), vec![Action::Begin("Move Mesh Point".into())], "{what}");
            let drag = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, end.x + 5.0, end.y));
            assert!(matches!(&drag[..], [Action::Preview(id, p)] if id == "object.mesh.movePoint" && p["handle"] == json!(0)), "{what}: {drag:?}");
            t.pointer(&c, &PointerEvent::new(PointerKind::Up, end.x + 5.0, end.y));
        }
        if let Some(NodeKind::Envelope { editing, .. }) = d.node_mut(e).map(|n| &mut n.kind) {
            *editing = true;
        }
        assert!(grid_of(d.node(e).unwrap()).is_none(), "Edit Contents: no envelope points");
        let c = cx(&d, &s, &p);
        let mut t = crate::meshblend::create("mesh").unwrap();
        assert_ne!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, q.p.x, q.p.y)), vec![Action::Begin("Move Mesh Point".into())]);
    }

    #[test]
    fn mesh_drag_honors_measurement_labels() {
        let (d, _e) = doc_with_envelope();
        let (s, p) = (Selection::default(), paint());
        let base = cx(&d, &s, &p);
        let on = ToolContext { measurement_labels: true, ..base };
        let off = ToolContext { measurement_labels: false, ..base };
        let mut t = crate::meshblend::create("mesh").unwrap();
        t.pointer(&on, &PointerEvent::new(PointerKind::Down, 200.0, 100.0));
        assert!(!t.overlays(&on).iter().any(|o| matches!(o, Overlay::Measure { .. })));
        t.pointer(&on, &PointerEvent::new(PointerKind::Drag, 210.0, 90.0));
        let want = on.offset_label(10.0, -10.0);
        assert!(t.overlays(&on).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == &want)));
        assert!(!t.overlays(&off).iter().any(|o| matches!(o, Overlay::Measure { .. })));
    }

    /// A mesh point's label stays right of and below the pointer in a view turned with Rotate View.
    #[test]
    fn a_mesh_drags_label_stays_beside_the_pointer_in_a_turned_view() {
        let (d, _) = doc_with_envelope();
        let (s, p) = (Selection::default(), paint());
        let c = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
        check_label_beside_point("mesh", &c, |c| {
            let mut t = crate::meshblend::create("mesh").unwrap();
            t.pointer(c, &PointerEvent::new(PointerKind::Down, 200.0, 100.0));
            t.pointer(c, &PointerEvent::new(PointerKind::Drag, 210.0, 90.0));
            (t, Point::new(210.0, 90.0))
        });
    }

    /// A 2×2 gradient mesh over the 100..200 square, its points 50 apart.
    fn doc_with_mesh() -> (Document, NodeId) {
        let (mut d, a) = doc_with_rect();
        d.remove(a).unwrap();
        let id = d.alloc_id();
        let m = GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| vectorcraft_color::Color::WHITE);
        let l = d.layers[0].id;
        d.insert(Some(l), 0, Node::new(id, NodeKind::Mesh(m))).unwrap();
        (d, id)
    }

    #[test]
    fn mesh_shift_drag_slides_one_point_but_a_shift_click_still_toggles_it() {
        let (d, id) = doc_with_mesh();
        let mut selection = Selection::default();
        selection.set([id]);
        let paint = paint();
        let cx = cx(&d, &selection, &paint);
        let mut tool = crate::meshblend::create("mesh").unwrap();
        tool.set_option("meshPoints", &json!([{"id": id.0, "index": 4}]));
        assert!(tool.pointer(&cx, &shift(PointerKind::Down, 150.0, 150.0)).is_empty());
        let moved = tool.pointer(&cx, &shift(PointerKind::Drag, 170.0, 154.0));
        assert!(matches!(moved.first(), Some(Action::Begin(_))), "a real drag starts one preview: {moved:?}");
        assert!(matches!(moved.last(), Some(Action::Preview(cmd, p)) if cmd == "object.mesh.slidePoint" && p["line"] == "row" && p["index"] == 4));
        let next = tool.pointer(&cx, &shift(PointerKind::Drag, 151.0, 175.0));
        assert!(
            matches!(next.last(), Some(Action::Preview(cmd, p)) if cmd == "object.mesh.slidePoint" && p["line"] == "row"),
            "the chosen line stays locked"
        );
        assert_eq!(tool.pointer(&cx, &shift(PointerKind::Up, 151.0, 175.0)), vec![Action::Commit]);
        assert_eq!(picked(&*tool), vec![4], "dragging does not toggle the selected point");
        tool.pointer(&cx, &shift(PointerKind::Down, 150.0, 150.0));
        tool.pointer(&cx, &shift(PointerKind::Up, 150.0, 150.0));
        assert!(picked(&*tool).is_empty(), "a Shift-click still deselects the point");
        tool.pointer(&cx, &shift(PointerKind::Down, 150.0, 150.0));
        tool.pointer(&cx, &shift(PointerKind::Drag, 170.0, 154.0));
        assert_eq!(tool.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
        assert!(tool.pointer(&cx, &shift(PointerKind::Up, 170.0, 154.0)).is_empty(), "release after Escape does nothing");
        tool.set_option("meshPoints", &json!([{"id": id.0, "index": 3}, {"id": id.0, "index": 4}]));
        tool.pointer(&cx, &shift(PointerKind::Down, 150.0, 150.0));
        let refused = tool.pointer(&cx, &shift(PointerKind::Drag, 170.0, 154.0));
        assert!(matches!(refused.as_slice(), [Action::Status(_)]), "an unsupported multiple-point drag is explained without starting an edit");
        assert!(tool.pointer(&cx, &shift(PointerKind::Up, 170.0, 154.0)).is_empty());
        assert_eq!(picked(&*tool), vec![3, 4], "a refusal preserves every picked point");
        tool.set_option("meshPoints", &json!([{"id": id.0, "index": 0}]));
        tool.pointer(&cx, &shift(PointerKind::Down, 100.0, 100.0));
        assert!(matches!(tool.pointer(&cx, &shift(PointerKind::Drag, 110.0, 105.0)).as_slice(), [Action::Status(_)]));
        assert!(tool.pointer(&cx, &shift(PointerKind::Up, 110.0, 105.0)).is_empty());
        assert_eq!(picked(&*tool), vec![0], "the unsupported endpoint stays picked");
    }

    /// The nearer line through a point on the mesh's edge is chosen before endpoints are refused:
    /// a drag nearer the column the point ends is refused, and one nearer its row slides along it.
    #[test]
    fn mesh_shift_drag_of_an_edge_point_refuses_the_nearer_line_it_ends() {
        let (d, id) = doc_with_mesh();
        let mut selection = Selection::default();
        selection.set([id]);
        let paint = paint();
        let cx = cx(&d, &selection, &paint);
        let mut tool = crate::meshblend::create("mesh").unwrap();
        tool.set_option("meshPoints", &json!([{"id": id.0, "index": 1}]));
        tool.pointer(&cx, &shift(PointerKind::Down, 150.0, 100.0));
        let refused = tool.pointer(&cx, &shift(PointerKind::Drag, 160.0, 120.0));
        assert!(matches!(refused.as_slice(), [Action::Status(_)]), "the column is nearer and the point ends it: {refused:?}");
        assert!(tool.pointer(&cx, &shift(PointerKind::Up, 160.0, 120.0)).is_empty());
        tool.pointer(&cx, &shift(PointerKind::Down, 150.0, 100.0));
        let moved = tool.pointer(&cx, &shift(PointerKind::Drag, 170.0, 104.0));
        assert!(
            matches!(moved.last(), Some(Action::Preview(cmd, p)) if cmd == "object.mesh.slidePoint" && p["line"] == "row" && p["index"] == 1),
            "the row is nearer: {moved:?}"
        );
        assert_eq!(tool.pointer(&cx, &shift(PointerKind::Up, 170.0, 104.0)), vec![Action::Commit]);
    }

    /// An edit made outside the tool during a drag leaves the drag on, since the engine keeps its
    /// interaction: the release still commits it and Escape still cancels it.
    #[test]
    fn mesh_drags_survive_an_outside_edit() {
        let (d, id) = doc_with_mesh();
        let mut selection = Selection::default();
        selection.set([id]);
        let paint = paint();
        let cx = cx(&d, &selection, &paint);
        let mut tool = crate::meshblend::create("mesh").unwrap();
        tool.set_option("meshPoints", &json!([{"id": id.0, "index": 4}]));
        tool.pointer(&cx, &shift(PointerKind::Down, 150.0, 150.0));
        tool.pointer(&cx, &shift(PointerKind::Drag, 170.0, 154.0));
        tool.history_moved();
        assert_eq!(tool.pointer(&cx, &shift(PointerKind::Up, 170.0, 154.0)), vec![Action::Commit], "the slide still commits");
        tool.pointer(&cx, &shift(PointerKind::Down, 150.0, 150.0));
        tool.pointer(&cx, &shift(PointerKind::Drag, 170.0, 154.0));
        tool.history_moved();
        assert_eq!(tool.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "Escape still cancels the slide");
        tool.pointer(&cx, &shift(PointerKind::Up, 170.0, 154.0));
        tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        tool.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 160.0, 160.0));
        tool.history_moved();
        let released = tool.pointer(&cx, &PointerEvent::new(PointerKind::Up, 160.0, 160.0));
        assert!(released.contains(&Action::Commit), "an ordinary point drag still commits: {released:?}");
    }

    /// The picked points of `t`, as its `meshPoints` option lists them.
    fn picked(t: &dyn Tool) -> Vec<usize> {
        t.options()["meshPoints"].as_array().unwrap().iter().map(|p| p["index"].as_u64().unwrap() as usize).collect()
    }

    fn shift(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        let mut e = PointerEvent::new(kind, x, y);
        e.mods.shift = true;
        e
    }

    /// With the Mesh tool and Direct Selection, Shift-clicks pick several mesh points (and take a
    /// picked one away); they show filled, a drag of one moves them all as one move, the arrow keys
    /// nudge them, and a click on one of them picks it alone (#4207).
    #[test]
    fn shift_clicks_pick_mesh_points_that_drag_and_nudge_together() {
        let (d, m) = doc_with_mesh();
        let mut s = Selection::default();
        s.set([m]);
        let p = paint();
        let c = cx(&d, &s, &p);
        let at = |x: f64, y: f64| grid_of(d.node(m).unwrap()).unwrap().point_near(Point::new(x, y), 1.0).unwrap();
        let sorted = |mut v: Vec<usize>| {
            v.sort();
            v
        };
        let (a, b, e) = (at(100.0, 100.0), at(200.0, 150.0), at(150.0, 100.0));
        let tools: [(&str, Box<dyn Tool>); 2] =
            [("mesh", crate::meshblend::create("mesh").unwrap()), ("directSelection", Box::new(crate::direct::DirectSelectionTool::new(false)))];
        for (what, mut t) in tools {
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)), vec![Action::Begin("Move Mesh Point".into())], "{what}");
            t.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 100.0));
            let pressed = t.pointer(&c, &shift(PointerKind::Down, 200.0, 150.0));
            if what == "mesh" {
                assert!(pressed.is_empty(), "the Mesh tool waits to distinguish a click from a constrained drag");
            } else {
                assert_eq!(pressed, vec![Action::Begin("Move Mesh Points".into())], "{what}");
            }
            t.pointer(&c, &shift(PointerKind::Up, 200.0, 150.0));
            assert_eq!(picked(&*t), sorted(vec![a, b]), "{what}");
            let filled = t.overlays(&c).iter().filter(|o| matches!(o, Overlay::Anchor { filled: true, .. })).count();
            assert_eq!(filled, 2, "{what}: the picked points show filled");
            // A drag of either moves both.
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0)), vec![Action::Begin("Move Mesh Points".into())], "{what}");
            assert_eq!(
                t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 110.0, 95.0)),
                vec![Action::Preview("object.mesh.movePoints".into(), json!({"id": m.0, "points": sorted(vec![a, b]), "dx": 10.0, "dy": -5.0}))],
                "{what}"
            );
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 110.0, 95.0)), vec![Action::Commit], "{what}");
            assert_eq!(picked(&*t), sorted(vec![a, b]), "{what}: a drag keeps them picked");
            // Shift-clicking a picked point takes it away, without a drag.
            assert!(t.pointer(&c, &shift(PointerKind::Down, 200.0, 150.0)).is_empty(), "{what}");
            t.pointer(&c, &shift(PointerKind::Up, 200.0, 150.0));
            assert_eq!(picked(&*t), [a], "{what}");
            // The arrow keys nudge the picked points.
            assert!(t.claims_key(&c, ToolKey::Right), "{what}");
            assert_eq!(
                t.key(&c, ToolKey::Right, Mods::default()),
                vec![Action::Exec("object.mesh.movePoints".into(), json!({"id": m.0, "points": [a], "dx": 1.0, "dy": 0.0}))],
                "{what}"
            );
            // A click on one of several picked points picks it alone.
            t.pointer(&c, &shift(PointerKind::Down, 150.0, 100.0));
            t.pointer(&c, &shift(PointerKind::Up, 150.0, 100.0));
            assert_eq!(picked(&*t), sorted(vec![a, e]), "{what}");
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
            assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 100.0)), vec![Action::Commit], "{what}");
            assert_eq!(picked(&*t), [a], "{what}");
        }
    }

    /// Direct Selection's marquee picks the mesh points inside it and selects their mesh (Shift
    /// toggles them); a click on a mesh line picks its two ends and one inside a patch the four
    /// points around it, selecting the mesh, and a drag from there moves them (#4207).
    #[test]
    fn direct_selection_picks_mesh_points_by_marquee_line_and_patch() {
        let (d, m) = doc_with_mesh();
        let mut s = Selection::default();
        s.set([m]);
        let p = paint();
        let c = cx(&d, &s, &p);
        let at = |x: f64, y: f64| grid_of(d.node(m).unwrap()).unwrap().point_near(Point::new(x, y), 1.0).unwrap();
        let set = |v: &[(f64, f64)]| {
            let mut v: Vec<usize> = v.iter().map(|(x, y)| at(*x, *y)).collect();
            v.sort();
            v
        };
        let mut t = crate::direct::DirectSelectionTool::new(false);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 90.0, 90.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 160.0, 120.0));
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Up, 160.0, 120.0));
        assert!(
            matches!(out.first(), Some(Action::Exec(cmd, q)) if cmd == "select.anchorsMany" && q["items"] == json!([{"id": m.0, "anchors": []}])),
            "{out:?}"
        );
        assert_eq!(picked(&t), set(&[(100.0, 100.0), (150.0, 100.0)]));
        // Shift: the picked points inside leave, the others join; the mesh stays selected.
        t.pointer(&c, &shift(PointerKind::Down, 90.0, 90.0));
        t.pointer(&c, &shift(PointerKind::Drag, 110.0, 160.0));
        let out = t.pointer(&c, &shift(PointerKind::Up, 110.0, 160.0));
        assert!(matches!(out.first(), Some(Action::Exec(cmd, q)) if cmd == "select.anchorsMany" && q["items"] == json!([])), "{out:?}");
        assert_eq!(picked(&t), set(&[(150.0, 100.0), (100.0, 150.0)]));
        // A mesh line: its two ends.
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 125.0, 150.0)), vec![Action::Begin("Move Mesh Points".into())]);
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 125.0, 150.0));
        assert_eq!(picked(&t), set(&[(100.0, 150.0), (150.0, 150.0)]));
        // A patch: the four points around it, which a drag moves by its offset.
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 175.0, 175.0)), vec![Action::Begin("Move Mesh Points".into())]);
        let four = set(&[(150.0, 150.0), (200.0, 150.0), (150.0, 200.0), (200.0, 200.0)]);
        assert_eq!(
            t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 185.0, 180.0)),
            vec![Action::Preview("object.mesh.movePoints".into(), json!({"id": m.0, "points": four, "dx": 10.0, "dy": 5.0}))]
        );
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 185.0, 180.0));
        // A mesh that isn't selected yet gets selected.
        let none = Selection::default();
        let c = cx(&d, &none, &p);
        let out = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 125.0, 125.0));
        assert_eq!(out, vec![Action::Exec("select.set".into(), json!({"ids": [m.0]})), Action::Begin("Move Mesh Points".into())]);
        assert_eq!(picked(&t), set(&[(100.0, 100.0), (150.0, 100.0), (100.0, 150.0), (150.0, 150.0)]));
    }

    /// A Direct Selection drag of a mesh line or patch whose points are all picked moves every picked
    /// point, and a click on it picks its points alone.
    #[test]
    fn a_drag_of_a_mesh_line_between_picked_points_moves_them_all() {
        let (d, m) = doc_with_mesh();
        let mut s = Selection::default();
        s.set([m]);
        let p = paint();
        let c = cx(&d, &s, &p);
        let mut t = crate::direct::DirectSelectionTool::new(false);
        // The points of the two upper rows.
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 90.0, 90.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 210.0, 160.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 210.0, 160.0));
        let six = picked(&t);
        assert_eq!(six.len(), 6);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 125.0, 150.0));
        assert_eq!(
            t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 135.0, 155.0)),
            vec![Action::Preview("object.mesh.movePoints".into(), json!({"id": m.0, "points": six, "dx": 10.0, "dy": 5.0}))]
        );
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 135.0, 155.0));
        assert_eq!(picked(&t), six, "still picked after the drag");
        // A drag that comes back to where it began is still a drag.
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 125.0, 150.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 135.0, 155.0));
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 126.0, 150.0)).len(), 1, "a preview near the press");
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 126.0, 150.0));
        assert_eq!(picked(&t), six, "still picked after a drag that came back");
        // A click whose pointer slips a little moves nothing.
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 125.0, 150.0));
        assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 126.0, 150.0)).is_empty());
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 126.0, 150.0));
        let grid = grid_of(d.node(m).unwrap()).unwrap();
        let mut ends = [(100.0, 150.0), (150.0, 150.0)].map(|(x, y)| grid.point_near(Point::new(x, y), 1.0).unwrap());
        ends.sort();
        assert_eq!(picked(&t), ends);
        // A patch whose four points are picked among the six, the same way.
        t.set_option("meshPoints", &json!(six.iter().map(|i| json!({"id": m.0, "index": i})).collect::<Vec<_>>()));
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 125.0, 125.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 135.0, 130.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 135.0, 130.0));
        assert_eq!(picked(&t), six, "a drag of the patch");
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 125.0, 125.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 125.0, 125.0));
        let mut four = [(100.0, 100.0), (150.0, 100.0), (100.0, 150.0), (150.0, 150.0)].map(|(x, y)| grid.point_near(Point::new(x, y), 1.0).unwrap());
        four.sort();
        assert_eq!(picked(&t), four, "a click in the patch");
    }

    /// Direct Selection's Shift-marquee that picks the first points of a mesh inside a selected
    /// group adds the mesh to the selection instead of toggling it out of the group's, and one that
    /// takes its last picked point away toggles it.
    #[test]
    fn a_shift_marquee_round_mesh_points_inside_a_selected_group_keeps_the_mesh_selected() {
        let (mut d, m) = doc_with_mesh();
        let mesh = d.node(m).cloned().unwrap();
        d.remove(m).unwrap();
        let (g, l) = (d.alloc_id(), d.layers[0].id);
        d.insert(Some(l), 0, Node::group(g, vec![Arc::new(mesh)])).unwrap();
        let p = paint();
        let mut s = Selection::default();
        s.set([g]);
        let marquee = |t: &mut crate::direct::DirectSelectionTool, s: &Selection| {
            let c = cx(&d, s, &p);
            t.pointer(&c, &shift(PointerKind::Down, 90.0, 90.0));
            t.pointer(&c, &shift(PointerKind::Drag, 110.0, 110.0));
            t.pointer(&c, &shift(PointerKind::Up, 110.0, 110.0))
        };
        let many = |items: Value, mode: &str| Action::Exec("select.anchorsMany".into(), json!({"items": items, "mode": mode}));
        let mut t = crate::direct::DirectSelectionTool::new(false);
        let item = json!([{"id": m.0, "anchors": []}]);
        assert_eq!(marquee(&mut t, &s), [many(json!([]), "toggle"), many(item.clone(), "add")]);
        assert_eq!(picked(&t).len(), 1);
        // The Lasso's Alt-drag round points that are not picked leaves the mesh selected, and one
        // round its last picked point deselects it.
        let mut lasso = crate::xform::LassoTool::default();
        let subtract = |t: &mut crate::xform::LassoTool| {
            let c = cx(&d, &s, &p);
            let alt = |kind, x, y| PointerEvent::new(kind, x, y).with_mods(Mods { alt: true, ..Mods::default() });
            t.pointer(&c, &alt(PointerKind::Down, 90.0, 90.0));
            t.pointer(&c, &alt(PointerKind::Drag, 130.0, 90.0));
            t.pointer(&c, &alt(PointerKind::Drag, 90.0, 130.0));
            t.pointer(&c, &alt(PointerKind::Up, 90.0, 130.0))
        };
        assert_eq!(subtract(&mut lasso), [many(json!([]), "subtract")]);
        lasso.set_option("meshPoints", &t.options()["meshPoints"]);
        assert_eq!(subtract(&mut lasso), [many(item.clone(), "subtract")]);
        let mut both = s.clone();
        both.add(m);
        assert_eq!(marquee(&mut t, &both), [many(item, "toggle")]);
        assert!(picked(&t).is_empty());
    }

    /// The tools that pick mesh points pick again the points a `meshPoints` option lists (those the
    /// Eyedropper held), leaving malformed entries out; Group Selection picks none.
    #[test]
    fn mesh_point_tools_take_back_the_eyedroppers_picks() {
        let points = json!([{"id": 7, "index": 2}, {"id": 7}, {"id": 7, "index": 0}]);
        for id in ["mesh", "directSelection", "lasso", crate::addons::polygonal_lasso::ID] {
            let mut t = crate::create(id);
            t.set_option("meshPoints", &points);
            assert_eq!(picked(&*t), [0, 2], "{id}");
            t.set_option("meshPoints", &json!([]));
            assert!(picked(&*t).is_empty(), "{id}");
        }
        let mut t = crate::create("groupSelection");
        t.set_option("meshPoints", &points);
        assert!(picked(&*t).is_empty(), "Group Selection");
    }

    /// Transform on a selected mesh or mesh envelope draws it away from its grid: the Mesh tool still
    /// adds lines at the grid, and Direct Selection still picks a gradient mesh's patches there. An
    /// unselected mesh and an object in front of the grid are clicked where they are drawn.
    #[test]
    fn a_selected_mesh_its_own_transform_moves_is_edited_on_its_grid() {
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        vectorcraft_doc::hit::set_live_reshapes(|n| vectorcraft_effects::has_geometry(&n.appearance.effects));
        let p = paint();
        let down = PointerEvent::new(PointerKind::Down, 125.0, 125.0);
        for (kind, (mut d, id)) in [("mesh", doc_with_mesh()), ("envelope", doc_with_envelope())] {
            let transform = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true };
            d.node_mut(id).unwrap().appearance.effects.push(transform);
            let mut s = Selection::default();
            assert!(crate::create("mesh").pointer(&cx(&d, &s, &p), &down).is_empty(), "{kind}: unselected, nothing is drawn at the grid");
            // Nor does a click on one of its points there pick or delete the point.
            let corner = PointerEvent::new(PointerKind::Down, 100.0, 100.0);
            let alt = Mods { alt: true, ..Default::default() };
            for mods in [Mods::default(), alt] {
                let clicked = crate::create("mesh").pointer(&cx(&d, &s, &p), &corner.with_mods(mods));
                assert!(clicked.is_empty(), "{kind}: a point of an unselected grid, {mods:?}: {clicked:?}");
            }
            s.set([id]);
            let mut tool = crate::create("mesh");
            tool.pointer(&cx(&d, &s, &p), &corner);
            assert_eq!(picked(&*tool), [0], "{kind}: a point of the selected grid");
            let added = crate::create("mesh").pointer(&cx(&d, &s, &p), &down);
            assert!(
                matches!(&added[..], [Action::Exec(cmd, v)] if cmd == "object.mesh.addLine" && v["id"] == json!(id.0) && v["x"] == json!(125.0)),
                "{kind}: {added:?}"
            );
            if kind == "mesh" {
                let mut direct = crate::create("directSelection");
                direct.pointer(&cx(&d, &s, &p), &down);
                assert_eq!(picked(&*direct), [0, 1, 3, 4], "the patch under the press");
            }
            // Where it is drawn, off its grid, a click selects it and adds nothing.
            let drawn = PointerEvent::new(PointerKind::Down, 325.0, 125.0);
            let none = Selection::default();
            let selects = vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))];
            assert_eq!(crate::create("mesh").pointer(&cx(&d, &none, &p), &drawn), selects, "{kind}: where it is drawn");
            assert!(crate::create("mesh").pointer(&cx(&d, &s, &p), &drawn).is_empty(), "{kind}: selected, where it is drawn");
            // With Shift the click keeps what is selected and adds it.
            let other = d.alloc_id();
            let (layer, square) = (d.layers[0].id, craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)));
            d.insert(Some(layer), 0, Node::path(other, square, vectorcraft_doc::Appearance::default_art())).unwrap();
            let mut beside = Selection::default();
            beside.set([other]);
            let adds = vec![Action::Exec("select.add".into(), json!({"ids": [id.0]}))];
            assert_eq!(
                crate::create("mesh").pointer(&cx(&d, &beside, &p), &shift(PointerKind::Down, 325.0, 125.0)),
                adds,
                "{kind}: Shift-click where it is drawn"
            );
            // While isolation mode shows another object, a click on the grid leaves it alone.
            let isolated = ToolContext { isolation: Some(other), ..cx(&d, &s, &p) };
            assert!(crate::create("mesh").pointer(&isolated, &down).is_empty(), "{kind}: outside the isolated object");
            let grid = |scope| moved_grid_at(&d, &s, Point::new(125.0, 125.0), HitOptions { scope, ..Default::default() }, None, may_have_grid);
            assert_eq!((grid(Some(other)), grid(Some(layer))), (None, Some(id)), "{kind}: in isolation mode");
            // On a layer whose Preview is off the canvas draws no effects, and no fill takes the press.
            let mut outlined = d.clone();
            let layer = outlined.layers[0].id;
            let NodeKind::Layer { preview, .. } = &mut outlined.node_mut(layer).unwrap().kind else { panic!("a layer") };
            *preview = false;
            let opt = HitOptions::default();
            let at = Point::new(125.0, 125.0);
            assert_eq!(moved_grid_at(&d, &s, at, opt, None, may_have_grid), Some(id), "{kind}");
            assert_eq!(moved_grid_at(&outlined, &s, at, opt, None, may_have_grid), None, "{kind}: Preview off");
            let front = d.alloc_id();
            let cover = craft_geom::shapes::rectangle(Rect::new(110.0, 110.0, 140.0, 140.0));
            let layer = d.layers[0].id;
            d.insert(Some(layer), usize::MAX, Node::path(front, cover, vectorcraft_doc::Appearance::default_art())).unwrap();
            let made = crate::create("mesh").pointer(&cx(&d, &s, &p), &down);
            assert!(
                matches!(&made[..], [Action::Exec(cmd, v)] if cmd == "object.mesh.create" && v["ids"] == json!([front.0])),
                "{kind}: the object in front takes the click: {made:?}"
            );
        }
    }

    /// A Transform that copies an unselected mesh still draws it at its grid: the Mesh tool picks the
    /// points there, also those inside the mesh with Object Selection by Path Only on, and those under
    /// another object are left alone.
    #[test]
    fn points_of_an_unselected_mesh_are_picked_where_its_effects_draw_it() {
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        vectorcraft_doc::hit::set_live_reshapes(|n| vectorcraft_effects::has_geometry(&n.appearance.effects));
        let (mut d, id) = doc_with_mesh();
        let copy = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 200, "copies": 1}), visible: true };
        d.node_mut(id).unwrap().appearance.effects.push(copy);
        let (s, p) = (Selection::default(), paint());
        let middle = PointerEvent::new(PointerKind::Down, 150.0, 150.0);
        for path_only in [false, true] {
            let mut tool = crate::create("mesh");
            tool.pointer(&ToolContext { path_only, ..cx(&d, &s, &p) }, &middle);
            assert_eq!(picked(&*tool), [4], "path only {path_only}");
        }
        let front = d.alloc_id();
        let cover = craft_geom::shapes::rectangle(Rect::new(140.0, 140.0, 160.0, 160.0));
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, Node::path(front, cover, vectorcraft_doc::Appearance::default_art())).unwrap();
        for locked in [false, true] {
            d.node_mut(front).unwrap().locked = locked;
            let mut tool = crate::create("mesh");
            tool.pointer(&cx(&d, &s, &p), &middle);
            assert!(picked(&*tool).is_empty(), "under another object, locked {locked}");
        }
    }

    /// Where the grids of two selected objects that their own effects move overlap, the one in front
    /// takes the click, whatever the order they were selected in, and a gradient mesh behind an
    /// envelope takes it from the tools that edit gradient meshes alone.
    #[test]
    fn the_front_one_of_two_moved_grids_takes_the_click() {
        vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
        vectorcraft_doc::hit::set_live_reshapes(|n| vectorcraft_effects::has_geometry(&n.appearance.effects));
        let (mut d, mesh) = doc_with_mesh();
        let (mut other, envelope) = doc_with_envelope();
        let mut front = other.remove(envelope).map(|n| (*n).clone()).unwrap();
        front.id = d.alloc_id();
        let NodeKind::Envelope { content, .. } = &mut front.kind else { panic!("an envelope") };
        let id = d.alloc_id();
        content.iter_mut().for_each(|c| Arc::make_mut(c).id = id);
        let envelope = front.id;
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, front).unwrap();
        for id in [mesh, envelope] {
            let transform = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 200}), visible: true };
            d.node_mut(id).unwrap().appearance.effects.push(transform);
        }
        for order in [[mesh, envelope], [envelope, mesh]] {
            let mut s = Selection::default();
            s.set(order);
            let at = |counts| moved_grid_at(&d, &s, Point::new(125.0, 125.0), HitOptions::default(), None, counts);
            assert_eq!(at(may_have_grid), Some(envelope), "{order:?}");
            assert_eq!(at(is_gradient_mesh), Some(mesh), "{order:?}");
            // Isolation mode leaves out a selected object outside the isolated one.
            let isolated = HitOptions { scope: Some(mesh), ..HitOptions::default() };
            assert_eq!(moved_grid_at(&d, &s, Point::new(125.0, 125.0), isolated, None, may_have_grid), Some(mesh), "{order:?}: isolated");
        }
    }

    #[test]
    fn mesh_readers_keep_a_snapshot_across_point_changes() {
        let points = json!([{"id": 7, "index": 2}, {"id": 7}, {"id": 7, "index": 0}]);
        for tool_id in ["mesh", "directSelection", "lasso", crate::addons::polygonal_lasso::ID] {
            let mut tool = crate::create(tool_id);
            tool.set_option("meshPoints", &points);
            let first = tool.mesh_point_selection().expect("mesh tools expose their point selection").clone();
            assert!(Arc::ptr_eq(&first, tool.mesh_point_selection().unwrap()));
            assert_eq!(first.iter().copied().collect::<Vec<_>>(), [(NodeId(7), 0), (NodeId(7), 2)]);
            assert_eq!(picked(&*tool), [0, 2]);

            tool.set_option("meshPoints", &json!([{"id": 7, "index": 1}]));
            let current = tool.mesh_point_selection().unwrap();
            assert!(!Arc::ptr_eq(&first, current));
            assert_eq!(current.iter().copied().collect::<Vec<_>>(), [(NodeId(7), 1)]);
            assert_eq!(first.len(), 2);
        }
    }
}
