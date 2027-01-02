//! Live Corners: the widgets inside the corners of the selected paths. The Selection tool shows
//! them on live rectangles and polygons, Direct Selection on any path (a star, a pen path) at each
//! corner anchor: one that isn't smooth, where two sides, straight or curved, meet at an angle. Dragging one rounds (or
//! sharpens) the picked corners together, on every selected path (#938): every corner of a path
//! selected whole, those with a selected anchor when Direct Selection picked some. Direct Selection
//! also shows the widgets of the corners it did not pick, drawn apart from the picked ones, so a
//! click or Shift-click on any of them picks it (#1232); a plain click on a picked one keeps the
//! picks, so a double-click opens Corners for all of them; dragging or Alt-clicking one that is
//! not picked edits its corner alone, and the picked corners keep their radii (with Shift, it
//! adds its corner to the edit). Alt-clicking a widget cycles their corner
//! kind (round, inverted round, chamfer), as the Up and Down arrows do while one is dragged
//! (#2898); double-clicking one opens the Corners dialog with Direct Selection and shows the
//! Transform panel with the Selection tool. The
//! Selection and Direct Selection tools share this, and the canvas draws the widgets from the same
//! geometry.

use craft_geom::corners::{Corner, cut_corners};
use craft_geom::shapes::CornerKind;
use craft_geom::{Affine, BezPath, PathData, Point, Vec2};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, LiveCorners, LiveShape, NodeId, NodeKind, Selection};

use crate::{Action, Overlay, PointerEvent, ToolContext};

/// The dialog a double-click on a corner widget opens: `{id, corners}`.
pub const DIALOG: &str = "corners";

/// Widgets sit at least this far inside their corner along each side of a right angle (screen px;
/// √2 times it along the bisector, at any angle), further in once the radius is. The canvas draws the
/// widgets at the framework's `CornerWidgets::INSET`, which the UI's tests hold equal to this value.
pub const MIN_INSET_PX: f64 = 10.0;
/// Corners with a side shorter than this on screen (px) hide their widgets.
const MIN_SIDE_PX: f64 = 3.0 * MIN_INSET_PX;
/// How close the pointer must be to press a corner widget, in screen pixels.
const HIT_REACH_PX: f64 = 5.0;

/// A corner widget's inputs, in the corners' own space (where a corner's arc is circular), which `xf` maps to the
/// document. The canvas uses the placement radius to paint the widget at the tool's press point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CornerWidgetGeometry {
    /// The corner's sharp vertex.
    pub vertex: Point,
    /// One side length from the vertex along the tangent toward the previous anchor.
    pub prev: Point,
    /// One side length from the vertex along the tangent toward the next anchor.
    pub next: Point,
    /// The radius the corner is drawn with.
    pub radius: f64,
    /// The radius whose arc center gives the widget's final position.
    pub placed: f64,
    /// The corner's kind.
    pub kind: CornerKind,
    /// The map from the corners' space to the document.
    pub xf: Affine,
}

impl CornerWidgetGeometry {
    /// The widget's center in the document, its placement radius, and the corner's angle in the document in
    /// degrees at `zoom` (screen px per document point). The widget follows the arc center along the bisector
    /// between the screen inset and the placement limit. Returns `None` for a short side, a straight corner,
    /// or a folded corner.
    fn placement(self, zoom: f64) -> Option<(Point, f64, f64)> {
        let (prev, next) = (self.prev - self.vertex, self.next - self.vertex);
        let (lu, lv) = (prev.hypot(), next.hypot());
        let short = lu.min(lv);
        if !(short > 1e-9 && on_screen(self.xf, prev, zoom).min(on_screen(self.xf, next, zoom)) >= MIN_SIDE_PX) {
            return None;
        }
        let (u, v) = (prev / lu, next / lv);
        // The framework painter's fillet and widget placement, in the corners' space.
        let cos = u.dot(v).clamp(-1.0, 1.0);
        let half = cos.acos() / 2.0;
        if !(1e-6..=std::f64::consts::FRAC_PI_2 - 1e-6).contains(&half) {
            return None;
        }
        let sum = u + v;
        let step = (sum / sum.hypot()) / half.sin();
        let tan = ((1.0 - cos) / (1.0 + cos)).sqrt();
        let max_radius = short / 2.0 * tan;
        let scale = zoom * self.xf.determinant().abs().sqrt();
        let inset = MIN_INSET_PX / scale * std::f64::consts::SQRT_2 / step.hypot();
        // For a fully rounded regular polygon, the arc centers meet at the polygon center. The wider-corner
        // limit leaves two hit reaches between neighboring widgets, whose bisectors meet at the exterior angle.
        let most = if half <= std::f64::consts::FRAC_PI_4 + 1e-6 { max_radius } else { max_radius * (1.0 - 2.0 * HIT_REACH_PX / (short * scale)) };
        // Apply the painter's inset and maximum last so the painted widget and its press point agree.
        let placed = self.radius.max(inset).min(most).max(inset).min(max_radius);
        let at = self.xf * (self.vertex + step * placed);
        let (u, v) = (linear(self.xf, u), linear(self.xf, v));
        Some((at, placed, u.cross(v).abs().atan2(u.dot(v)).to_degrees()))
    }
}

