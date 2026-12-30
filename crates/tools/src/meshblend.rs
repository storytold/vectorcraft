//! Blend tool (W) and Mesh tool (U).
//!
//! - Blend: click object A, then object B → `object.blend.make {ids: [A, B]}`; clicking an anchor
//!   point blends from that point (`starts`; open paths offer only endpoints), on any subpath of a path, a compound path's member
//!   or a path in a group. Each further click adds the object as one
//!   more key of the new blend (as does clicking a blend first). Clicking an anchor of one of a
//!   blend's key objects and then an anchor of another of its keys makes the blend start from
//!   those two anchors (`object.blend.options {id, starts}`). Double-click or Alt-click opens
//!   Blend Options (dialog `blendOptions`). Clicking empty canvas or pressing Escape starts over.
//!   A press on a widget of the selected blend drags it ([`crate::blendwidget`]).
//! - Mesh: click inside a filled path → `object.mesh.create {ids, at}` (1×1 mesh plus lines through
//!   the click); click inside a mesh or a mesh envelope → `object.mesh.addLine` (a gradient mesh's
//!   new point takes the current fill color in its own model, unless Shift); drag a mesh point,
//!   or a handle of the point last clicked → `object.mesh.movePoint` previews ([`MeshEdit`]);
//!   Shift-click mesh points to pick several (Shift-click a picked one to drop it): a drag of one
//!   moves them all (`object.mesh.movePoints`) and the arrow keys nudge them. Alt-click a mesh
//!   point → `object.mesh.deletePoint`. The anchors of a top object envelope's outline pick, drag
//!   and delete the same way; a click elsewhere on the envelope adds no line. Clicking a point
//!   selects its mesh or envelope, and Delete then removes the mesh lines through the picked points,
//!   or the picked anchors (`edit.clear`). On a gradient mesh the next solid fill color or
//!   Transparency panel opacity goes to just the picked points. Escape during a drag cancels it.

use craft_geom::Point;
use craft_geom::kurbo::{CubicBez, ParamCurveNearest};
use serde_json::json;
use vectorcraft_doc::hit::{HitOptions, hit_test, hit_test_visible, hits_without_own_effects};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::blendwidget::{self, BlendWidgetDrag};
use crate::drawn::on_canvas;
use crate::meshedit::{EditPoints, MeshEdit, MeshGrab, drawn_grid, grid_of, may_have_grid, moved_grid_at};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

const FEEDBACK: [u8; 3] = [0x4f, 0x9d, 0xff];

pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    match id {
        "blend" => Some(Box::new(BlendTool::default())),
        "mesh" => Some(Box::new(MeshTool::default())),
        _ => None,
    }
}

fn hit_top(cx: &ToolContext, p: Point) -> Option<(NodeId, NodeId)> {
    let h = hit_test(cx.doc, p, cx.hit_options())?;
    Some((h.top_object(cx.isolation), h.leaf))
}

/// The object a Mesh tool click at `p` acts on, as [`hit_top`] gives it: a selected mesh or envelope on
/// whose grid `p` lies counts there when effects of its own draw it elsewhere ([`moved_grid_at`]).
fn mesh_top(cx: &ToolContext, p: Point) -> Option<(NodeId, NodeId)> {
    let hit = hit_top(cx, p);
    let moved = moved_grid_at(cx.doc, cx.selection, p, cx.hit_options(), hit.map(|(_, leaf)| leaf), may_have_grid);
    moved.map(|id| (id, id)).or(hit)
}

/// Do effects of its own draw mesh or envelope `id` at `p`, off its grid? A click there has no place on
/// the grid for a line, so the Mesh tool selects the object (with Shift, adds it to the selection),
/// which shows the grid.
fn drawn_off_grid(cx: &ToolContext, id: NodeId, p: Point) -> bool {
    cx.doc.node(id).is_some_and(may_have_grid) && hits_without_own_effects(cx.doc, id, p, cx.hit_options()) == Some(false)
}

/// The dialog the Blend tool's double-click, Alt-click and toolbar button open.
const BLEND_OPTIONS: &str = "blendOptions";

/// What the Blend tool picks: an object and the anchor clicked, if any.
type Pick = (NodeId, Option<Start>);

/// The anchor a Blend tool click picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    /// An anchor of the object, counted through its paths and subpaths
    /// ([`vectorcraft_doc::blend::start_paths`]).
    Object(usize),
    /// An anchor of a blend's key object: the key's index and the anchor counted through that key.
    Key(usize, usize),
}

impl Start {
    /// The start `object.blend.make` takes for the picked object: a blend's keys keep their own.
    fn make_start(self) -> Option<usize> {
        match self {
            Start::Object(i) => Some(i),
            Start::Key(..) => None,
        }
    }
}

#[derive(Default)]
pub struct BlendTool {
    first: Option<Pick>,
    /// A blend was just made: the next click adds to the selected result.
    chained: bool,
    /// The existing blend just updated, independent of the current selection.
    continuation: Option<NodeId>,
    /// Picks and continuation when the button went down: a dropped press puts them back, unless
    /// the press picked an object or made or updated a blend.
    before_press: Option<(Option<Pick>, bool, Option<NodeId>)>,
    /// A press on a widget of the selected blend, and its drag.
    widget: Option<BlendWidgetDrag>,
}

/// The anchor of object `id` nearest `p`, within the click tolerance: on any of its paths (a
/// path, a compound path's members, the paths in a group) and any of their subpaths, counted as
/// [`vectorcraft_doc::blend::start_paths`] counts them. Hidden or locked paths, clipped-away
/// anchors and open interior anchors are not picked.
/// On a blend, the anchors are those of its key objects ([`Start::Key`]).
fn anchor_at(cx: &ToolContext, id: NodeId, p: Point) -> Option<Start> {
    let n = cx.doc.node(id)?;
    let tol = cx.tol(5.0);
    let opt = vectorcraft_doc::hit::HitOptions { outline: vectorcraft_doc::hit::object_outline(cx.doc, id, cx.hit_options()), ..cx.hit_options() };
    let clips = crate::builder::masks_around(cx.doc, id, cx.hit_options());
    // Type in a mask inside the object clips by its letters, as type in a mask around it does.
    let types: vectorcraft_doc::hit::TypeSource = (cx.doc, vectorcraft_effects::clip_outline);
    // The anchor of `n` nearest `p` and its distance, counted as `start_paths` counts them.
    let nearest = |n: &vectorcraft_doc::Node, transform: craft_geom::Affine| {
        vectorcraft_doc::blend::placed_start_points(n, opt, Some(types), transform, |a| (transform * a).distance(p) <= tol)
            .into_iter()
            .map(|(i, a)| (i, transform * a))
            .filter(|(_, a)| clips.contains_inclusive(*a))
            .map(|(i, a)| (i, a.distance(p)))
            .min_by(|x, y| x.1.total_cmp(&y.1))
    };
    let (start, d) = match &n.kind {
        NodeKind::Blend { children, spec } => {
            let transforms = vectorcraft_doc::blend::blend_key_transforms(children, spec);
            children
                .iter()
                .zip(transforms)
                .enumerate()
                .filter_map(|(k, (key, transform))| nearest(key, transform).map(|(i, d)| (Start::Key(k, i), d)))
                .min_by(|x, y| x.1.total_cmp(&y.1))?
        }
        _ => nearest(n, craft_geom::Affine::IDENTITY).map(|(i, d)| (Start::Object(i), d))?,
    };
    (d <= tol).then_some(start)
}

/// The object the Blend tool picks at `p` (the top object hit) and the anchor clicked.
fn pick(cx: &ToolContext, p: Point) -> Option<Pick> {
    let (top, _) = hit_top(cx, p)?;
    Some((top, anchor_at(cx, top, p)))
}

/// Where the anchor `start` of object `n` is.
fn start_point(n: &vectorcraft_doc::Node, start: Start) -> Option<Point> {
    match (start, &n.kind) {
        (Start::Object(i), _) => vectorcraft_doc::blend::start_point(n, i),
        (Start::Key(k, i), NodeKind::Blend { children, spec }) => {
            let point = vectorcraft_doc::blend::start_point(children.get(k)?, i)?;
            vectorcraft_doc::blend::blend_key_transforms(children, spec).get(k).map(|transform| *transform * point)
        }
        (Start::Key(..), _) => None,
    }
}

impl BlendTool {
    /// The object picked first: the clicked one, the blend just updated, or the blend just made.
    fn first(&self, cx: &ToolContext) -> Option<Pick> {
        self.first
            .or_else(|| {
                self.continuation.filter(|id| cx.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. }))).map(|id| (id, None))
            })
            .or_else(|| match cx.selection.objects.as_slice() {
                [b] if self.chained && cx.doc.node(*b).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. })) => Some((*b, None)),
                _ => None,
            })
    }
}