/// Vector `v` mapped by the linear part of `xf`.
fn linear(xf: Affine, v: Vec2) -> Vec2 {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    Vec2::new(a * v.x + c * v.y, b * v.x + d * v.y)
}

/// How long vector `v` of the corners' space is on screen once `xf` maps it, at `zoom`.
fn on_screen(xf: Affine, v: Vec2, zoom: f64) -> f64 {
    linear(xf, v).hypot() * zoom
}

/// One corner's widget.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Widget {
    /// The corner, in the corners' own space.
    corner: Corner,
    /// The authored radius in document units, or a fraction of this corner's maximum for relative radii.
    radius: f64,
    /// The corner and widget geometry in the corner's own space.
    geometry: CornerWidgetGeometry,
    /// The angle between its sides in the document, in degrees.
    angle: f64,
    /// The widget's center in the document.
    at: Point,
    /// Its corner is picked: a drag, an Alt-click and the Corners dialog edit it.
    picked: bool,
}

/// The corner widgets of one selected path.
#[derive(Clone, Debug, PartialEq)]
struct PathWidgets {
    id: NodeId,
    /// Maps the corners' space into the document (a live rectangle's own; else none).
    xf: Affine,
    /// The widgets that show, picked or not, in anchor order.
    widgets: Vec<Widget>,
    /// How many corners the path has, shown or not.
    total: usize,
    /// Every corner of the path is selected: the path selected whole, or every corner's anchor.
    whole: bool,
    recovered: bool,
}

impl PathWidgets {
    /// The widgets of path `id` at `zoom` (screen px per document point), if it has corners: any
    /// path with Direct Selection (`any_path`), every corner's, picked or not; live rectangles' and
    /// polygons' with Selection, the picked corners' alone. Corners whose sides are too short on
    /// screen show no widget, so `widgets` can be empty. Only when `editable`
    /// ([`Document::editable`]) answers true for `id`.
    fn of(doc: &Document, selection: &Selection, id: NodeId, zoom: f64, any_path: bool, editable: &impl Fn(NodeId) -> bool) -> Option<Self> {
        if selection.segments.contains_key(&id) {
            return None;
        }
        let node = doc.node(id)?;
        // A smart connector's corners are generated: its own corner radius rounds them.
        if node.extras().connector.is_some() {
            return None;
        }
        let NodeKind::Path { path, live, .. } = &node.kind else { return None };
        if !any_path && !matches!(live.as_deref(), Some(LiveShape::Rectangle { .. } | LiveShape::Polygon { .. })) {
            return None;
        }
        // After the kind: on a locked artboard it measures the art of the layer object holding `id`.
        if !editable(id) {
            return None;
        }
        let lc = if any_path { LiveCorners::for_widgets(node)? } else { LiveCorners::new(path, live.as_deref())? };
        let recovered = live.is_none() && lc.is_cut();
        let det = lc.xf.determinant().abs();
        if !det.is_finite() || det < 1e-12 {
            return None;
        }
        let scale = zoom * det.sqrt();
        let partial = selection.partial(id);
        let picked = lc.picked(partial);
        let whole = partial.is_none_or(|anchors| lc.all().is_subset(&lc.corners_of(anchors)));
        let widgets: Vec<_> = lc
            .corners
            .iter()
            // Both sides must be long enough on screen after the transform and under the uniform scale used for the widget inset.
            .filter(|c| {
                (any_path || picked.contains(&c.index))
                    && c.lu.min(c.lv) * scale >= MIN_SIDE_PX
                    && on_screen(lc.xf, c.u * c.lu, zoom).min(on_screen(lc.xf, c.v * c.lv, zoom)) >= MIN_SIDE_PX
            })
            .filter_map(|c| {
                let drawn = lc.drawn_radius(c.index);
                let mut geometry = CornerWidgetGeometry {
                    vertex: c.at,
                    prev: c.at + c.u * c.lu,
                    next: c.at + c.v * c.lv,
                    radius: drawn,
                    placed: drawn,
                    kind: lc.kind(c.index),
                    xf: lc.xf,
                };
                let (at, placed, angle) = geometry.placement(zoom)?;
                geometry.placed = placed;
                Some(Widget { corner: *c, radius: lc.radius(c.index), geometry, angle, at, picked: picked.contains(&c.index) })
            })
            .collect();
        Some(Self { id, xf: lc.xf, widgets, total: lc.corners.len(), whole, recovered })
    }

    /// The corners whose widgets show: anchor indices of the path's uncut outline.
    fn corners(&self) -> Vec<usize> {
        self.widgets.iter().map(|w| w.corner.index).collect()
    }

    /// The shown corners that are picked, which an edit changes.
    fn edited(&self) -> Vec<usize> {
        self.widgets.iter().filter(|w| w.picked).map(|w| w.corner.index).collect()
    }

    /// An edit changes every corner of the path, which the selection already selects: each one
    /// shows and is picked, and none was picked by the press alone.
    fn edits_every(&self) -> bool {
        self.whole && self.widgets.len() == self.total && self.widgets.iter().all(|w| w.picked)
    }

    /// Is shown corner `index` edited?
    fn edits(&self, index: usize) -> bool {
        self.widgets.iter().any(|w| w.picked && w.corner.index == index)
    }
}

/// The corner widgets of the selected paths that have some.
#[derive(Clone, Debug, PartialEq)]
pub struct CornerWidgets {
    paths: Vec<PathWidgets>,
    /// Every corner of every selected path with corners is selected, those whose widgets are
    /// hidden included.
    every: bool,
}

impl CornerWidgets {
    /// The widgets at `zoom` (screen px per document point), if the selection has them: on any
    /// path with Direct Selection (`any_path`), on live rectangles and polygons with Selection.
    pub fn of(doc: &Document, selection: &Selection, zoom: f64, any_path: bool) -> Option<Self> {
        // Made for the first path, then shared: the art on the locked artboards is measured once.
        let locks = std::cell::OnceCell::new();
        let editable = |id| locks.get_or_init(|| doc.editable())(id);
        let mut paths: Vec<_> = selection.objects.iter().filter_map(|id| PathWidgets::of(doc, selection, *id, zoom, any_path, &editable)).collect();
        let every = paths.iter().all(|p| p.whole);
        paths.retain(|p| !p.widgets.is_empty());
        (!paths.is_empty()).then_some(Self { paths, every })
    }

    /// Selection & Anchor Display → Hide Corner Widget for angles greater than: the widgets of
    /// corners wider than `max` degrees (in the document) hide; none if all do.
    pub fn within_angle(mut self, max: f64) -> Option<Self> {
        for p in &mut self.paths {
            p.widgets.retain(|w| w.angle <= max + 1e-9);
        }
        self.paths.retain(|p| !p.widgets.is_empty());
        (!self.paths.is_empty()).then_some(self)
    }

    /// The widgets on show: [`Self::of`] with View → Show Corner Widget `on`, less those wider
    /// than `max_angle` ([`Self::within_angle`]).
    pub fn showing(doc: &Document, selection: &Selection, zoom: f64, any_path: bool, on: bool, max_angle: f64) -> Option<Self> {
        if !on {
            return None;
        }
        Self::of(doc, selection, zoom, any_path)?.within_angle(max_angle)
    }

    /// The widgets the active tool can drag (Direct Selection: `any_path`). The live shapes' widgets
    /// of the other tools also need Show Shape Widgets.
    pub fn for_tool(cx: &ToolContext, any_path: bool) -> Option<Self> {
        let on = cx.corner_widgets && (any_path || cx.shape_widgets);
        Self::showing(cx.doc, cx.selection, cx.zoom, any_path, on, cx.corner_widget_max_angle)
    }