impl Tool for BlendTool {
    fn id(&self) -> &'static str {
        "blend"
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let options = |t: &mut Self| {
            (t.first, t.chained, t.before_press, t.continuation) = (None, false, None, None);
            vec![Action::Dialog(BLEND_OPTIONS.into(), json!({}))]
        };
        // A first pick whose object is no longer in the document (deleted, or undone away) is
        // dropped, so the click picks the object it hits as the new first pick.
        if self.first.is_some_and(|(a, _)| cx.doc.node(a).is_none()) {
            (self.first, self.chained, self.continuation) = (None, false, None);
        }
        // The selected blend's widgets take a press before the picks, and its drag.
        match (ev.kind, &mut self.widget) {
            (PointerKind::Drag, Some(d)) => return d.drag(cx, ev.pos),
            (PointerKind::Up, Some(_)) => return self.widget.take().map(BlendWidgetDrag::finish).unwrap_or_default(),
            (PointerKind::DoubleClick, _) if blendwidget::over_widget(cx, ev.pos) => return vec![],
            (PointerKind::Down, _) if !ev.mods.alt => {
                if let Some(d) = BlendWidgetDrag::hit(cx, ev) {
                    self.widget = Some(d);
                    return vec![];
                }
            }
            _ => {}
        }
        match ev.kind {
            PointerKind::DoubleClick => options(self),
            PointerKind::Down if ev.mods.alt => options(self),
            PointerKind::Down => {
                self.before_press = Some((self.first, self.chained, self.continuation));
                match (self.first(cx), pick(cx, ev.pos)) {
                    (_, None) => {
                        (self.first, self.chained, self.continuation) = (None, false, None);
                        vec![]
                    }
                    (None, Some((top, start))) => {
                        (self.first, self.before_press) = (Some((top, start)), None);
                        vec![Action::Exec("select.set".into(), json!({"ids": [top.0]}))]
                    }
                    (Some((a, sa)), Some((b, sb))) if a != b && cx.doc.node(a).is_some() => {
                        (self.first, self.chained, self.before_press, self.continuation) = (None, true, None, None);
                        let mut p = json!({"ids": [a.0, b.0]});
                        let (sa, sb) = (sa.and_then(Start::make_start), sb.and_then(Start::make_start));
                        if sa.is_some() || sb.is_some() {
                            p["starts"] = json!([sa, sb]);
                        }
                        vec![Action::Exec("object.blend.make".into(), p)]
                    }
                    // Anchors on two key objects of one blend: the blend starts from them.
                    (Some((a, Some(Start::Key(ka, sa)))), Some((b, Some(Start::Key(kb, sb))))) if a == b && ka != kb => {
                        // Continue this blend even if selection changed between the anchor clicks.
                        (self.first, self.chained, self.before_press, self.continuation) = (None, false, None, Some(a));
                        let mut starts = vec![None; ka.max(kb) + 1];
                        (starts[ka], starts[kb]) = (Some(sa), Some(sb));
                        vec![Action::Exec("object.blend.options".into(), json!({"id": a.0, "starts": starts}))]
                    }
                    // An anchor of one of the blend's key objects is picked in place of the blend.
                    (Some(_), Some(b @ (_, Some(Start::Key(..))))) => {
                        (self.first, self.before_press) = (Some(b), None);
                        vec![]
                    }
                    (Some(_), Some(_)) => vec![],
                }
            }
            PointerKind::Up => {
                self.before_press = None;
                vec![]
            }
            _ => vec![],
        }
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if let Some(d) = &self.widget {
            return d.overlays(cx);
        }
        let Some((id, start)) = self.first(cx) else { return vec![] };
        let Some(n) = cx.doc.node(id) else { return vec![] };
        let at = start.and_then(|s| start_point(n, s));
        let Some(p) = at.or_else(|| n.geometric_bounds().map(|b| b.center())) else { return vec![] };
        vec![Overlay::Anchor { p, color: FEEDBACK, filled: true, size: 6.0 }]
    }
    fn cursor(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Cursor {
        if self.widget.is_some() || blendwidget::over_widget(cx, p) {
            return Cursor::ArrowHollow;
        }
        match pick(cx, p) {
            Some((_, Some(_))) => Cursor::BlendAnchor,
            Some(_) => Cursor::BlendObject,
            None => Cursor::Blend,
        }
    }
    fn busy(&self) -> bool {
        self.first.is_some() || self.widget.is_some()
    }
    fn transforming(&self) -> bool {
        self.widget.as_ref().is_some_and(BlendWidgetDrag::adjusting)
    }
    /// The arrows while a blend widget is pressed: its value.
    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        self.widget.is_some() && matches!(key, ToolKey::Up | ToolKey::Down | ToolKey::Left | ToolKey::Right)
    }
    /// A first pick, or adding to the blend just made: Escape ends either.
    fn ends_on_escape(&self, cx: &ToolContext) -> bool {
        self.first(cx).is_some()
    }
    /// Escape drops the object picked first and stops adding to the blend just made, so the next
    /// click picks a new first object. The document and the selection stay as they are. While a
    /// blend widget is pressed, the arrows change its value and Escape cancels its drag instead.
    fn key(&mut self, cx: &ToolContext, key: crate::ToolKey, mods: Mods) -> Vec<Action> {
        if let Some(d) = &mut self.widget {
            return match key {
                ToolKey::Up | ToolKey::Down | ToolKey::Left | ToolKey::Right => d.step(cx, matches!(key, ToolKey::Up | ToolKey::Right), mods.shift),
                ToolKey::Escape => {
                    let began = d.adjusting();
                    self.widget = None;
                    if began { vec![Action::Cancel] } else { vec![] }
                }
                _ => vec![],
            };
        }
        if key == crate::ToolKey::Escape {
            (self.first, self.chained, self.before_press, self.continuation) = (None, false, None, None);
        }
        vec![]
    }
    /// A dropped press puts back the object picked first and the blend being added to as they
    /// were when the button went down, so the picks of earlier clicks stay. An object the press
    /// picked stays picked and selected, and a blend the press made stays made.
    fn drop_press(&mut self, _cx: &ToolContext) -> Vec<Action> {
        if let Some((first, chained, continuation)) = self.before_press.take() {
            (self.first, self.chained, self.continuation) = (first, chained, continuation);
        }
        // A dropped widget drag puts its value back.
        match self.widget.take() {
            Some(d) if d.adjusting() => vec![Action::Cancel],
            _ => vec![],
        }
    }
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        (self.first, self.chained, self.before_press, self.continuation) = (None, false, None, None);
        match self.widget.take() {
            Some(d) if d.adjusting() => vec![Action::Cancel],
            _ => vec![],
        }
    }
    /// Choosing the Blend tool again finishes the blend: it drops the object picked first and
    /// stops adding to the blend just made, so the next click picks a new first object. The
    /// document and the selection stay as they are.
    fn chosen_again(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.deactivate(cx)
    }
    /// An edit, Undo or Redo made outside the tool drops the object picked first and stops adding to
    /// the blend just made, so the next click picks a new first object.
    fn history_moved(&mut self) {
        (self.first, self.chained, self.before_press, self.continuation) = (None, false, None, None);
    }
}

pub struct MeshTool {
    edit: MeshEdit,
    slide: Option<SlidePress>,
}

impl Default for MeshTool {
    fn default() -> Self {
        Self { edit: MeshEdit::for_mesh_tool(), slide: None }
    }
}

/// Shift is captured at the press. A click still toggles selection; a real drag locks one of
/// the initial mesh lines. Only the four adjacent curves are retained, not a copy of the grid.
/// `lines` holds the row's and the column's curves before and after the point; a line the point
/// ends has only one of them.
struct SlidePress {
    grab: MeshGrab,
    start: Point,
    lines: [[Option<CubicBez>; 2]; 2],
    along_row: Option<bool>,
    started: bool,
    refused: bool,
    supported: bool,
    /// The mesh's rows and columns at the press.
    size: Option<(u32, u32)>,
}

impl SlidePress {
    fn new(cx: &ToolContext, grab: MeshGrab, start: Point) -> Option<Self> {
        if grab.handle.is_some() {
            return None;
        }
        let node = cx.doc.node(grab.id)?;
        // The lines where the canvas draws them, as the pointer is.
        let drawn = if matches!(node.kind, NodeKind::Mesh(_)) { drawn_grid(cx.doc, grab.id) } else { None };
        let (lines, supported) = match drawn.as_deref() {
            Some(mesh) if mesh.is_valid() && grab.index < mesh.points.len() => {
                let (r, c) = (grab.index / (mesh.cols as usize + 1), grab.index % (mesh.cols as usize + 1));
                let row = [(c > 0).then(|| mesh.edge_u(r, c - 1)), (c < mesh.cols as usize).then(|| mesh.edge_u(r, c))];
                let column = [(r > 0).then(|| mesh.edge_v(r - 1, c)), (r < mesh.rows as usize).then(|| mesh.edge_v(r, c))];
                ([row, column], true)
            }
            _ => ([[None; 2]; 2], false),
        };
        let size = Self::size_of(cx, grab.id);
        Some(Self { grab, start, lines, along_row: None, started: false, refused: false, supported, size })
    }

    /// The rows and columns of the gradient mesh `id`, if it is one.
    fn size_of(cx: &ToolContext, id: NodeId) -> Option<(u32, u32)> {
        match cx.doc.node(id).map(|n| &n.kind) {
            Some(NodeKind::Mesh(mesh)) => Some((mesh.rows, mesh.cols)),
            _ => None,
        }
    }