    /// The centres of the widgets that show.
    pub fn visible(&self) -> impl Iterator<Item = Point> + '_ {
        self.visible_on().map(|(_, at, _)| at)
    }

    /// The centers of the widgets that show, each with the object it belongs to and whether its
    /// corner is picked.
    pub fn visible_on(&self) -> impl Iterator<Item = (NodeId, Point, bool)> + '_ {
        self.paths.iter().flat_map(|p| p.widgets.iter().map(move |w| (p.id, w.at, w.picked)))
    }

    /// The painter's inputs for the shown, picked widgets of each path.
    pub fn picked_geometry(&self) -> impl Iterator<Item = (NodeId, impl Iterator<Item = CornerWidgetGeometry> + '_)> + '_ {
        self.paths.iter().map(|p| (p.id, p.widgets.iter().filter(|w| w.picked).map(|w| w.geometry)))
    }

    /// The corners whose widgets show, path after path: anchor indices of each path's uncut
    /// outline.
    pub fn corners(&self) -> Vec<usize> {
        self.paths.iter().flat_map(PathWidgets::corners).collect()
    }

    /// The shown corners that are picked, path after path, which a drag, an Alt-click or the
    /// Corners dialog edit.
    pub fn picked(&self) -> Vec<usize> {
        self.paths.iter().flat_map(PathWidgets::edited).collect()
    }

    /// The widget nearest to `p` within `tol` (document units): its path's and its own index. Of
    /// widgets at the same spot, a picked one.
    fn hit(&self, p: Point, tol: f64) -> Option<(usize, usize)> {
        let d = |&(i, k): &(usize, usize)| self.widget(i, k).map_or(f64::INFINITY, |w| w.at.distance(p));
        let unpicked = |&(i, k): &(usize, usize)| self.widget(i, k).is_none_or(|w| !w.picked);
        self.paths
            .iter()
            .enumerate()
            .flat_map(|(i, path)| (0..path.widgets.len()).map(move |k| (i, k)))
            .filter(|ik| d(ik) <= tol)
            .min_by(|a, b| d(a).total_cmp(&d(b)).then(unpicked(a).cmp(&unpicked(b))))
    }

    fn widget(&self, path: usize, k: usize) -> Option<&Widget> {
        self.paths.get(path).and_then(|p| p.widgets.get(k))
    }

    /// `object.setLiveShape` params setting `key` on the picked corners that show (every corner of
    /// a path when all are, which `corners` then leaves out): one path by its `id`, several as
    /// `items`. Paths with no picked corner whose widget shows are left out.
    fn command(&self, key: &str, value: Value) -> Value {
        let corners = |p: &PathWidgets| (!p.edits_every()).then(|| p.edited());
        let paths: Vec<&PathWidgets> = self.paths.iter().filter(|p| p.widgets.iter().any(|w| w.picked)).collect();
        let mut out = Map::new();
        if paths.iter().any(|p| p.recovered) {
            out.insert("recoverRoundedCorners".into(), json!(true));
        }
        match paths.as_slice() {
            [p] => {
                out.insert("id".into(), json!(p.id.0));
                if let Some(c) = corners(p) {
                    out.insert("corners".into(), json!(c));
                }
            }
            paths => {
                let items: Vec<Value> = paths
                    .iter()
                    .map(|p| match corners(p) {
                        Some(c) => json!({ "id": p.id.0, "corners": c }),
                        None => json!({ "id": p.id.0 }),
                    })
                    .collect();
                out.insert("items".into(), Value::Array(items));
            }
        }
        out.insert(key.into(), value);
        Value::Object(out)
    }

    /// The cut corner whose widget is within `tol` (document units) of `p`, as the path draws it in
    /// the document, with the object it belongs to: what the canvas highlights while the pointer
    /// is over that widget. `None` away from the widgets and for a corner with no cut.
    pub fn hovered_cut(&self, doc: &Document, p: Point, tol: f64) -> Option<(NodeId, BezPath)> {
        let (i, k) = self.hit(p, tol)?;
        let (id, w) = (self.paths.get(i)?.id, self.widget(i, k)?);
        let node = doc.node(id)?;
        let NodeKind::Path { path, .. } = &node.kind else { return None };
        let lc = LiveCorners::for_widgets(node)?;
        let mut out = BezPath::new();
        for (sp, from) in path.subpaths.iter().zip(lc.sources()) {
            // A subpath whose anchors do not match its sources gives no cut rather than a wrong one.
            if from.len() != sp.anchors.len() {
                continue;
            }
            // A corner's cut is the segment between its two anchors (the last one, for a closed
            // subpath's first corner); a square corner is one anchor and has none.
            for s in 0..sp.segment_count() {
                let (a, b) = (from.get(s), from.get(s + 1).or(from.first()));
                if a == Some(&w.corner.index) && b == a {
                    let c = sp.segment(s);
                    out.move_to(c.p0);
                    out.curve_to(c.p1, c.p2, c.p3);
                }
            }
        }
        (!out.elements().is_empty()).then_some((id, out))
    }
}

/// Is `p` over a corner widget the active tool would drag (Direct Selection: `any_path`)?
pub fn over_widget(cx: &ToolContext, p: Point, any_path: bool) -> bool {
    widget_at(cx, p, any_path).is_some()
}

/// The corner widget at `p` the active tool would drag (Direct Selection: `any_path`): whether its
/// corner is picked, and its center.
pub fn widget_at(cx: &ToolContext, p: Point, any_path: bool) -> Option<(bool, Point)> {
    let w = CornerWidgets::for_tool(cx, any_path)?;
    let (i, k) = w.hit(p, cx.tol(HIT_REACH_PX))?;
    w.widget(i, k).map(|w| (w.picked, w.at))
}

/// A double-click on a corner widget opens the Corners dialog for the picked corners of its path
/// that show, or for the clicked widget's corner alone when it is not picked (Direct Selection;
/// the Selection tool shows the Transform panel instead). With Direct Selection the
/// double-click's first click has left the picks as they are on a picked widget,
/// and picked that corner alone on one that is not (`CornerDrag::finish`).
pub fn double_click(cx: &ToolContext, p: Point, any_path: bool) -> Option<Action> {
    double_click_unless(cx, p, any_path, |_| false)
}

/// [`double_click`], except that a widget whose corner is not picked does nothing when `yields`
/// for its center (something else under the pointer takes the double-click).
pub fn double_click_unless(cx: &ToolContext, p: Point, any_path: bool, yields: impl FnOnce(Point) -> bool) -> Option<Action> {
    let w = CornerWidgets::for_tool(cx, any_path)?;
    let (i, k) = w.hit(p, cx.tol(HIT_REACH_PX))?;
    let path = w.paths.get(i)?;
    let clicked = path.widgets.get(k)?;
    if !clicked.picked && yields(clicked.at) {
        return None;
    }
    let corners: Vec<usize> = if clicked.picked { path.edited() } else { vec![clicked.corner.index] };
    let mut params = json!({ "id": path.id.0, "corners": corners });
    if path.recovered {
        params["recoverRoundedCorners"] = json!(true);
    }
    Some(Action::Dialog(DIALOG.into(), params))
}

/// A path's uncut outline with its corners' radii and kinds, and the corners' space (to outline
/// the corners at their largest).
#[derive(Clone, Debug)]
struct Outline {
    base: PathData,
    /// The corners of `base`.
    corners: Vec<Corner>,
    /// The stored radii in document units, relative ones resolved against each corner's maximum.
    radii: Vec<f64>,
    kinds: Vec<CornerKind>,
    xf: Affine,
    /// The radii are stored as fractions of each corner's maximum, so a corner draws no larger
    /// than [`Corner::max_radius`].
    relative: bool,
}

/// Dragging a corner widget: the radius follows the pointer along the corner's bisector. An
/// Alt-click (no drag) cycles the corner kind instead.
#[derive(Clone, Debug)]
pub struct CornerDrag {
    widgets: CornerWidgets,
    /// The dragged widget: its path's and its own index among the shown ones.
    widget: (usize, usize),
    /// Each shown path's outline, in the order of [`CornerWidgets`]' paths.
    outlines: Vec<Outline>,
    start: Point,
    /// The interaction began (a drag or an arrow press): the corners preview and commit.
    began: bool,
    /// The pointer moved past the drag threshold: the radius follows it.
    dragging: bool,
    alt: bool,
    radius: f64,
    /// The pointer went past fully round: the dragged corner is at its largest radius.
    at_limit: bool,
    at: Point,
    /// Direct Selection: what a click (no drag) on the pressed widget selects.
    click: Option<CornerClick>,
    /// The pressed widget's corner was not picked: the press edits it alone, or with Shift adds it
    /// to the edit.
    unpicked: bool,
    /// The corner kind the Up and Down arrows picked during the drag, which it sets with the
    /// radius (#2898); None: the corners keep theirs.
    kind: Option<CornerKind>,
    /// The pressed corner shows no widget since the press resized its path: a drag and the arrows do nothing.
    click_only: bool,
}