    /// Whether an edit made outside the tool added or removed mesh lines (or the mesh) since the
    /// press, so the point's index may now name another point.
    fn renumbered(&self, cx: &ToolContext) -> bool {
        Self::size_of(cx, self.grab.id) != self.size
    }
}

impl MeshTool {
    fn slide_to(&mut self, cx: &ToolContext, p: Point) -> Option<Vec<Action>> {
        let slide = self.slide.as_mut()?;
        if slide.refused || (!slide.started && p.distance(slide.start) < cx.tol(3.0)) {
            return Some(vec![]);
        }
        // A slide under way ends when an outside edit renumbered the mesh's points: its index
        // could now move another point.
        if slide.started && slide.renumbered(cx) {
            slide.refused = true;
            return Some(self.edit.cancel().unwrap_or_default());
        }
        if !slide.supported {
            slide.refused = true;
            return Some(vec![Action::Status("Mesh line sliding requires a valid gradient mesh; envelopes are not supported".into())]);
        }
        if !self.edit.alone_for_slide(slide.grab.id, slide.grab.index) {
            slide.refused = true;
            return Some(vec![Action::Status("Mesh line sliding requires a single picked point".into())]);
        }
        let mut out = vec![];
        if !slide.started {
            // The nearer line is chosen from every line through the point; a line the point ends
            // is then refused rather than passed over for the other one.
            let nearest = slide
                .lines
                .iter()
                .enumerate()
                .filter(|(_, curves)| curves.iter().any(Option::is_some))
                .map(|(i, curves)| {
                    let distance = curves.iter().flatten().map(|c| c.nearest(p, 1e-9).distance_sq).fold(f64::INFINITY, f64::min);
                    (i, distance)
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .filter(|(i, _)| slide.lines[*i].iter().all(Option::is_some))
                .map(|(i, distance)| (i == 0, distance));
            let Some((along_row, _)) = nearest else {
                slide.refused = true;
                return Some(vec![Action::Status("A mesh line endpoint cannot be slid internally".into())]);
            };
            slide.along_row = Some(along_row);
            slide.started = true;
            let _ = self.edit.press(cx, &[slide.grab.id], slide.grab, slide.start, false);
            out.push(Action::Begin("Slide Mesh Point".into()));
        }
        let params = json!({
            "id": slide.grab.id.0, "index": slide.grab.index, "x": p.x, "y": p.y,
            "line": if slide.along_row == Some(true) { "row" } else { "column" }
        });
        out.push(Action::Preview("object.mesh.slidePoint".into(), on_canvas(cx, [slide.grab.id], params)));
        Some(out)
    }

    /// Meshes (gradient meshes and envelopes, a top object's outline included) to consider for point
    /// hits: selected ones first, then any in the document, in isolation mode any in the isolated
    /// object.
    fn meshes(cx: &ToolContext) -> Vec<NodeId> {
        let mut v: Vec<NodeId> = cx.selection.objects.iter().copied().filter(|id| cx.doc.node(*id).is_some_and(EditPoints::may_be_on)).collect();
        let mut rest = vec![];
        cx.doc.walk(|n| {
            if EditPoints::may_be_on(n) {
                rest.push(n.id);
            }
        });
        // Keep the direct scan for small lists. Large lists keep their ordering in `v` while
        // membership checks use a set instead of scanning all earlier mesh candidates.
        if v.len() + rest.len() <= 32 {
            for id in rest.into_iter().rev() {
                if !v.contains(&id) {
                    v.push(id);
                }
            }
        } else {
            let mut seen = std::collections::HashSet::with_capacity(v.len() + rest.len());
            seen.extend(v.iter().copied());
            v.extend(rest.into_iter().rev().filter(|id| seen.insert(*id)));
        }
        let editable = cx.editable_in_isolation();
        v.retain(|id| editable(*id));
        v
    }

    /// The point or handle under `p` among `meshes` ([`Self::meshes`]). The points of an unselected mesh
    /// that effects of its own reshape count only where the mesh is the object drawn under `p`: away from
    /// there nothing shows them.
    fn grab_at(&self, cx: &ToolContext, meshes: &[NodeId], p: Point) -> Option<MeshGrab> {
        // Object Selection by Path Only does not keep the points inside a mesh from being picked.
        let opt = HitOptions { path_only: false, ..cx.hit_options() };
        // Found once for all the meshes with a point there. A locked object in front covers them too, but
        // in isolation mode the art outside the isolated object does not.
        let drawn_at = if cx.isolation.is_some() { hit_test } else { hit_test_visible };
        let drawn = std::cell::OnceCell::new();
        self.edit.hit_shown(cx, meshes, p, &|id| {
            cx.selection.contains(id)
                || hits_without_own_effects(cx.doc, id, p, opt).is_none()
                || *drawn.get_or_init(|| drawn_at(cx.doc, p, opt).map(|h| h.leaf)) == Some(id)
        })
    }

    /// An arrow key's nudge of the picked points.
    fn nudge(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Option<Vec<Action>> {
        self.edit.nudge(cx, key, mods, &cx.editable_in_isolation())
    }
}

impl Tool for MeshTool {
    fn id(&self) -> &'static str {
        "mesh"
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        match ev.kind {
            PointerKind::Down => {
                let meshes = Self::meshes(cx);
                if let Some(g) = self.grab_at(cx, &meshes, p) {
                    if ev.mods.alt && g.handle.is_none() {
                        self.edit.unfocus();
                        return vec![Action::Exec("object.mesh.deletePoint".into(), json!({"id": g.id.0, "index": g.index}))];
                    }
                    // A point is picked for Delete, and a gradient mesh's for the next fill color too,
                    // so the mesh or envelope is what gets selected (with Shift, added to the
                    // selection).
                    let mut out = vec![];
                    if ev.mods.shift && !cx.selection.contains(g.id) {
                        out.push(Action::Exec("select.add".into(), json!({"ids": [g.id.0]})));
                    }
                    if ev.mods.shift {
                        self.slide = SlidePress::new(cx, g, p);
                        if self.slide.is_some() {
                            return out;
                        }
                    }
                    let press = self.edit.press(cx, &meshes, g, p, ev.mods.shift);
                    if !ev.mods.shift {
                        let mut dragged = self.edit.dragged_meshes();
                        if dragged.is_empty() {
                            dragged.push(g.id);
                        }
                        if dragged.len() != cx.selection.objects.len() || dragged.iter().any(|id| !cx.selection.contains(*id)) {
                            self.edit.set_joins_selection(false);
                            let ids: Vec<_> = dragged.into_iter().map(|id| id.0).collect();
                            out.push(Action::Exec("select.set".into(), json!({"ids": ids})));
                        }
                    }
                    out.extend(press);
                    return out;
                }
                self.edit.unfocus();
                let Some((top, leaf)) = mesh_top(cx, p) else { return vec![] };
                if drawn_off_grid(cx, leaf, p) {
                    if cx.selection.contains(leaf) {
                        return vec![];
                    }
                    let select = if ev.mods.shift { "select.add" } else { "select.set" };
                    return vec![Action::Exec(select.into(), json!({"ids": [leaf.0]}))];
                }
                // A click that hits an edge from just outside adds the lines at the edge.
                let tol = cx.hit_options().tol;
                for id in [leaf, top] {
                    // The commands take the point where the object is stored. `object.mesh.addLine`
                    // keeps a turned key where it is drawn, and a new mesh keeps the object's bounds.
                    let p = crate::direct::to_stored(cx, id) * p;
                    match cx.doc.node(id).map(|n| &n.kind) {
                        Some(NodeKind::Mesh(_)) => {
                            let mut params = json!({"id": id.0, "x": p.x, "y": p.y, "tolerance": tol});
                            if !ev.mods.shift {
                                crate::params::add_point_paint(&mut params, cx.doc, &cx.paint.fill);
                            }
                            return vec![Action::Exec("object.mesh.addLine".into(), params)];
                        }
                        Some(NodeKind::Envelope { .. }) if cx.doc.node(id).and_then(grid_of).is_some() => {
                            return vec![Action::Exec("object.mesh.addLine".into(), json!({"id": id.0, "x": p.x, "y": p.y, "tolerance": tol}))];
                        }
                        Some(NodeKind::Path { guide: false, .. }) | Some(NodeKind::Compound { .. }) => {
                            return vec![Action::Exec("object.mesh.create".into(), json!({"ids": [id.0], "at": [p.x, p.y], "tolerance": tol}))];
                        }
                        _ => {}
                    }
                }
                vec![]
            }
            PointerKind::Drag => self.slide_to(cx, p).or_else(|| self.edit.drag_to(cx, p, ev.mods.alt)).unwrap_or_default(),
            PointerKind::Up => {
                if let Some(slide) = self.slide.take() {
                    // A refused press may have come during an earlier slide, which the release commits.
                    if slide.refused {
                        return self.edit.release().unwrap_or_default();
                    }
                    if slide.started && slide.renumbered(cx) {
                        return self.edit.cancel().unwrap_or_default();
                    }
                    if !slide.started {
                        let id = slide.grab.id;
                        let had_picks = self.edit.picks(id);
                        let mut out = self.edit.press(cx, &Self::meshes(cx), slide.grab, slide.start, true);
                        out.extend(self.edit.release().unwrap_or_default());
                        if had_picks && !self.edit.picks(id) && cx.selection.contains(id) {
                            out.push(Action::Exec("select.toggle".into(), json!({"id": id.0})));
                        }
                        return out;
                    }
                }
                self.edit.release().unwrap_or_default()
            }
            _ => vec![],
        }
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out = vec![];
        let editable = cx.editable_in_isolation();
        for id in cx.selection.objects.iter().filter(|id| editable(**id)) {
            if cx.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Mesh(_)))
                && let Some(m) = drawn_grid(cx.doc, *id)
            {
                out.push(Overlay::Path { path: m.lines().to_bezpath(), color: FEEDBACK, width: 1.0, dashed: false });
                for q in &m.points {
                    out.push(Overlay::Anchor { p: q.p, color: FEEDBACK, filled: false, size: 5.0 });
                }
            }
        }
        out.extend(self.edit.overlays(cx, &editable));
        out
    }
    fn cursor(&self, cx: &ToolContext, p: Point, mods: Mods) -> Cursor {
        match self.grab_at(cx, &Self::meshes(cx), p) {
            Some(g) if mods.alt && g.handle.is_none() => Cursor::PenDelete,
            Some(_) => Cursor::Move,
            None => Cursor::MeshAdd,
        }
    }
    fn options(&self) -> serde_json::Value {
        self.edit.options()
    }
    fn mesh_point_selection(&self) -> Option<&crate::meshedit::MeshPointSelection> {
        Some(self.edit.selection())
    }
    fn keep_mesh_points(&mut self, picked: crate::meshedit::MeshPointSelection) {
        self.edit.keep(picked);
    }
    fn mesh_points_join_selection(&self) -> bool {
        self.edit.joins_selection()
    }
    fn set_mesh_points_join_selection(&mut self, join: bool) {
        self.edit.set_joins_selection(join);
    }
    /// Pick the gradient mesh points the tool chosen before held (`meshPoints`).
    fn set_option(&mut self, key: &str, value: &serde_json::Value) {
        if key == "meshPoints" {
            self.edit.set_options(value);
        }
    }
    fn busy(&self) -> bool {
        self.slide.is_some() || self.edit.dragging()
    }
    fn dragged_meshes(&self) -> Vec<NodeId> {
        self.edit.dragged_meshes()
    }
    /// Escape during a drag of a mesh point or handle cancels it: the point goes back and the
    /// release does nothing. The arrow keys nudge the picked points.
    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        if key != ToolKey::Escape {
            if self.slide.is_some() {
                return vec![];
            }
            return self.nudge(cx, key, mods).unwrap_or_default();
        }
        self.slide = None;
        self.edit.cancel().unwrap_or_default()
    }
    /// An edit made outside the tool may change the grid a Shift-press captured, so a press that has
    /// not begun its slide is dropped. A drag already under way stays on: the engine keeps its
    /// interaction, so the release still commits it and Escape still cancels it. The engine ends the
    /// interaction of a drag whose mesh gained or lost lines, so its release, or a change of tool,
    /// commits nothing.
    fn history_moved(&mut self) {
        if self.slide.as_ref().is_some_and(|s| !s.started) {
            self.slide = None;
        }
    }
    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        self.nudge(cx, key, Mods::default()).is_some()
    }
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.slide = None;
        self.edit.unfocus();
        self.edit.release().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::{Document, Node, Selection};

    #[test]
    fn retained_mesh_picks_follow_isolation_for_nudges_and_overlays() {
        let mut d = Document::new(500.0, 500.0);
        let layer = d.layers[0].id;
        let id = d.alloc_id();
        let grid = vectorcraft_doc::GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| {
            vectorcraft_color::Color::WHITE
        });
        d.insert(Some(layer), 0, Node::new(id, NodeKind::Mesh(grid))).unwrap();
        let other = d.alloc_id();
        let mut other_node = d.node(id).unwrap().clone();
        other_node.id = other;
        d.insert(Some(d.layers[0].id), 1, other_node).unwrap();
        let mut s = Selection::default();
        s.set([id]);
        let p = paint();
        let mut t = MeshTool::default();
        let c = cx(&d, &s, &p);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 100.0, 100.0));
        for scope in [None, Some(id), Some(other)] {
            let mut c = cx(&d, &s, &p);
            c.isolation = scope;
            let allowed = scope != Some(other);
            assert_eq!(t.claims_key(&c, ToolKey::Right), allowed);
            assert_eq!(!t.key(&c, ToolKey::Right, Mods::default()).is_empty(), allowed);
            assert_eq!(!t.overlays(&c).is_empty(), allowed);
        }
        d.remove(id).unwrap();
        let c = cx(&d, &s, &p);
        assert!(!t.claims_key(&c, ToolKey::Right));
        assert!(t.key(&c, ToolKey::Right, Mods::default()).is_empty());
        assert!(t.overlays(&c).is_empty());
    }

    #[test]
    fn blend_tool_two_clicks_make_blend() {
        let (mut d, a) = doc_with_rect();
        let l = d.layers[0].id;
        let b = d.alloc_id();
        let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(300.0, 100.0, 350.0, 150.0));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(b, r, vectorcraft_doc::Appearance::default_art())).unwrap();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = create("blend").unwrap();
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 320.0, 120.0));
        assert_eq!(acts, vec![Action::Exec("object.blend.make".into(), json!({"ids": [a.0, b.0]}))]);
    }

    /// Choosing the Blend tool again drops the object picked first and stops adding to the blend
    /// just made: the next click is a new first pick. The Mesh tool keeps its state.
    #[test]
    fn choosing_the_blend_tool_again_finishes_the_blend() {
        let (mut d, a) = doc_with_rect();
        let l = d.layers[0].id;
        let (b, g) = (d.alloc_id(), d.alloc_id());
        let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(300.0, 100.0, 350.0, 150.0));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(b, r, vectorcraft_doc::Appearance::default_art())).unwrap();
        let (k1, k2) = (d.alloc_id(), d.alloc_id());
        let key = |id: NodeId, x: f64| {
            let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 300.0, x + 20.0, 320.0));
            std::sync::Arc::new(vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art()))
        };
        let blend = vectorcraft_doc::Node::new(g, NodeKind::Blend { children: vec![key(k1, 0.0), key(k2, 100.0)], spec: Default::default() });
        d.insert(Some(l), 2, blend).unwrap();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let picks = |id: NodeId| vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))];
        let down = |x: f64, y: f64| PointerEvent::new(PointerKind::Down, x, y);
        let mut t = BlendTool::default();
        assert_eq!(t.pointer(&c, &down(150.0, 150.0)), picks(a));
        assert!(t.busy());
        assert!(t.chosen_again(&c).is_empty(), "choosing the tool again changes nothing in the document");
        assert!(!t.busy() && t.first(&c).is_none() && t.overlays(&c).is_empty(), "and drops the pick");
        assert_eq!(t.pointer(&c, &down(320.0, 120.0)), picks(b), "b is picked first");
        // After a blend is made, the next click no longer adds to it.
        let mut s = Selection::default();
        s.set([g]);
        let c = cx(&d, &s, &p);
        let mut t = BlendTool { first: None, chained: true, ..Default::default() };
        assert!(t.first(&c).is_some());
        assert!(t.chosen_again(&c).is_empty());
        assert!(t.first(&c).is_none(), "choosing the tool again ends adding to the blend just made");
        assert_eq!(t.pointer(&c, &down(150.0, 150.0)), picks(a));
        // Other tools keep their state: the default does nothing.
        assert!(create("mesh").unwrap().chosen_again(&c).is_empty());
    }

    #[test]
    fn resetting_blend_during_a_press_survives_its_drop() {
        let (d, a) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        for reset in 0..3 {
            let mut t = BlendTool { first: Some((a, None)), chained: true, ..Default::default() };
            assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 450.0, 450.0)).is_empty());
            match reset {
                0 => assert!(t.key(&c, ToolKey::Escape, Mods::default()).is_empty()),
                1 => assert!(t.chosen_again(&c).is_empty()),
                _ => assert_eq!(
                    t.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, 450.0, 450.0)),
                    vec![Action::Dialog(BLEND_OPTIONS.into(), json!({}))],
                ),
            }
            assert!(t.drop_press(&c).is_empty());
            assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 450.0, 450.0)).is_empty());
            assert_eq!((t.first, t.chained), (None, false));
        }
    }

    #[test]
    fn blend_tool_picks_again_when_its_first_pick_is_gone() {
        let (mut d, a) = doc_with_rect();
        let l = d.layers[0].id;
        let (b, e) = (d.alloc_id(), d.alloc_id());
        for (id, y) in [(b, 100.0), (e, 300.0)] {
            let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(300.0, y, 350.0, y + 50.0));
            d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art())).unwrap();
        }
        let (s, p) = (Selection::default(), paint());
        let mut t = BlendTool::default();
        t.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        // The first pick is deleted (or undone away) while the tool waits for the second click.
        d.remove(a).unwrap();
        let c = cx(&d, &s, &p);
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 320.0, 120.0));
        assert_eq!(acts, vec![Action::Exec("select.set".into(), json!({"ids": [b.0]}))], "the click picks b first");
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 320.0, 320.0));
        assert_eq!(acts, vec![Action::Exec("object.blend.make".into(), json!({"ids": [b.0, e.0]}))]);
        // After a blend is made, a click while the selected blend is gone picks the object it hits.
        let mut s = Selection::default();
        s.set([NodeId(9999)]);
        let mut t = BlendTool { first: None, chained: true, ..Default::default() };
        let acts = t.pointer(&cx(&d, &s, &p), &PointerEvent::new(PointerKind::Down, 320.0, 120.0));
        assert_eq!(acts, vec![Action::Exec("select.set".into(), json!({"ids": [b.0]}))]);
    }

    #[test]
    fn blend_tool_anchor_clicks_and_options() {
        let (mut d, a) = doc_with_rect();
        let l = d.layers[0].id;
        let b = d.alloc_id();
        let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(300.0, 100.0, 350.0, 150.0));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(b, r, vectorcraft_doc::Appearance::default_art())).unwrap();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = create("blend").unwrap();
        // Over an anchor, over an object, away from art.
        assert_eq!(t.cursor(&c, Point::new(100.0, 100.0), Mods::default()), Cursor::BlendAnchor);
        assert_eq!(t.cursor(&c, Point::new(150.0, 150.0), Mods::default()), Cursor::BlendObject);
        assert_eq!(t.cursor(&c, Point::new(250.0, 400.0), Mods::default()), Cursor::Blend);
        // The rectangle's first anchor is its top left, b's third its bottom right.
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 101.0, 99.0));
        assert!(t.busy());
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 350.0, 150.0));
        assert_eq!(acts, vec![Action::Exec("object.blend.make".into(), json!({"ids": [a.0, b.0], "starts": [0, 2]}))]);
        // Alt-click and double-click open Blend Options.
        let alt = Mods { alt: true, ..Default::default() };
        assert_eq!(
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, 10.0, 10.0).with_mods(alt)),
            vec![Action::Dialog("blendOptions".into(), json!({}))]
        );
        assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::DoubleClick, 10.0, 10.0)), vec![Action::Dialog("blendOptions".into(), json!({}))]);
    }

    /// An anchor click reaches a path in a group, a compound path's later member and a path's later
    /// subpath: the start counts the anchors before it (each square has 4), and the feedback
    /// marks the clicked anchor.
    #[test]
    fn blend_tool_anchor_clicks_reach_nested_paths() {
        use craft_geom::{PathData, Rect, shapes::rectangle};
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node};
        let square = |x: f64| rectangle(Rect::new(x, 300.0, x + 50.0, 350.0));
        let leaf = |id: NodeId, x: f64| Arc::new(Node::path(id, square(x), Appearance::default_art()));
        let two = |x: f64| PathData::new(square(x).subpaths.into_iter().chain(square(x + 100.0).subpaths).collect());
        type Make<'a> = &'a dyn Fn(&mut vectorcraft_doc::Document, NodeId) -> Node;
        let kinds: [Make; 3] = [
            &|d, id| Node::new(id, NodeKind::Group { children: vec![leaf(d.alloc_id(), 0.0), leaf(d.alloc_id(), 100.0)], clip: false }),
            &|d, id| {
                Node::new(id, NodeKind::Compound { children: vec![leaf(d.alloc_id(), 0.0), leaf(d.alloc_id(), 100.0)], rule: Default::default() })
            },
            &|_, id| Node::path(id, two(0.0), Appearance::default_art()),
        ];
        for make in kinds {
            let (mut d, a) = doc_with_rect();
            let l = d.layers[0].id;
            let k = d.alloc_id();
            let key = make(&mut d, k);
            d.insert(Some(l), 1, key).unwrap();
            let (s, p) = (Selection::default(), paint());
            let c = cx(&d, &s, &p);
            let mut t = BlendTool::default();
            // The later square's top left, then a's bottom right.
            assert_eq!(t.cursor(&c, Point::new(100.0, 300.0), Mods::default()), Cursor::BlendAnchor);
            assert_eq!(
                t.pointer(&c, &PointerEvent::new(PointerKind::Down, 101.0, 299.0)),
                vec![Action::Exec("select.set".into(), json!({"ids": [k.0]}))]
            );
            assert!(matches!(t.overlays(&c).as_slice(), [Overlay::Anchor { p, .. }] if *p == Point::new(100.0, 300.0)));
            let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 200.0));
            assert_eq!(acts, vec![Action::Exec("object.blend.make".into(), json!({"ids": [k.0, a.0], "starts": [4, 2]}))]);
        }
    }

    /// Anchors on two key objects of a blend set where that blend starts on each; a key's anchor
    /// followed by another object adds the object, and the keys keep their own starts.
    #[test]
    fn blend_tool_anchor_clicks_on_a_blends_keys_set_its_starts() {
        use craft_geom::{Rect, shapes::rectangle};
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node};
        let leaf = |id: NodeId, x: f64| Arc::new(Node::path(id, rectangle(Rect::new(x, 300.0, x + 50.0, 350.0)), Appearance::default_art()));
        let (mut d, a) = doc_with_rect();
        let l = d.layers[0].id;
        let (g, k1, k2) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let blend = Node::new(g, NodeKind::Blend { children: vec![leaf(k1, 0.0), leaf(k2, 300.0)], spec: Default::default() });
        d.insert(Some(l), 1, blend).unwrap();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let down = |x: f64, y: f64| PointerEvent::new(PointerKind::Down, x, y);
        let marker = |t: &BlendTool| match t.overlays(&c).as_slice() {
            [Overlay::Anchor { p, .. }] => Some(*p),
            _ => None,
        };
        // The second key's top left shows the anchor pointer; the blend's middle does not.
        assert_eq!(BlendTool::default().cursor(&c, Point::new(300.0, 300.0), Mods::default()), Cursor::BlendAnchor);
        let mut t = BlendTool::default();
        assert_eq!(t.pointer(&c, &down(1.0, 301.0)), vec![Action::Exec("select.set".into(), json!({"ids": [g.0]}))]);
        assert_eq!(marker(&t), Some(Point::new(0.0, 300.0)), "the marker sits on the first key's top left");
        // Another anchor of the same key picks that one instead.
        assert!(t.pointer(&c, &down(50.0, 350.0)).is_empty());
        assert_eq!(marker(&t), Some(Point::new(50.0, 350.0)));
        // The second key's top left: the blend starts from the two anchors.
        let acts = t.pointer(&c, &down(300.0, 300.0));
        assert_eq!(acts, vec![Action::Exec("object.blend.options".into(), json!({"id": g.0, "starts": [2, 0]}))]);
        assert_eq!(t.first(&c), Some((g, None)), "the updated blend remains the continuation target");
        // A key's anchor and then another object: the object joins the blend, without the key's anchor.
        let mut t = BlendTool::default();
        t.pointer(&c, &down(300.0, 300.0));
        let acts = t.pointer(&c, &down(200.0, 200.0));
        assert_eq!(acts, vec![Action::Exec("object.blend.make".into(), json!({"ids": [g.0, a.0], "starts": [null, 2]}))]);
        // An object's anchor and then a key's anchor: the blend is added with its keys' own starts.
        let mut t = BlendTool::default();
        t.pointer(&c, &down(100.0, 100.0));
        let acts = t.pointer(&c, &down(300.0, 300.0));
        assert_eq!(acts, vec![Action::Exec("object.blend.make".into(), json!({"ids": [a.0, g.0], "starts": [0, null]}))]);
        // Inside a key, away from its anchors, the blend is picked as before.
        let mut t = BlendTool::default();
        t.pointer(&c, &down(25.0, 325.0));
        assert_eq!(t.first, Some((g, None)));
    }

    #[test]
    fn blend_tool_picks_and_marks_path_oriented_keys_at_their_displayed_anchors() {
        use craft_geom::{Rect, shapes::rectangle};
        use std::sync::Arc;
        use vectorcraft_doc::live::{BlendOrientation, BlendSpacing, BlendSpec};
        use vectorcraft_doc::{Appearance, Node};

        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let (g, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let key = |id, x| Arc::new(Node::path(id, rectangle(Rect::new(x, x, x + 40.0, x + 40.0)), Appearance::default_art()));
        let keys = vec![key(a, 0.0), key(b, 200.0)];
        // Right from the first key's center and then down to the second's: Align to Path turns the
        // second key a quarter turn, so its anchors are displayed away from where they are stored.
        let corner = [Point::new(20.0, 20.0), Point::new(220.0, 20.0), Point::new(220.0, 220.0)];
        let spine = Some(craft_geom::PathData::single(craft_geom::SubPath::polyline(&corner, false)));
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(1),
            orientation: BlendOrientation::AlignToPath,
            spine,
            key_anchors: vec![0, 2],
            ..Default::default()
        };
        let drawn = vectorcraft_doc::blend::blend_expand(&keys, &spec);
        let first = vectorcraft_doc::blend::start_point(&drawn[0], 0).unwrap();
        let last = vectorcraft_doc::blend::start_point(drawn.last().unwrap(), 2).unwrap();
        assert!(last.distance(vectorcraft_doc::blend::start_point(&keys[1], 2).unwrap()) > 5.0);
        d.insert(Some(l), 1, Node::new(g, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = BlendTool::default();
        assert_eq!(t.cursor(&c, first, Mods::default()), Cursor::BlendAnchor);
        assert_eq!(
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, first.x, first.y)),
            vec![Action::Exec("select.set".into(), json!({"ids": [g.0]}))]
        );
        assert!(t.overlays(&c).iter().any(|overlay| matches!(overlay, Overlay::Anchor { p, .. } if p.distance(first) < 1e-6)));
        assert_eq!(
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, last.x, last.y)),
            vec![Action::Exec("object.blend.options".into(), json!({"id": g.0, "starts": [0, 2]}))]
        );
    }

    #[test]
    fn blend_tool_rejects_clipped_key_anchors_and_keeps_visible_indices() {
        use craft_geom::{Rect, shapes::rectangle};
        use std::sync::Arc;
        use vectorcraft_doc::live::{BlendOrientation, BlendSpacing, BlendSpec};
        use vectorcraft_doc::{Appearance, Node};

        for orientation in [BlendOrientation::AlignToPage, BlendOrientation::AlignToPath] {
            let (mut d, _) = doc_with_rect();
            let layer = d.layers[0].id;
            let g = d.alloc_id();
            let mut leaf = |rect| Arc::new(Node::path(d.alloc_id(), rectangle(rect), Appearance::default_art()));
            let mask = leaf(Rect::new(0.0, 0.0, 10.0, 10.0));
            let art = leaf(Rect::new(5.0, 5.0, 50.0, 50.0));
            let other = leaf(Rect::new(45.0, 45.0, 85.0, 85.0));
            let key = Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children: vec![mask, art], clip: true }));
            let keys = vec![key, other];
            let spec = BlendSpec { orientation, spacing: BlendSpacing::Steps(1), ..Default::default() };
            let transforms = vectorcraft_doc::blend::blend_key_transforms(&keys, &spec);
            let hidden = transforms[0] * Point::new(50.0, 50.0);
            let visible = transforms[0] * Point::new(5.0, 5.0);
            let last = transforms[1] * Point::new(85.0, 85.0);
            d.insert(Some(layer), 1, Node::new(g, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
            let (selection, paint) = (Selection::default(), paint());
            let c = cx(&d, &selection, &paint);
            assert_ne!(anchor_at(&c, g, hidden), Some(Start::Key(0, 6)), "clipped art cannot supply a start");
            assert_eq!(anchor_at(&c, g, visible), Some(Start::Key(0, 4)), "filtering must preserve the stored index");
            let mut t = BlendTool::default();
            t.pointer(&c, &PointerEvent::new(PointerKind::Down, visible.x, visible.y));
            assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Anchor { p, .. } if p.distance(visible) < 1e-6)));
            assert_eq!(
                t.pointer(&c, &PointerEvent::new(PointerKind::Down, last.x, last.y)),
                vec![Action::Exec("object.blend.options".into(), json!({"id": g.0, "starts": [4, 2]}))]
            );
            if orientation == BlendOrientation::AlignToPage {
                let mut t = BlendTool::default();
                assert_eq!(t.cursor(&c, hidden, Mods::default()), Cursor::BlendObject);
                t.pointer(&c, &PointerEvent::new(PointerKind::Down, hidden.x, hidden.y));
                assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, last.x, last.y)).is_empty());
            }
        }
    }

    #[test]
    fn blend_anchor_picking_includes_internal_and_outer_mask_boundaries() {
        use craft_geom::{Rect, shapes::rectangle};
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node};

        for internal in [false, true] {
            let (mut d, _) = doc_with_rect();
            let layer = d.layers[0].id;
            let (group, blend) = (d.alloc_id(), d.alloc_id());
            let mut leaf = |r| Arc::new(Node::path(d.alloc_id(), rectangle(r), Appearance::default_art()));
            let mut mask = leaf(Rect::new(0.0, 300.0, 100.0, 400.0));
            // A stroke of the mask would be drawn over the art and take the clicks on it.
            Arc::make_mut(&mut mask).appearance = Appearance::default().into();
            let art = leaf(Rect::new(50.0, 350.0, 100.0, 400.0));
            let other = leaf(Rect::new(200.0, 350.0, 250.0, 400.0));
            let node = if internal {
                let key = Arc::new(Node::new(group, NodeKind::Group { children: vec![mask, art], clip: true }));
                Node::new(blend, NodeKind::Blend { children: vec![key, other], spec: Default::default() })
            } else {
                let b = Arc::new(Node::new(blend, NodeKind::Blend { children: vec![art, other], spec: Default::default() }));
                Node::new(group, NodeKind::Group { children: vec![mask, b], clip: true })
            };
            d.insert(Some(layer), 1, node).unwrap();
            let (selection, paint) = (Selection::default(), paint());
            let mut c = cx(&d, &selection, &paint);
            if !internal {
                c.isolation = Some(group);
            }
            let offset = if internal { 4 } else { 0 };
            for (i, p) in [(1, Point::new(99.0, 351.0)), (2, Point::new(99.0, 399.0)), (3, Point::new(51.0, 399.0))] {
                // The mask itself supplies the same corner before the artwork does.
                let index = if internal && i == 2 { 2 } else { offset + i };
                assert_eq!(anchor_at(&c, blend, p), Some(Start::Key(0, index)), "inward pointer can pick boundary anchor, internal={internal}");
                let mut tool = BlendTool::default();
                assert_eq!(tool.cursor(&c, p, Mods::default()), Cursor::BlendAnchor);
                tool.pointer(&c, &PointerEvent::new(PointerKind::Down, p.x, p.y));
                assert!(tool.overlays(&c).iter().any(|o| matches!(o, Overlay::Anchor { p: a, .. } if a.distance(p) < 2.0)));
            }
        }
    }

    #[test]
    fn blend_internal_masks_follow_layer_preview_and_isolation() {
        use std::sync::Arc;
        use vectorcraft_doc::{
            Node,
            live::{BlendOrientation, BlendSpec},
        };

        for orientation in [None, Some(BlendOrientation::AlignToPage), Some(BlendOrientation::AlignToPath)] {
            let (mut d, group, _) = doc_with_moved_clip_region();
            let layer = d.layers[0].id;
            let (id, transform) = if let Some(orientation) = orientation {
                let key = d.remove(group).unwrap();
                let other = Arc::new(Node::path(
                    d.alloc_id(),
                    craft_geom::shapes::rectangle(craft_geom::Rect::new(700.0, 600.0, 760.0, 660.0)),
                    Default::default(),
                ));
                let keys = vec![key, other];
                let spec = BlendSpec { orientation, ..Default::default() };
                let transform = vectorcraft_doc::blend::blend_key_transforms(&keys, &spec)[0];
                let id = d.alloc_id();
                d.insert(Some(layer), 1, Node::new(id, NodeKind::Blend { children: keys, spec: Box::new(spec) })).unwrap();
                (id, transform)
            } else {
                (group, craft_geom::Affine::IDENTITY)
            };
            let point = transform * Point::new(420.0, 420.0);
            let expected = Some(if orientation.is_some() { Start::Key(0, 4) } else { Start::Object(4) });
            let (selection, paint) = (Selection::default(), paint());
            assert!(anchor_at(&cx(&d, &selection, &paint), id, point).is_none(), "live mask hides the plain anchor");
            if let NodeKind::Layer { preview, .. } = &mut d.node_mut(layer).unwrap().kind {
                *preview = false;
            }
            let mut c = cx(&d, &selection, &paint);
            assert_eq!(anchor_at(&c, id, point), expected, "Preview off displays plain internal masks");
            c.isolation = Some(layer);
            assert!(anchor_at(&c, id, point).is_none(), "isolating the layer restores live internal masks");
            c.isolation = Some(id);
            assert!(anchor_at(&c, id, point).is_none(), "isolating the object ignores its outer layer Preview");
            c.outline = true;
            assert_eq!(anchor_at(&c, id, point), expected, "global outline also uses plain masks in isolation");
        }
    }

    /// The Blend tool picks no anchor in the hole of a letter that clips the art, for the clip group and
    /// for a path in it.
    #[test]
    fn blend_anchors_follow_the_letters_of_a_mask() {
        let (d, group, art, [hole, ink]) = doc_masked_by_a_letter(craft_geom::shapes::line);
        let (selection, paint) = (Selection::default(), paint());
        let c = cx(&d, &selection, &paint);
        let outline = ToolContext { outline: true, ..cx(&d, &selection, &paint) };
        for id in [group, art] {
            assert_eq!([hole, ink].map(|p| anchor_at(&c, id, p)), [None, Some(Start::Object(1))]);
            assert_eq!(anchor_at(&outline, id, hole), Some(Start::Object(0)), "Outline view keeps the frame of the type");
        }
    }

    /// In the hole of a letter that clips art, the Blend tool picks the anchor of a path below the letter.
    #[test]
    fn blend_picks_an_anchor_through_the_hole_of_a_letter() {
        vectorcraft_doc::hit::set_type_region(vectorcraft_effects::clip_outline);
        let (mut d, group, _, [hole, ink]) = doc_masked_by_a_letter(craft_geom::shapes::line);
        let below = d.alloc_id();
        let path = craft_geom::shapes::line(hole, hole + craft_geom::Vec2::new(0.0, 60.0));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, vectorcraft_doc::Node::path(below, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let c = cx(&d, &selection, &paint);
        assert_eq!([hole, ink].map(|p| pick(&c, p)), [Some((below, Some(Start::Object(0)))), Some((group, Some(Start::Object(1))))]);
    }

    #[test]
    fn blend_tool_rejects_key_anchors_outside_an_isolated_blends_outer_mask() {
        use craft_geom::{Rect, shapes::rectangle};
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node};

        let (mut d, _) = doc_with_rect();
        let layer = d.layers[0].id;
        let (group, blend) = (d.alloc_id(), d.alloc_id());
        let mut leaf = |rect| Arc::new(Node::path(d.alloc_id(), rectangle(rect), Appearance::default_art()));
        let mut mask = leaf(Rect::new(0.0, 290.0, 100.0, 400.0));
        // A stroke of the mask would be drawn over the art and take the clicks on it.
        Arc::make_mut(&mut mask).appearance = Appearance::default().into();
        let keys = vec![leaf(Rect::new(-2.0, 300.0, 20.0, 350.0)), leaf(Rect::new(45.0, 300.0, 85.0, 350.0))];
        let art = Arc::new(Node::new(blend, NodeKind::Blend { children: keys, spec: Default::default() }));
        d.insert(Some(layer), 1, Node::new(group, NodeKind::Group { children: vec![mask, art], clip: true })).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let mut c = cx(&d, &selection, &paint);
        c.isolation = Some(group);
        let down = |x, y| PointerEvent::new(PointerKind::Down, x, y);
        let mut t = BlendTool::default();
        let inside = Point::new(1.0, 301.0);
        assert_eq!(t.cursor(&c, inside, Mods::default()), Cursor::BlendObject, "a nearby clipped anchor is not picked");
        t.pointer(&c, &down(inside.x, inside.y));
        assert!(t.pointer(&c, &down(85.0, 350.0)).is_empty(), "a clipped first anchor cannot update starts");
        let mut t = BlendTool::default();
        t.pointer(&c, &down(20.0, 350.0));
        assert_eq!(t.pointer(&c, &down(45.0, 300.0)), vec![Action::Exec("object.blend.options".into(), json!({"id": blend.0, "starts": [2, 0]}))]);
    }

    #[test]
    fn blend_key_anchor_picking_follows_retained_source_isolation() {
        use craft_geom::{Rect, shapes::rectangle};
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node};

        let (mut d, _) = doc_with_rect();
        let layer = d.layers[0].id;
        let (sources, key, blend) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let mut leaf = |r| Arc::new(Node::path(d.alloc_id(), rectangle(r), Appearance::default_art()));
        let source = leaf(Rect::new(0.0, 300.0, 50.0, 350.0));
        let result = leaf(Rect::new(0.0, 300.0, 75.0, 375.0));
        let other = leaf(Rect::new(300.0, 300.0, 350.0, 350.0));
        let mut group = Node::group(key, vec![Arc::new(Node::group(sources, vec![source])), result]);
        group.extras_mut().shaper = Some(Box::default());
        d.insert(Some(layer), 1, Node::new(blend, NodeKind::Blend { children: vec![Arc::new(group), other], spec: Default::default() })).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let mut c = cx(&d, &selection, &paint);
        let hidden = Point::new(50.0, 350.0);
        let visible = Point::new(75.0, 375.0);
        assert!(anchor_at(&c, blend, hidden).is_none());
        assert_eq!(anchor_at(&c, blend, visible), Some(Start::Key(0, 6)));
        let mut t = BlendTool::default();
        assert_eq!(t.cursor(&c, hidden, Mods::default()), Cursor::BlendObject);
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, hidden.x, hidden.y));
        assert!(t.pointer(&c, &PointerEvent::new(PointerKind::Down, 350.0, 350.0)).is_empty(), "hidden source cannot update starts");
        c.isolation = Some(sources);
        assert_eq!(anchor_at(&c, blend, hidden), Some(Start::Key(0, 2)));
        assert!(anchor_at(&c, blend, visible).is_none(), "source isolation hides generated results");
    }

    #[test]
    fn blend_tool_continues_the_updated_blend_after_selection_changes() {
        use craft_geom::{Rect, shapes::rectangle};
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node};

        let (mut d, object) = doc_with_rect();
        let layer = d.layers[0].id;
        let (g, h) = (d.alloc_id(), d.alloc_id());
        for (id, y) in [(g, 300.0), (h, 400.0)] {
            let keys =
                [0.0, 300.0].map(|x| Arc::new(Node::path(d.alloc_id(), rectangle(Rect::new(x, y, x + 50.0, y + 50.0)), Appearance::default_art())));
            d.insert(Some(layer), 1, Node::new(id, NodeKind::Blend { children: keys.to_vec(), spec: Default::default() })).unwrap();
        }
        let (mut selection, paint) = (Selection::default(), paint());
        let mut t = BlendTool::default();
        let down = |x, y| PointerEvent::new(PointerKind::Down, x, y);
        t.pointer(&cx(&d, &selection, &paint), &down(0.0, 300.0));
        selection.set([h]);
        let c = cx(&d, &selection, &paint);
        assert_eq!(t.pointer(&c, &down(350.0, 350.0)), vec![Action::Exec("object.blend.options".into(), json!({"id": g.0, "starts": [0, 2]}))]);
        assert_eq!(t.first(&c), Some((g, None)), "continuation follows the updated blend");
        t.pointer(&c, &PointerEvent::new(PointerKind::Up, 350.0, 350.0));
        assert!(!t.busy(), "continuation must allow background measurement");
        // A canceled empty press restores continuation, without making it a pending pick.
        t.pointer(&c, &down(700.0, 550.0));
        t.drop_press(&c);
        assert_eq!(t.first(&c), Some((g, None)));
        assert!(!t.busy());
        for reset in 0..3 {
            let mut pending = BlendTool { continuation: Some(g), ..Default::default() };
            match reset {
                0 => {
                    pending.key(&c, ToolKey::Escape, Mods::default());
                }
                1 => {
                    pending.deactivate(&c);
                }
                _ => {
                    pending.pointer(&c, &down(700.0, 550.0).with_mods(Mods { alt: true, ..Default::default() }));
                }
            }
            assert!(pending.first(&c).is_none(), "reset clears the explicit continuation");
            assert!(!pending.busy());
        }
        assert_eq!(t.pointer(&c, &down(150.0, 150.0)), vec![Action::Exec("object.blend.make".into(), json!({"ids": [g.0, object.0]}))]);
        let mut pending = BlendTool { continuation: Some(g), ..Default::default() };
        d.remove(g).unwrap();
        assert_eq!(
            pending.pointer(&cx(&d, &selection, &paint), &down(150.0, 150.0)),
            vec![Action::Exec("select.set".into(), json!({"ids": [object.0]}))],
            "a missing continuation target starts a new pick"
        );
    }

    #[test]
    fn blend_tool_next_click_adds_to_the_blend_just_made() {
        let (mut d, a) = doc_with_rect();
        let l = d.layers[0].id;
        let g = d.alloc_id();
        let key = |id: NodeId, x: f64| {
            let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 300.0, x + 20.0, 320.0));
            std::sync::Arc::new(vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art()))
        };
        let (k1, k2) = (d.alloc_id(), d.alloc_id());
        let blend = vectorcraft_doc::Node::new(g, NodeKind::Blend { children: vec![key(k1, 0.0), key(k2, 100.0)], spec: Default::default() });
        d.insert(Some(l), 1, blend).unwrap();
        let mut s = Selection::default();
        let p = paint();
        let mut t = BlendTool { first: None, chained: true, ..Default::default() };
        s.set([g]);
        let c = cx(&d, &s, &p);
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        assert_eq!(acts, vec![Action::Exec("object.blend.make".into(), json!({"ids": [g.0, a.0]}))]);
        // Away from art: start over.
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 450.0, 450.0));
        assert!(t.first(&c).is_none());
    }

    /// Escape drops the object picked first, and stops adding to the blend just made: the next
    /// click is a new first pick, and the click after it blends with that one.
    #[test]
    fn escape_drops_the_blend_tools_first_pick() {
        let (mut d, a) = doc_with_rect();
        let l = d.layers[0].id;
        let (b, g) = (d.alloc_id(), d.alloc_id());
        let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(300.0, 100.0, 350.0, 150.0));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(b, r, vectorcraft_doc::Appearance::default_art())).unwrap();
        let (k1, k2) = (d.alloc_id(), d.alloc_id());
        let key = |id: NodeId, x: f64| {
            let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 300.0, x + 20.0, 320.0));
            std::sync::Arc::new(vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art()))
        };
        let blend = vectorcraft_doc::Node::new(g, NodeKind::Blend { children: vec![key(k1, 0.0), key(k2, 100.0)], spec: Default::default() });
        d.insert(Some(l), 2, blend).unwrap();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let picks = |id: NodeId| vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))];
        let down = |x: f64, y: f64| PointerEvent::new(PointerKind::Down, x, y);
        let esc = |t: &mut BlendTool| t.key(&c, crate::ToolKey::Escape, Mods::default());
        let mut t = BlendTool::default();
        assert_eq!(t.pointer(&c, &down(150.0, 150.0)), picks(a));
        assert!(t.busy() && !t.overlays(&c).is_empty());
        assert!(t.key(&c, crate::ToolKey::Enter, Mods::default()).is_empty());
        assert!(t.busy(), "Enter keeps the pick");
        assert!(esc(&mut t).is_empty(), "Escape changes nothing in the document");
        assert!(!t.busy() && t.first(&c).is_none() && t.overlays(&c).is_empty(), "Escape drops the pick");
        // The next click picks b first instead of blending a with it.
        assert_eq!(t.pointer(&c, &down(320.0, 120.0)), picks(b));
        assert_eq!(t.pointer(&c, &down(150.0, 150.0)), vec![Action::Exec("object.blend.make".into(), json!({"ids": [b.0, a.0]}))]);
        // After a blend is made, Escape stops the next click adding to it.
        let mut s = Selection::default();
        s.set([g]);
        let c = cx(&d, &s, &p);
        let mut t = BlendTool { first: None, chained: true, ..Default::default() };
        assert!(t.first(&c).is_some());
        assert!(!t.busy() && t.ends_on_escape(&c), "Escape has adding to the blend to end");
        assert!(t.key(&c, crate::ToolKey::Escape, Mods::default()).is_empty());
        assert!(t.first(&c).is_none(), "Escape ends adding to the blend just made");
        assert!(!t.ends_on_escape(&c), "and then has nothing to end");
        assert_eq!(t.pointer(&c, &down(150.0, 150.0)), picks(a));
        assert!(esc(&mut BlendTool::default()).is_empty(), "nothing to drop");
    }

    /// A dropped press (a long touch, a canceled touch) keeps the pick an earlier click made and
    /// keeps adding to the blend just made: the next click blends with them. A dropped press
    /// that picked an object keeps that pick, as the object stays selected.
    #[test]
    fn a_dropped_press_keeps_the_blend_tools_first_pick() {
        let (mut d, a) = doc_with_rect();
        let l = d.layers[0].id;
        let (b, g) = (d.alloc_id(), d.alloc_id());
        let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(300.0, 100.0, 350.0, 150.0));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(b, r, vectorcraft_doc::Appearance::default_art())).unwrap();
        let (k1, k2) = (d.alloc_id(), d.alloc_id());
        let key = |id: NodeId, x: f64| {
            let r = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 300.0, x + 20.0, 320.0));
            std::sync::Arc::new(vectorcraft_doc::Node::path(id, r, vectorcraft_doc::Appearance::default_art()))
        };
        let blend = vectorcraft_doc::Node::new(g, NodeKind::Blend { children: vec![key(k1, 0.0), key(k2, 100.0)], spec: Default::default() });
        d.insert(Some(l), 2, blend).unwrap();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let ev = |kind, x: f64, y: f64| PointerEvent::new(kind, x, y);
        // The engine sends the release after the drop.
        let dropped = |t: &mut BlendTool, c: &ToolContext, x: f64, y: f64| {
            t.pointer(c, &ev(PointerKind::Down, x, y));
            assert!(t.drop_press(c).is_empty());
            assert!(t.pointer(c, &ev(PointerKind::Up, x, y)).is_empty());
        };
        let mut t = BlendTool::default();
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0)), vec![Action::Exec("select.set".into(), json!({"ids": [a.0]}))]);
        assert!(t.drop_press(&c).is_empty());
        t.pointer(&c, &ev(PointerKind::Up, 150.0, 150.0));
        assert_eq!(t.first(&c), Some((a, None)), "a dropped first press keeps the object it picked and selected");
        // A second press on a, and a press on empty canvas, each dropped.
        dropped(&mut t, &c, 151.0, 151.0);
        dropped(&mut t, &c, 450.0, 450.0);
        assert_eq!(t.first(&c), Some((a, None)), "the pick stays");
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 320.0, 120.0)), vec![Action::Exec("object.blend.make".into(), json!({"ids": [a.0, b.0]}))]);
        // After a blend is made, a dropped press on empty canvas keeps adding to it.
        let mut s = Selection::default();
        s.set([g]);
        let c = cx(&d, &s, &p);
        let mut t = BlendTool { first: None, chained: true, ..Default::default() };
        dropped(&mut t, &c, 450.0, 450.0);
        assert_eq!(t.first(&c), Some((g, None)), "the blend just made is still added to");
    }

    #[test]
    fn blend_history_change_discards_press_snapshots() {
        let (d, a) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        for history in [false, true] {
            for continuation in [false, true] {
                let mut t = BlendTool::default();
                if continuation {
                    t.continuation = Some(a);
                } else {
                    t.first = Some((a, Some(Start::Object(0))));
                }
                t.pointer(&c, &PointerEvent::new(PointerKind::Down, 700.0, 550.0));
                if history {
                    t.history_moved();
                }
                t.drop_press(&c);
                t.pointer(&c, &PointerEvent::new(PointerKind::Up, 700.0, 550.0));
                assert_eq!(t.first.is_some() || t.continuation.is_some(), !history);
                if history {
                    assert!(t.overlays(&c).is_empty());
                    assert!(!t.busy());
                }
            }
        }
    }

    #[test]
    fn blend_anchor_eligibility_follows_locks_and_open_endpoints() {
        use craft_geom::{PathData, SubPath};
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Node};
        let (mut d, _) = doc_with_rect();
        let layer = d.layers[0].id;
        let id = d.alloc_id();
        let path = PathData::single(SubPath::polyline(&[Point::new(0.0, 300.0), Point::new(25.0, 325.0), Point::new(50.0, 300.0)], false));
        let child = Node::path(d.alloc_id(), path, Appearance::default_art());
        let child_id = child.id;
        let key_id = d.alloc_id();
        let key = Arc::new(Node::group(key_id, vec![Arc::new(child)]));
        let other = Arc::new(Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(-10.0, 290.0, 100.0, 380.0)),
            Appearance::default_art(),
        ));
        d.insert(Some(layer), 1, Node::new(id, NodeKind::Blend { children: vec![key, other], spec: Default::default() })).unwrap();
        let (s, p) = (Selection::default(), paint());
        for locked in [child_id, key_id] {
            let c = cx(&d, &s, &p);
            assert_eq!(anchor_at(&c, id, Point::new(0.0, 300.0)), Some(Start::Key(0, 0)));
            assert_eq!(anchor_at(&c, id, Point::new(50.0, 300.0)), Some(Start::Key(0, 2)));
            assert_eq!(anchor_at(&c, id, Point::new(25.0, 325.0)), None, "interior open anchors cannot set a start");
            d.node_mut(locked).unwrap().locked = true;
            let c = cx(&d, &s, &p);
            assert_eq!(anchor_at(&c, id, Point::new(0.0, 300.0)), None, "locked paths and parents cannot supply anchors");
            assert_eq!(BlendTool::default().cursor(&c, Point::new(0.0, 300.0), Mods::default()), Cursor::BlendObject);
            assert_eq!(anchor_at(&c, id, Point::new(100.0, 380.0)), Some(Start::Key(1, 2)));
            d.node_mut(locked).unwrap().locked = false;
        }
    }

    #[test]
    fn mesh_tool_click_path_creates_mesh() {
        let (d, a) = doc_with_rect();
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = create("mesh").unwrap();
        let acts = t.pointer(&c, &PointerEvent::new(PointerKind::Down, 150.0, 160.0));
        assert_eq!(
            acts,
            vec![Action::Exec("object.mesh.create".into(), json!({"ids": [a.0], "at": [150.0, 160.0], "tolerance": c.hit_options().tol}))]
        );
    }

    #[test]
    fn mesh_candidates_keep_selected_first_and_topmost_order() {
        for count in [4, 40] {
            let mut d = Document::new(500.0, 500.0);
            let layer = d.layers[0].id;
            let grid = vectorcraft_doc::GradientMesh::from_surface(2, 2, &|u, v| Point::new(100.0 + 100.0 * u, 100.0 + 100.0 * v), &|_, _| {
                vectorcraft_color::Color::WHITE
            });
            let mut ids = Vec::new();
            for _ in 0..count {
                let id = d.alloc_id();
                d.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Mesh(grid.clone()))).unwrap();
                ids.push(id);
            }
            let selected = [ids[1], ids[0]];
            let locked = ids[2];
            d.node_mut(locked).unwrap().locked = true;
            let mut s = Selection::default();
            s.set(selected);
            let p = paint();
            let c = cx(&d, &s, &p);
            let expected: Vec<_> = selected.into_iter().chain(ids.into_iter().rev().filter(|id| !selected.contains(id) && *id != locked)).collect();
            assert_eq!(MeshTool::meshes(&c), expected);
        }
    }
}