/// Direct Selection: the drawn anchors of a widget's corner, which a click on the widget selects
/// (Shift: toggles, unless every corner is selected), as a click on the corner's anchor does.
#[derive(Clone, Debug)]
struct CornerClick {
    id: NodeId,
    anchors: Vec<(usize, usize)>,
    mode: ClickMode,
}

/// How a click on a widget changes the selected anchors.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ClickMode {
    /// The corner alone is selected.
    Set,
    /// The selection stays as it is: a plain click on a picked widget while some corners are not
    /// picked, as a plain click on one of several selected anchors keeps them.
    Keep,
    /// The corner's anchors are toggled on a path with some anchors selected.
    Toggle,
    /// The corner's anchors are toggled on a path selected whole, starting from all of them.
    ToggleWhole,
}

impl CornerDrag {
    /// The drag has left the click: the corner radius is changing.
    pub fn adjusting(&self) -> bool {
        self.began
    }

    /// The pressed widget's corner is not picked.
    pub fn on_unpicked(&self) -> bool {
        self.unpicked
    }

    /// The pressed widget's center.
    pub fn widget_center(&self) -> Option<Point> {
        self.widgets.widget(self.widget.0, self.widget.1).map(|w| w.at)
    }

    /// Start a drag when the press `ev` is on a widget of the selection (Direct Selection:
    /// `any_path`).
    pub fn hit(cx: &ToolContext, ev: &PointerEvent, any_path: bool) -> Option<Self> {
        let widgets = CornerWidgets::for_tool(cx, any_path)?;
        let widget = widgets.hit(ev.pos, cx.tol(HIT_REACH_PX))?;
        Self::on(cx, ev, any_path, widgets, widget)
    }

    /// The drag of `widgets`' `widget` that the press `ev` starts.
    fn on(cx: &ToolContext, ev: &PointerEvent, any_path: bool, mut widgets: CornerWidgets, widget: (usize, usize)) -> Option<Self> {
        let p = ev.pos;
        let (radius, unpicked) = widgets.widget(widget.0, widget.1).map(|w| (w.radius, !w.picked))?;
        let click = any_path
            .then(|| {
                let path = widgets.paths.get(widget.0)?;
                let corner = path.widgets.get(widget.1)?.corner.index;
                let lc = cx.doc.node(path.id).and_then(LiveCorners::for_widgets)?;
                // While every corner of every selected path is selected (the paths selected
                // whole), a Shift-click picks this corner alone, as the first click of "click one
                // widget, then Shift-click the others" does: toggling it would deselect it and
                // leave the rest (#5188). A path whose widgets are all hidden counts too, so its
                // picks are kept. Selected anchors that are no corner show every widget too, but
                // select no corner: there a Shift-click adds the corner.
                let every = widgets.every;
                // A plain click on a widget whose corner is selected keeps the picks, so the second
                // click of a double-click opens Corners for all of them. Anchors that are no corner
                // pick every widget but select no corner.
                let selected = cx.selection.partial(path.id).is_none_or(|anchors| lc.corners_of(anchors).contains(&corner));
                let mode = match (ev.mods.shift && !every, cx.selection.partial(path.id).is_some()) {
                    (false, _) if !every && !unpicked && selected => ClickMode::Keep,
                    (false, _) => ClickMode::Set,
                    (true, true) => ClickMode::Toggle,
                    // A path selected whole beside others with corners picked: the Shift-click
                    // deselects this corner and keeps the rest of the path selected.
                    (true, false) => ClickMode::ToggleWhole,
                };
                // A toggle takes the corner out or puts it in whole: of a corner drawn with two
                // anchors, it flips only the selected ones of a selected corner and only the others
                // of a corner not selected, so one selected anchor does not swap for the other.
                let partial = cx.selection.partial(path.id);
                let anchors = lc
                    .anchors_of(&[corner].into())
                    .into_iter()
                    .filter(|a| mode != ClickMode::Toggle || partial.is_some_and(|s| s.contains(a)) == selected)
                    .collect();
                Some(CornerClick { id: path.id, anchors, mode })
            })
            .flatten();
        // Pressing a widget whose corner is not picked edits that corner alone, as a click on it
        // picks it alone, so the picked corners keep their radii and kinds; with Shift the press
        // adds it to the picked corners. The press does not pick it.
        if unpicked && !ev.mods.shift {
            for w in widgets.paths.iter_mut().flat_map(|path| path.widgets.iter_mut()) {
                w.picked = false;
            }
        }
        if let Some(w) = widgets.paths.get_mut(widget.0).and_then(|path| path.widgets.get_mut(widget.1)) {
            w.picked = true;
        }
        let outlines = widgets
            .paths
            .iter()
            .map(|w| {
                let lc = cx.doc.node(w.id).and_then(LiveCorners::for_widgets)?;
                let n = lc.base.anchor_count();
                let relative = lc.radii_relative();
                let mut radii: Vec<f64> = (0..n).map(|k| lc.radius(k)).collect();
                if relative {
                    // As `resolve_stored_radii`, with the corners `LiveCorners::of` already measured.
                    for c in &lc.corners {
                        if let Some(r) = radii.get_mut(c.index) {
                            *r = r.clamp(0.0, 1.0) * c.max_radius();
                        }
                    }
                }
                let kinds = (0..n).map(|k| lc.kind(k)).collect();
                Some(Outline { corners: lc.corners.clone(), base: lc.base.into_owned(), radii, kinds, xf: w.xf, relative })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            widgets,
            widget,
            outlines,
            start: p,
            began: false,
            dragging: false,
            alt: ev.mods.alt,
            radius,
            at_limit: false,
            at: p,
            click,
            unpicked,
            kind: None,
            click_only: false,
        })
    }

    /// The drag of the same corner of the paths as they are `now`, for a press `ev` that also resized them
    /// ([`crate::Tool::press_shown`]); a click still selects what it was made on. When that corner shows no widget
    /// now, only the click is left.
    pub fn on_resized(&self, now: &ToolContext, ev: &PointerEvent, any_path: bool) -> Self {
        self.resized(now, ev, any_path).unwrap_or_else(|| Self { click_only: true, ..self.clone() })
    }

    fn resized(&self, now: &ToolContext, ev: &PointerEvent, any_path: bool) -> Option<Self> {
        let (path, k) = self.widget;
        let (id, corner) = (self.widgets.paths.get(path)?.id, self.widgets.widget(path, k)?.corner.index);
        let widgets = CornerWidgets::for_tool(now, any_path)?;
        let path = widgets.paths.iter().position(|p| p.id == id)?;
        let k = widgets.paths.get(path)?.widgets.iter().position(|w| w.corner.index == corner)?;
        Some(Self { click: self.click.clone(), ..Self::on(now, ev, any_path, widgets, (path, k))? })
    }

    /// The start radius (as drawn: no larger than fits) plus the pointer's travel along the
    /// corner's bisector (in the corners' own units), from square to fully round; and whether the
    /// travel reached fully round.
    fn radius_at(&self, p: Point) -> (f64, bool) {
        let (path, k) = self.widget;
        let (Some(w), Some(xf)) = (self.widgets.widget(path, k), self.widgets.paths.get(path).map(|p| p.xf)) else {
            return (self.radius, self.at_limit);
        };
        let inv = xf.inverse();
        let max = self.max_radius(path, &w.corner);
        let r = w.geometry.radius + w.corner.radius_change(inv * p - inv * self.start);
        (r.min(max).max(0.0), max > 0.0 && r >= max)
    }

    /// The largest radius `corner` of shown path `path` draws while the drag sets every edited
    /// corner of that path to one radius: up to the cuts of its neighbours, as far as its own
    /// sides when they are square (#2332); with relative radii, no larger than its own maximum.
    fn max_radius(&self, path: usize, corner: &Corner) -> f64 {
        let (Some(shown), Some(o)) = (self.widgets.paths.get(path), self.outlines.get(path)) else { return corner.max_radius() };
        let shared = corner.max_shared_radius(&o.corners, &o.radii, |k| shown.edits(k));
        if o.relative { shared.min(corner.max_radius()) } else { shared }
    }

    /// The cuts of the edited corners that are at their largest radius, in document coordinates.
    fn corners_at_limit(&self) -> BezPath {
        let mut out = BezPath::new();
        for (n, (shown, o)) in self.widgets.paths.iter().zip(&self.outlines).enumerate() {
            let shown: Vec<&Widget> = shown.widgets.iter().filter(|w| w.picked).collect();
            let mut radii = o.radii.clone();
            for w in &shown {
                if let Some(r) = radii.get_mut(w.corner.index) {
                    *r = if o.relative { self.radius.min(w.corner.max_radius()) } else { self.radius };
                }
            }
            let full = |k: &usize| shown.iter().any(|w| w.corner.index == *k && self.radius >= self.max_radius(n, &w.corner) - 1e-9);
            let (path, sources) = cut_corners(&o.base, &radii, &o.kinds);
            for (sp, from) in path.transformed(o.xf).subpaths.iter().zip(&sources) {
                // A corner's cut is the segment between its two anchors (the last one, for a
                // closed subpath's first corner).
                for i in 0..sp.segment_count() {
                    let (a, b) = (from.get(i), from.get(i + 1).or(from.first()));
                    if a == b && a.is_some_and(full) {
                        let c = sp.segment(i);
                        out.move_to(c.p0);
                        out.curve_to(c.p1, c.p2, c.p3);
                    }
                }
            }
        }
        out
    }

    pub fn drag(&mut self, cx: &ToolContext, p: Point) -> Vec<Action> {
        let mut out = vec![];
        if !self.dragging {
            // The drag threshold holds after an arrow press too: until the pointer passes it, the
            // radius stays as it was.
            if p.distance(self.start) < cx.tol(3.0) {
                return out;
            }
            self.dragging = true;
        }
        if self.click_only {
            return out;
        }
        if !self.began {
            self.began = true;
            out.push(Action::Begin("Corner Radius".into()));
        }
        (self.radius, self.at_limit) = self.radius_at(p);
        self.at = p;
        out.push(self.preview());
        out
    }

    /// The corners as the gesture sets them: the radius once the pointer drags it, and the kind
    /// the arrows picked. An arrow press without a drag sends the kind alone, so the corners keep
    /// their own radii.
    fn preview(&self) -> Action {
        let p = match (self.dragging, self.kind) {
            (true, kind) => {
                let mut p = self.widgets.command("radius", json!(self.radius));
                if let Some(k) = kind {
                    p["kind"] = json!(k);
                }
                p
            }
            (false, Some(k)) => self.widgets.command("kind", json!(k)),
            (false, None) => self.widgets.command("radius", json!(self.radius)),
        };
        Action::Preview("object.setLiveShape".into(), p)
    }

    /// The Up (`up`) or Down arrow while the widget is pressed or dragged: the corners take the
    /// next (or previous) kind, round, inverted round and chamfer in turn, starting from the
    /// pressed corner's, and keep it when the drag ends (#2898).
    pub fn step_kind(&mut self, up: bool) -> Vec<Action> {
        if self.click_only {
            return vec![];
        }
        let Some(from) = self.kind.or_else(|| self.widgets.widget(self.widget.0, self.widget.1).map(|w| w.geometry.kind)) else { return vec![] };
        self.kind = Some(if up { from.next() } else { from.previous() });
        let mut out = vec![];
        if !self.began {
            self.began = true;
            out.push(Action::Begin("Corner Radius".into()));
        }
        out.push(self.preview());
        out
    }

    pub fn finish(self) -> Vec<Action> {
        if self.click_only && self.dragging {
            vec![]
        } else if self.began {
            vec![Action::Commit]
        } else if let Some(w) = self.widgets.widget(self.widget.0, self.widget.1).filter(|_| self.alt) {
            vec![Action::Exec("object.setLiveShape".into(), self.widgets.command("kind", json!(w.geometry.kind.next())))]
        } else if let Some(c) = self.click {
            // Direct Selection: the click selects the widget's corner, so the next drag on this
            // widget rounds that corner alone; the other corners' widgets show as not picked.
            match c.mode {
                ClickMode::Keep => vec![],
                ClickMode::Set => vec![Action::Exec("select.anchors".into(), json!({"id": c.id.0, "anchors": c.anchors, "mode": "set"}))],
                ClickMode::Toggle => vec![Action::Exec("select.anchors".into(), json!({"id": c.id.0, "anchors": c.anchors, "mode": "toggle"}))],
                ClickMode::ToggleWhole => {
                    vec![Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": c.id.0, "anchors": c.anchors}], "mode": "toggle"}))]
                }
            }
        } else {
            vec![]
        }
    }

    /// The radius readout next to the pointer; at the largest radius, the corners there in red.
    pub fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if !self.began {
            return vec![];
        }
        let mut out = vec![];
        if cx.measurement_labels {
            out.push(Overlay::Measure { p: self.at, text: format!("Radius: {}", cx.len(self.radius)) });
        }
        if self.at_limit {
            out.push(Overlay::Path { path: self.corners_at_limit(), color: crate::builder::HIGHLIGHT_RED, width: 2.0, dashed: false });
        }
        out
    }
}

#[cfg(test)]
mod tests;
