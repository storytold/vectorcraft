//! The handles a selected smart connector shows on the canvas in place of a bounding box and anchor points.
//!
//! Dragging an end attaches it somewhere else. An elbow, sharp or rounded, shows a handle in the middle of each of
//! its legs: dragging it moves the leg across its length, and the legs beside it grow or shrink to follow. A leg
//! that ends on the connector's end cannot leave it, so it keeps a lead out of the end and a new leg joins the lead
//! to the moved part. A rounded elbow also shows one corner widget, inside its first corner, which sets the radius of all its
//! corners as it is dragged toward the corner or away from it. A straight or curved route shows its waypoints and the middle of each piece, where a new
//! waypoint is offered: dragging a waypoint moves it, dragging a middle adds one, and a press with Cmd held adds a
//! waypoint on the line or removes the waypoint pressed when it does not move.

use craft_geom::kurbo::ParamCurveNearest;
use craft_geom::{BezPath, Point, Vec2};
use serde_json::json;
use vectorcraft_doc::connector::{CORNER_RADIUS, MAX_WAYPOINTS, Port, Route, tidy_corners, waypoints_around, waypoints_reattached};
use vectorcraft_doc::hit::{Hit, HitKind};
use vectorcraft_doc::{Document, NodeId, Selection};

use crate::connector::{End, Snap, connector_ends, end_marks, route_ends};
use crate::{Action, Mods, Overlay, ToolContext};

/// How close to a handle a press takes it, in screen pixels.
pub const REACH: f64 = 7.0;
/// How close to a leg a press takes it, in screen pixels.
pub const LEG_REACH: f64 = 5.0;
/// A corner widget sits at least this far inside its corner along each leg, in screen pixels, as the corner widgets
/// of a shape do.
const CORNER_INSET: f64 = crate::corners::MIN_INSET_PX;
/// The largest corner radius a drag sets, in document units.
const MAX_RADIUS: f64 = 1000.0;
/// How far a press moves before it drags, in screen pixels.
const SLOP: f64 = 3.0;
/// How close a dragged waypoint comes to a line through its neighbours or the route's corners before it is drawn
/// onto it, in screen pixels.
const MAGNET: f64 = 6.0;
/// How close to the route without it a waypoint is for the route to do without it, in screen pixels.
const SIMPLIFY: f64 = 4.0;

/// Whether the selection is whole objects that are all smart connectors, which show their own handles.
pub fn only_connectors(doc: &Document, selection: &Selection) -> bool {
    !selection.objects.is_empty()
        && selection.anchors.is_empty()
        && selection.objects.iter().all(|&id| doc.node(id).is_some_and(|node| node.extras().connector.is_some()))
}

/// What a double-click at `p` on connector `id` does with the Selection and Direct Selection tools: it gives the
/// connector its label where it was clicked, and the Type tool, which takes the click again, edits the label there.
/// A connector that has its label has it selected.
pub fn label_at(cx: &ToolContext, id: NodeId, p: Point) -> Vec<Action> {
    let mut labelled = false;
    cx.doc.walk(|n| labelled |= n.extras().connector_label.is_some_and(|label| label.connector == id));
    let label = Action::Exec("connector.label".into(), json!({ "id": id.0, "at": [p.x, p.y] }));
    if labelled { vec![label] } else { vec![label, Action::SwitchTool("type".into())] }
}

/// Whether `p` is on the label of connector `id`. The canvas gives a double-click there to the label, also where a
/// handle of the connector lies on it.
pub fn on_label(cx: &ToolContext, id: NodeId, p: Point) -> bool {
    let mut on = false;
    cx.doc.walk(|n| {
        on |= n.extras().connector_label.is_some_and(|label| label.connector == id) && n.geometric_bounds().is_some_and(|bounds| bounds.contains(p));
    });
    on
}

/// The connector that a press or a marquee on its label `id` selects with the Selection, Direct Selection and Group
/// Selection tools. A label belongs to its connector as a member belongs to its group: a double-click on the
/// connector or on the label selects the label ([`label_at`]), and while it is selected it is an object like any
/// other, to move, scale or edit, until something else is selected. None for anything that is not a label, for a
/// label that is selected, and for one whose connector cannot be selected in its place (locked, hidden or under
/// another parent).
pub(crate) fn label_owner(cx: &ToolContext, id: NodeId) -> Option<NodeId> {
    let connector = cx.doc.node(id)?.extras().connector_label?.connector;
    let usable = !cx.selection.contains(id)
        && cx.doc.node(connector).is_some_and(|node| node.extras().connector.is_some())
        && cx.doc.is_editable(connector)
        && cx.doc.parent_of(connector) == cx.doc.parent_of(id);
    usable.then_some(connector)
}

/// `hit` on the connector in place of its label ([`label_owner`]).
pub(crate) fn hit_for_label(cx: &ToolContext, mut hit: Hit) -> Hit {
    if let Some(connector) = label_owner(cx, hit.leaf) {
        if let Some(last) = hit.ancestry.last_mut().filter(|last| **last == hit.leaf) {
            *last = connector;
        }
        hit.leaf = connector;
        hit.kind = HitKind::Stroke;
    }
    hit
}

/// `ids` with each label a marquee reached replaced by its connector ([`label_owner`]), each object once.
pub(crate) fn owners_for_labels(cx: &ToolContext, ids: Vec<NodeId>) -> Vec<NodeId> {
    // A label needs a connector.
    if !cx.doc.connectors {
        return ids;
    }
    let mut seen = std::collections::HashSet::with_capacity(ids.len());
    ids.into_iter().map(|id| label_owner(cx, id).unwrap_or(id)).filter(|id| seen.insert(*id)).collect()
}

/// A part of a connector that takes a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// An end: the path's last point when true.
    End(bool),
    Waypoint(usize),
    /// The middle of a leg of an elbow, by the leg's index, or of the piece of another route that a new waypoint at
    /// this index would split.
    Middle(usize),
    /// The corner widget of a rounded elbow's corner, by the corner's index: it sets the radius of every corner.
    Corner(usize),
    /// Anywhere else on the route.
    Leg,
}

impl Part {
    /// The index the part carries, or 0 for an end and for the line.
    fn index(self) -> usize {
        match self {
            Self::Waypoint(i) | Self::Middle(i) | Self::Corner(i) => i,
            Self::End(_) | Self::Leg => 0,
        }
    }
}

/// A stable number for `part` of the selected connector at `ordinal`, the same from press to release.
pub fn part_key(ordinal: usize, part: Part) -> u64 {
    let (kind, index) = match part {
        Part::Leg => (0, 0),
        Part::End(last) => (1, usize::from(last)),
        Part::Waypoint(i) => (2, i),
        Part::Middle(i) => (3, i),
        Part::Corner(i) => (4, i),
    };
    ((ordinal as u64) << 16) | (kind << 12) | (index as u64 & 0xfff)
}

/// A selected connector's handles, in document coordinates.
#[derive(Clone, Debug)]
pub struct Handles {
    pub id: NodeId,
    pub ends: [Point; 2],
    /// Whether each end is attached to an object.
    pub attached: [bool; 2],
    /// The waypoints that show a handle: none on an elbow, whose legs carry the handles.
    pub waypoints: Vec<Point>,
    /// The middle of each leg of an elbow with the leg's index, or where another route offers a new waypoint with the
    /// index it would take. A middle crowded by its neighbours is left out.
    pub middles: Vec<(usize, Point)>,
    /// The corners of an elbow from end to end, both included. None for another route.
    pub legs: Option<Vec<Point>>,
    /// The corner widget of a rounded elbow, with the index of its corner among `legs`: one at most.
    pub corners: Vec<(usize, Point)>,
    /// The waypoints the connector keeps.
    stored: Vec<Point>,
    /// The route as drawn.
    pub path: BezPath,
    spans: Vec<BezPath>,
}

impl Handles {
    /// The handles of every selected connector that can be edited, in selection order.
    pub fn of(cx: &ToolContext) -> Vec<Self> {
        if !only_connectors(cx.doc, cx.selection) {
            return vec![];
        }
        cx.selection.objects.iter().filter_map(|&id| Self::read(cx, id)).collect()
    }

    fn read(cx: &ToolContext, id: NodeId) -> Option<Self> {
        let node = cx.doc.node(id).filter(|node| cx.doc.is_editable(node.id))?;
        let connector = node.extras().connector?;
        let ends = connector_ends(node)?;
        let stored = node.extras().connector_waypoints.clone();
        let attached = [connector.start.is_some(), connector.end.is_some()];
        let [from, to] = route_ends(cx, End { at: ends[0], binding: connector.start }, End { at: ends[1], binding: connector.end }, [true; 2]);
        let path = node.path_data()?.to_bezpath();
        if matches!(connector.route, Route::Elbow | Route::Rounded) {
            let sharp = Route::Elbow.path_through(from, to, &stored, None).to_bezpath();
            let generated = tidy_corners(sharp.elements().iter().filter_map(|el| el.end_point()).collect());
            // A connector turned with both ends free keeps the route it is drawn with, which the route from its ends
            // would not give: its legs are where they are drawn, whatever waypoints it keeps.
            let turned = node.path_data().and_then(|drawn| connector.turned_corners(drawn, &stored));
            // Legs that are neither level nor upright, as after a turn by another angle, cannot be moved as legs:
            // they show no handles.
            let square = |corners: &[Point]| corners.windows(2).all(|leg| (leg[0].x - leg[1].x).abs() <= 1e-6 || (leg[0].y - leg[1].y).abs() <= 1e-6);
            let slanted = turned.as_ref().is_some_and(|corners| !square(corners));
            let corners = turned.unwrap_or(generated);
            let room = cx.tol(3.0 * REACH);
            let middles = corners
                .windows(2)
                .enumerate()
                .filter(|(_, leg)| !slanted && leg[0].distance(leg[1]) >= room)
                .map(|(i, leg)| (i, leg[0].midpoint(leg[1])))
                .collect();
            let mut widgets = vec![];
            if connector.route == Route::Rounded && !slanted {
                let radius = connector.radius.unwrap_or(CORNER_RADIUS);
                // One widget stands for every corner, on the first corner from the start whose legs are long enough to
                // tell it from their own handles.
                let inset = cx.tol(CORNER_INSET);
                let first =
                    (1..corners.len().saturating_sub(1)).find_map(|i| Some((i, Turn::at(&corners, i).filter(|turn| turn.room >= 2.0 * inset)?)));
                widgets.extend(first.map(|(i, turn)| (i, turn.widget(radius, inset))));
            }
            return Some(Self { id, ends, attached, waypoints: vec![], middles, legs: Some(corners), corners: widgets, stored, path, spans: vec![] });
        }
        let waypoints = stored.clone();
        let spans = connector.route.spans(from, to, &waypoints);
        let stops: Vec<Point> = std::iter::once(ends[0]).chain(waypoints.iter().copied()).chain(std::iter::once(ends[1])).collect();
        let room = cx.tol(2.5 * REACH);
        let middles = connector
            .route
            .span_middles(from, to, &waypoints)
            .into_iter()
            .enumerate()
            .filter(|&(i, middle)| waypoints.len() < MAX_WAYPOINTS && stops[i].distance(middle) >= room && stops[i + 1].distance(middle) >= room)
            .collect();
        Some(Self { id, ends, attached, waypoints, middles, legs: None, corners: vec![], stored, path, spans })
    }

    /// The handles with their places, the ones a press prefers first.
    pub fn parts(&self) -> Vec<(Part, Point)> {
        let mut parts = vec![(Part::End(false), self.ends[0]), (Part::End(true), self.ends[1])];
        parts.extend(self.waypoints.iter().enumerate().map(|(i, &p)| (Part::Waypoint(i), p)));
        parts.extend(self.middles.iter().map(|&(i, p)| (Part::Middle(i), p)));
        parts.extend(self.corners.iter().map(|&(i, p)| (Part::Corner(i), p)));
        parts
    }

    /// The part a press at `p` takes, and for a leg the index a waypoint added there would have.
    fn part_at(&self, cx: &ToolContext, p: Point) -> Option<(Part, usize)> {
        let reach = cx.tol(REACH);
        let handle = self.parts().into_iter().filter(|&(_, at)| at.distance(p) <= reach).min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)));
        if let Some((part, _)) = handle {
            return Some((part, part.index()));
        }
        let gap = |path: &BezPath| path.segments().map(|piece| piece.nearest(p, 1e-3).distance_sq).fold(f64::INFINITY, f64::min);
        if gap(&self.path) > cx.tol(LEG_REACH).powi(2) || self.waypoints.len() >= MAX_WAYPOINTS {
            return None;
        }
        let nearest = self.spans.iter().map(gap).enumerate().min_by(|a, b| a.1.total_cmp(&b.1))?;
        Some((Part::Leg, nearest.0))
    }
}

/// A corner of an elbow: where it is, the directions of its two legs out of it, and the length of the shorter leg.
#[derive(Clone, Copy, Debug)]
struct Turn {
    at: Point,
    /// The sum of the two legs' unit directions: a point `r` along each leg from the corner is `at + inward * r`.
    inward: Vec2,
    room: f64,
}

impl Turn {
    fn at(corners: &[Point], i: usize) -> Option<Self> {
        let (before, at, after) = (*corners.get(i.checked_sub(1)?)?, *corners.get(i)?, *corners.get(i + 1)?);
        let (u, v) = (before - at, after - at);
        let room = u.hypot().min(v.hypot());
        (room > 1e-9).then(|| Self { at, inward: u / u.hypot() + v / v.hypot(), room })
    }

    /// Where the widget sits for corners of `radius`: at the center of the corner's arc, and no nearer the corner
    /// than `inset` along each leg.
    fn widget(&self, radius: f64, inset: f64) -> Point {
        self.at + self.inward * radius.min(self.room / 2.0).max(inset.min(self.room / 2.0))
    }

    /// How far `p` is into the corner, as a radius: negative beyond the corner.
    fn along(&self, p: Point) -> f64 {
        (p - self.at).dot(self.inward) / self.inward.hypot2().max(1e-9)
    }
}

/// The corners of an elbow after leg `i` of `corners` is moved across its length to the coordinate `to`: its `y` for
/// a level leg, its `x` for an upright one. A leg that ends on an end of the route keeps a lead out of that end, half
/// the leg long, and a new leg joins the lead to the moved part.
fn moved_leg(corners: &[Point], i: usize, to: f64) -> Vec<Point> {
    let (a, b) = (corners[i], corners[i + 1]);
    let level = (a.y - b.y).abs() <= (a.x - b.x).abs();
    let shift = |p: Point| if level { Point::new(p.x, to) } else { Point::new(to, p.y) };
    let (first, last) = (i == 0, i + 2 == corners.len());
    let mut out = corners[..i].to_vec();
    match (first, last) {
        (true, true) => {
            let (lead, tail) = (a.lerp(b, 0.25), a.lerp(b, 0.75));
            out.extend([a, lead, shift(lead), shift(tail), tail, b]);
        }
        (true, false) => {
            let lead = a.midpoint(b);
            out.extend([a, lead, shift(lead), shift(b)]);
        }
        (false, true) => {
            let tail = a.midpoint(b);
            out.extend([shift(a), shift(tail), tail, b]);
        }
        (false, false) => out.extend([shift(a), shift(b)]),
    }
    out.extend_from_slice(&corners[i + 2..]);
    tidy_corners(out)
}

/// `p` moved onto the nearest line through `from` at a multiple of 45°.
fn constrained(from: Point, p: Point) -> Point {
    let v = p - from;
    let step = std::f64::consts::FRAC_PI_4;
    let angle = (v.atan2() / step).round() * step;
    let along = Vec2::new(angle.cos(), angle.sin());
    from + along * v.dot(along)
}

/// A press on a part of a connector, until its release.
#[derive(Clone, Debug)]
pub struct ConnectorDrag {
    id: NodeId,
    part: Part,
    key: u64,
    pressed: Point,
    at: Point,
    /// Cmd was held at the press: a release without a move adds or removes a waypoint.
    cmd: bool,
    moved: bool,
    began: bool,
    /// The corners of the elbow at the press, when the press is on one.
    legs: Option<Vec<Point>>,
    /// Which leg the dragged leg is among the corners the drag has made: a lead out of an end comes before it.
    leg_now: Option<usize>,
    /// The corner whose widget the press is on.
    turn: Option<Turn>,
    /// The radius the connector kept when the drag of a corner widget began.
    radius: f64,
    /// The waypoints while the drag runs, with the one being dragged at `index`.
    waypoints: Vec<Point>,
    index: usize,
    snap: Snap,
    /// Where a dragged end would attach, once it can.
    target: Option<End>,
}

impl ConnectorDrag {
    /// The drag a press at `p` begins on a handle or a leg of a selected connector.
    pub fn hit(cx: &ToolContext, p: Point, mods: Mods) -> Option<Self> {
        Self::hit_with(cx, p, mods, false)
    }

    /// [`Self::hit`] for the Smart Connector tool when `ports_first`: an end that is attached is taken only with
    /// Cmd, since a plain press there is on its port and starts another connector.
    pub fn hit_with(cx: &ToolContext, p: Point, mods: Mods, ports_first: bool) -> Option<Self> {
        let left_to_tool =
            |handles: &Handles, part: Part| ports_first && !mods.cmd && matches!(part, Part::End(end) if handles.attached[usize::from(end)]);
        let mut found: Vec<_> = Handles::of(cx)
            .into_iter()
            .enumerate()
            .filter_map(|(ordinal, handles)| handles.part_at(cx, p).map(|found| (ordinal, handles, found)))
            .filter(|(_, handles, (part, _))| !left_to_tool(handles, *part))
            .collect();
        // A handle of any selected connector comes before the line of another that passes under it, and an end, a
        // waypoint or a corner before the middle of another's leg, as the canvas ranks them. The line itself takes
        // only a press with Cmd, which adds a waypoint; a plain press on it is the tool's.
        let on = |wanted: fn(Part) -> bool| found.iter().position(|(.., (part, _))| wanted(*part));
        let on_handle = on(|part| !matches!(part, Part::Leg | Part::Middle(_))).or_else(|| on(|part| part != Part::Leg));
        let at = on_handle.or_else(|| (mods.cmd && !found.is_empty()).then_some(0))?;
        let (ordinal, handles, (part, index)) = found.swap_remove(at);
        Some(Self::press(ordinal, &handles, part, index, p, mods))
    }

    /// The drag a press at `p` begins on `part` of `handles`, the selected connector at `ordinal`. `index` is where
    /// a waypoint added to the line there would go.
    fn press(ordinal: usize, handles: &Handles, part: Part, index: usize, p: Point, mods: Mods) -> Self {
        let mut waypoints = handles.stored.clone();
        match part {
            // The middle of an elbow's leg moves the leg: it adds no waypoint of its own.
            Part::Middle(_) if handles.legs.is_some() => {}
            Part::Middle(i) => waypoints.insert(i, handles.middles.iter().find(|m| m.0 == i).map_or(p, |m| m.1)),
            Part::Leg => waypoints.insert(index, p),
            _ => {}
        }
        Self {
            id: handles.id,
            part,
            key: part_key(ordinal, part),
            pressed: p,
            at: p,
            cmd: mods.cmd,
            moved: false,
            began: false,
            legs: handles.legs.clone(),
            leg_now: None,
            turn: match (part, &handles.legs) {
                (Part::Corner(i), Some(corners)) => Turn::at(corners, i),
                _ => None,
            },
            radius: 0.0,
            waypoints,
            index,
            snap: Snap::default(),
            target: None,
        }
    }

    /// Whether a dragged end attaches to a whole shape it is dropped inside, away from its outline and ports: the
    /// Smart Connector tool's Attach to Whole Shapes option, on unless this turns it off.
    pub fn whole_shapes(mut self, on: bool) -> Self {
        self.snap.float = on;
        self
    }

    /// The number of the part the press took ([`part_key`]).
    pub fn key(&self) -> u64 {
        self.key
    }

    /// The connector pressed and the waypoint the press holds, which the keyboard then acts on. An end holds none.
    pub fn waypoint(&self) -> Option<(NodeId, usize)> {
        (!matches!(self.part, Part::End(_) | Part::Corner(_)) && self.legs.is_none()).then_some((self.id, self.index))
    }

    /// The connector whose line, not an end or a waypoint, the press is on.
    pub fn line(&self) -> Option<NodeId> {
        matches!(self.part, Part::Leg | Part::Middle(_)).then_some(self.id)
    }

    /// Whether the press has moved far enough to drag.
    pub fn moved(&self) -> bool {
        self.moved
    }

    /// Where the pointer last was.
    pub fn at(&self) -> Point {
        self.at
    }

    pub fn drag(&mut self, cx: &ToolContext, p: Point, mods: Mods) -> Vec<Action> {
        self.at = p;
        if !self.moved && self.pressed.distance(p) < cx.tol(SLOP) {
            return vec![];
        }
        self.moved = true;
        let Some(node) = cx.doc.node(self.id).filter(|node| cx.doc.is_editable(node.id)) else { return vec![] };
        let (Some(connector), Some(ends)) = (node.extras().connector, connector_ends(node)) else { return vec![] };
        if let Part::End(last) = self.part {
            let neighbour = if last { self.waypoints.last().copied().unwrap_or(ends[0]) } else { self.waypoints.first().copied().unwrap_or(ends[1]) };
            self.snap.hint = None;
            let mut end = if mods.alt { End { at: p, binding: None } } else { self.snap.at(cx, p) };
            if mods.shift && end.binding.is_none() {
                end.at = constrained(neighbour, end.at);
            }
            let other = if last { End { at: ends[0], binding: connector.start } } else { End { at: ends[1], binding: connector.end } };
            let [from, to] = if last { route_ends(cx, other, end, [true, false]) } else { route_ends(cx, end, other, [false, true]) };
            let same_object =
                other.binding.zip(end.binding).is_some_and(|(a, b)| a.object == b.object && (a.port == Port::Auto || b.port == Port::Auto));
            self.target = (!same_object && from.at.distance(to.at) >= cx.tol(2.0)).then_some(end);
            return vec![];
        }
        if let Part::Corner(_) = self.part {
            let Some(turn) = self.turn else { return vec![] };
            let mut out = vec![];
            if !self.began {
                self.began = true;
                self.radius = connector.radius.unwrap_or(CORNER_RADIUS);
                out.push(Action::Begin("Corner Radius".into()));
            }
            // The radius changes by as much as the pointer has moved along the line from the corner through its
            // widget. The widget of a tight corner stands further in or out than the radius the connector keeps, so
            // the radius is not read from where the pointer is.
            let radius = (self.radius + turn.along(p) - turn.along(self.pressed)).clamp(0.0, MAX_RADIUS);
            let radius = (radius * 100.0).round() / 100.0;
            out.push(Action::Preview("connector.set".into(), json!({"id": self.id, "radius": radius})));
            return out;
        }
        if let (Some(corners), Part::Middle(i)) = (&self.legs, self.part) {
            let Some((a, b)) = corners.get(i).copied().zip(corners.get(i + 1).copied()) else { return vec![] };
            let level = (a.y - b.y).abs() <= (a.x - b.x).abs();
            let across = |q: Point| if level { q.y } else { q.x };
            let mut to = across(a) + across(p) - across(self.pressed);
            if !mods.alt {
                // The leg is drawn into line with the corners and ends beside it, where the route is then simpler.
                let pull = cx.tol(MAGNET);
                let others = corners.iter().enumerate().filter(|&(at, _)| at != i && at != i + 1).map(|(_, q)| across(*q));
                to = others.filter(|c| (c - to).abs() <= pull).min_by(|c, d| (c - to).abs().total_cmp(&(d - to).abs())).unwrap_or(to);
            }
            let moved = moved_leg(corners, i, to);
            if moved.len() > MAX_WAYPOINTS + 2 {
                return vec![];
            }
            let along = |q: Point| if level { q.x } else { q.y };
            let middle = along(a.midpoint(b));
            self.leg_now = moved.windows(2).position(|leg| {
                let (from, until) = (along(leg[0]).min(along(leg[1])), along(leg[0]).max(along(leg[1])));
                across(leg[0]) == to && across(leg[1]) == to && from <= middle && middle <= until
            });
            let mut out = vec![];
            if !self.began {
                self.began = true;
                out.push(Action::Begin("Smart Connector Segment".into()));
            }
            let list: Vec<[f64; 2]> = moved[1..moved.len() - 1].iter().map(|w| [w.x, w.y]).collect();
            out.push(Action::Preview("connector.set".into(), json!({"id": self.id, "waypoints": list})));
            return out;
        }
        let stops: Vec<Point> = std::iter::once(ends[0]).chain(self.waypoints.iter().copied()).chain(std::iter::once(ends[1])).collect();
        let (before, after) = (stops[self.index], stops[self.index + 2]);
        let [from, to] = route_ends(cx, End { at: ends[0], binding: connector.start }, End { at: ends[1], binding: connector.end }, [true; 2]);
        let route = |waypoints: &[Point]| connector.route.path_through(from, to, waypoints, Some(0.0)).to_bezpath();
        let mut waypoints = self.waypoints.clone();
        let mut place = if mods.shift { constrained(before, p) } else { p };
        if !mods.shift && !mods.alt {
            // The waypoint is drawn into line with its neighbours and with the corners the route has without it.
            let mut others = waypoints.clone();
            others.remove(self.index);
            let corners = route(&others).elements().iter().filter_map(|el| el.end_point()).collect::<Vec<_>>();
            let pull = cx.tol(MAGNET);
            let nearest = |value: f64, of: fn(&Point) -> f64| {
                [before, after]
                    .iter()
                    .chain(&corners)
                    .map(of)
                    .filter(|c| (c - value).abs() <= pull)
                    .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
            };
            place.x = nearest(place.x, |c| c.x).unwrap_or(place.x);
            place.y = nearest(place.y, |c| c.y).unwrap_or(place.y);
        }
        waypoints[self.index] = place;
        if !mods.alt {
            // A waypoint the route passes through without it is not needed: the route is the simpler one.
            let reach = cx.tol(SIMPLIFY).powi(2);
            // So is one the route only runs out to and straight back from.
            let spike = |waypoints: &[Point], i: usize| {
                let corners: Vec<Point> = route(waypoints).elements().iter().filter_map(|el| el.end_point()).collect();
                corners.windows(3).any(|w| {
                    let (out, back) = (w[1] - w[0], w[2] - w[1]);
                    w[1].distance(waypoints[i]) < 1e-9
                        && out.dot(back) < 0.0
                        && craft_geom::Line::new(w[0], w[1]).nearest(w[2], 1e-6).distance_sq <= reach
                })
            };
            while let Some(spare) = (0..waypoints.len()).find(|&i| {
                let mut without = waypoints.clone();
                let waypoint = without.remove(i);
                spike(&waypoints, i) || route(&without).segments().any(|piece| piece.nearest(waypoint, 1e-3).distance_sq <= reach)
            }) {
                waypoints.remove(spare);
            }
        }
        let mut out = vec![];
        if !self.began {
            self.began = true;
            out.push(Action::Begin("Smart Connector Waypoint".into()));
        }
        let list: Vec<[f64; 2]> = waypoints.iter().map(|w| [w.x, w.y]).collect();
        out.push(Action::Preview("connector.set".into(), json!({"id": self.id, "waypoints": list})));
        out
    }

    pub fn finish(self) -> Vec<Action> {
        if self.began {
            return vec![Action::Commit];
        }
        if let (Part::End(last), true, Some(end)) = (self.part, self.moved, self.target) {
            // The corners beside the moved end are found again, as for a connector that is being drawn.
            return vec![Action::Exec(
                "connector.set".into(),
                json!({"id": self.id, if last { "end" } else { "start" }: end.params(), "reroute": true}),
            )];
        }
        if self.moved || !self.cmd || self.legs.is_some() {
            return vec![];
        }
        let mut waypoints = self.waypoints;
        match self.part {
            Part::Waypoint(i) if i < waypoints.len() => {
                waypoints.remove(i);
            }
            // The press already holds the new waypoint.
            Part::Middle(_) | Part::Leg => {}
            _ => return vec![],
        }
        let list: Vec<[f64; 2]> = waypoints.iter().map(|w| [w.x, w.y]).collect();
        vec![Action::Exec("connector.set".into(), json!({"id": self.id, "waypoints": list}))]
    }

    pub fn cancel(self) -> Vec<Action> {
        if self.began { vec![Action::Cancel] } else { vec![] }
    }

    /// What a dragged end shows: the route it would give and where it would attach.
    pub fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let (Part::End(last), Some(end)) = (self.part, self.target) else { return vec![] };
        let Some(node) = cx.doc.node(self.id) else { return vec![] };
        let (Some(connector), Some(ends)) = (node.extras().connector, connector_ends(node)) else { return vec![] };
        let other = if last { End { at: ends[0], binding: connector.start } } else { End { at: ends[1], binding: connector.end } };
        let (first, second) = if last { (other, end) } else { (end, other) };
        let [from, to] = route_ends(cx, first, second, [last, !last]);
        let waypoints = match &self.legs {
            Some(corners) if corners.len() > 2 => {
                let ends = [(from, first.binding.map(|b| b.object)), (to, second.binding.map(|b| b.object))];
                waypoints_reattached(cx.doc, &cx.doc.symbol_boxes(), connector.route, ends, &corners[1..corners.len() - 1], last)
            }
            // A level elbow has no corners to keep: the way is found as for a new connector.
            Some(_) => {
                let objects = [first.binding.map(|b| b.object), second.binding.map(|b| b.object)];
                waypoints_around(cx.doc, &cx.doc.symbol_boxes(), connector.route, from, to, objects)
            }
            None => self.waypoints.clone(),
        };
        let path = connector.route.path_through(from, to, &waypoints, connector.radius).to_bezpath();
        let mut overlays = vec![Overlay::Path { path, color: cx.smart_guide_color, width: 1.0, dashed: false }];
        let dragged = if last { to.at } else { from.at };
        end_marks(cx, &mut overlays, &[(end, dragged)], self.snap.hint);
        overlays
    }
}

/// What a key did to a handle of a selected connector: the actions to run, as one undo step, and the handle that
/// holds the keyboard after them ([`part_key`]) when it is no longer the one the key was pressed on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keyed {
    pub actions: Vec<Action>,
    pub focus: Option<u64>,
}

/// The handle of the selected connectors that `key` numbers ([`part_key`]), and where it is.
fn handle_of(cx: &ToolContext, key: u64) -> Option<(Part, Point)> {
    Handles::of(cx).iter().enumerate().find_map(|(ordinal, handles)| handles.parts().into_iter().find(|(part, _)| part_key(ordinal, *part) == key))
}

/// The press on handle `key` that a key makes in place of the pointer, and where the handle is. The press is on the
/// handle the key names, whatever else a pointer there would take: another handle or connector can be at its place.
fn keyed_press(cx: &ToolContext, key: u64, mods: Mods) -> Option<(ConnectorDrag, Point)> {
    Handles::of(cx).iter().enumerate().find_map(|(ordinal, handles)| {
        let (part, at) = handles.parts().into_iter().find(|(part, _)| part_key(ordinal, *part) == key)?;
        Some((ConnectorDrag::press(ordinal, handles, part, part.index(), at, mods), at))
    })
}

/// `part` of the connector that `key` names a handle of.
fn sibling(key: u64, part: Part) -> u64 {
    part_key((key >> 16) as usize, part)
}

/// An arrow key on handle `key`: the drag of that handle by the keyboard increment toward `direction` (a unit
/// vector; ten times with Shift, a tenth with Cmd), as one undo step. A waypoint and an elbow's leg move exactly
/// that far, without being drawn into line; a plus sign becomes a waypoint that far from it; a corner widget makes
/// the radius the connector keeps that much larger when `larger` is true (Right and Up on the screen) and that much
/// smaller otherwise. An end moves freely and attaches where the
/// move brings it nearer to a port or an outline within the pointer's reach of it, so a move away from where it is
/// attached lets go.
pub fn nudge(cx: &ToolContext, key: u64, direction: Vec2, larger: bool, mods: Mods) -> Keyed {
    nudge_with(cx, key, direction, larger, mods, true)
}

/// [`nudge`] with the Smart Connector tool's Attach to Whole Shapes option as `whole_shapes`: off, an end moved into
/// a shape, away from its outline and ports, stays free.
pub fn nudge_with(cx: &ToolContext, key: u64, direction: Vec2, larger: bool, mods: Mods, whole_shapes: bool) -> Keyed {
    let step = crate::context::nudge_step(cx.keyboard_increment, mods.shift, mods.cmd);
    let Some((drag, at)) = keyed_press(cx, key, Mods::default()) else { return Keyed::default() };
    let mut drag = drag.whole_shapes(whole_shapes);
    if let Part::Corner(_) = drag.part {
        // From the radius the connector keeps, not from where the widget is: in a tight corner it stays a little
        // inside the corner, further in than the radius it shows.
        let Some(connector) = cx.doc.node(drag.id).and_then(|node| node.extras().connector) else { return Keyed::default() };
        let was = connector.radius.unwrap_or(CORNER_RADIUS);
        let radius = ((was + if larger { step } else { -step }).clamp(0.0, MAX_RADIUS) * 100.0).round() / 100.0;
        if radius == was {
            return Keyed::default();
        }
        let set = Action::Preview("connector.set".into(), json!({"id": drag.id, "radius": radius}));
        return Keyed { actions: vec![Action::Begin("Corner Radius".into()), set, Action::Commit], focus: None };
    }
    drag.moved = true;
    let (to, free) = (at + direction * step, Mods { alt: true, ..Mods::default() });
    let ended = matches!(drag.part, Part::End(_));
    let mut actions = drag.drag(cx, to, if ended { Mods::default() } else { free });
    // Without a place to go, as beside the shape its other end is attached to as a whole, it moves freely too.
    if ended && drag.target.is_none_or(|end| end.binding.is_some() && end.at.distance(to) >= end.at.distance(at)) {
        drag.drag(cx, to, free);
    }
    let focus = match (drag.part, &drag.legs) {
        (Part::Middle(i), None) => Some(sibling(key, Part::Waypoint(i))),
        // A leg that got a lead out of an end is further along the route than it was.
        (Part::Middle(_), Some(_)) => drag.leg_now.map(|leg| sibling(key, Part::Middle(leg))),
        _ => None,
    };
    actions.extend(drag.finish());
    Keyed { focus: focus.filter(|_| !actions.is_empty()), actions }
}

/// Enter or Space on handle `key`: a plus sign becomes a waypoint where it is. The other handles have nothing to
/// activate.
pub fn activate(cx: &ToolContext, key: u64) -> Keyed {
    match handle_of(cx, key) {
        Some((Part::Middle(i), _)) => match keyed_press(cx, key, Mods { cmd: true, ..Mods::default() }) {
            Some((drag, _)) if drag.legs.is_none() => Keyed { actions: drag.finish(), focus: Some(sibling(key, Part::Waypoint(i))) },
            _ => Keyed::default(),
        },
        _ => Keyed::default(),
    }
}

/// Delete or Backspace on handle `key`: a waypoint is removed, and the plus sign in its place holds the keyboard.
/// The other handles are not deleted: `None`, so the key reaches the selection.
pub fn delete(cx: &ToolContext, key: u64) -> Option<Keyed> {
    let (Part::Waypoint(i), _) = handle_of(cx, key)? else { return None };
    let (drag, _) = keyed_press(cx, key, Mods { cmd: true, ..Mods::default() })?;
    Some(Keyed { actions: drag.finish(), focus: Some(sibling(key, Part::Middle(i))) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{cx, paint};
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::connector::{Attachment, Binding, Connector, Route};
    use vectorcraft_doc::{Appearance, Node};

    /// Two squares joined by an elbow connector from the first's right side to the second's left side, selected.
    fn joined() -> (Document, Selection, NodeId, [NodeId; 2]) {
        joined_by(Route::Elbow)
    }

    fn joined_by(route: Route) -> (Document, Selection, NodeId, [NodeId; 2]) {
        let mut doc = Document::new(600.0, 400.0);
        let layer = doc.layers[0].id;
        let mut boxes = [NodeId(0); 2];
        for (slot, x) in boxes.iter_mut().zip([100.0, 400.0]) {
            let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 100.0, x + 60.0, 160.0)), Appearance::default_art());
            *slot = doc.insert(Some(layer), usize::MAX, node).unwrap();
        }
        let start = Binding { object: boxes[0], port: Port::Right };
        let end = Binding { object: boxes[1], port: Port::Left };
        let symbols = doc.symbol_boxes();
        let (a, a_dir) = start.resolve(&doc, &symbols).unwrap();
        let (b, b_dir) = end.resolve(&doc, &symbols).unwrap();
        let path = route.path_between(Attachment { at: a, direction: a_dir }, Attachment { at: b, direction: b_dir });
        let mut node = Node::path(doc.alloc_id(), path, Appearance::default_art());
        node.extras_mut().connector = Some(Connector { route, start: Some(start), end: Some(end), keep_copied_route: false, radius: None });
        let id = doc.insert(Some(layer), usize::MAX, node).unwrap();
        let mut selection = Selection::default();
        selection.set([id]);
        (doc, selection, id, boxes)
    }

    fn waypoints(action: &Action) -> Vec<[f64; 2]> {
        let (Action::Preview(command, params) | Action::Exec(command, params)) = action else { panic!("{action:?}") };
        assert_eq!(command, "connector.set");
        serde_json::from_value(params["waypoints"].clone()).unwrap()
    }

    #[test]
    fn a_selected_connector_offers_its_ends_and_a_new_waypoint_and_nothing_else_is_selected_with_it() {
        let (doc, mut selection, id, boxes) = joined();
        let paint = paint();
        let handles = Handles::of(&cx(&doc, &selection, &paint));
        assert_eq!(handles.len(), 1);
        let parts = handles[0].parts();
        assert_eq!(parts.iter().filter(|(part, _)| matches!(part, Part::End(_))).count(), 2);
        assert_eq!(parts.iter().filter(|(part, _)| matches!(part, Part::Middle(_))).count(), 1, "one leg, so one handle in its middle");
        assert!(only_connectors(&doc, &selection));
        selection.set([id, boxes[0]]);
        assert!(!only_connectors(&doc, &selection));
        assert!(Handles::of(&cx(&doc, &selection, &paint)).is_empty(), "a mixed selection keeps the ordinary box");
    }

    #[test]
    fn dragging_the_middle_of_an_elbows_leg_moves_the_leg_and_a_leg_on_an_end_keeps_a_lead_out_of_it() {
        let (mut doc, selection, id, _) = joined();
        let paint = paint();
        // The elbow is one level leg from (160, 130) to (400, 130), and both its ends are fixed: moved down, it keeps
        // a lead out of each end and two new legs join the leads to the moved part.
        let ctx = cx(&doc, &selection, &paint);
        let middle = Handles::of(&ctx)[0].middles[0].1;
        assert!(ConnectorDrag::hit(&ctx, middle, Mods::default()).unwrap().finish().is_empty(), "a press without a move changes nothing");
        assert!(
            ConnectorDrag::hit(&ctx, Point::new(170.0, 130.0), Mods { cmd: true, ..Mods::default() }).is_none(),
            "an elbow's line takes no waypoint"
        );
        let mut drag = ConnectorDrag::hit(&ctx, middle, Mods::default()).unwrap();
        let first = drag.drag(&ctx, middle + Vec2::new(9.0, 50.0), Mods::default());
        assert!(matches!(&first[0], Action::Begin(_)));
        let moved = waypoints(&first[1]);
        assert_eq!(moved, [[220.0, 130.0], [220.0, 180.0], [340.0, 180.0], [340.0, 130.0]], "only the leg's level follows the pointer");
        assert_eq!(drag.drag(&ctx, middle + Vec2::new(9.0, 55.0), Mods::default()).len(), 1, "one step holds the whole drag");
        assert!(drag.waypoint().is_none(), "a leg is not a waypoint for the keyboard");
        assert!(matches!(drag.finish()[..], [Action::Commit]));

        // The leg in the middle has a leg on each side, so it moves and they stretch: no leg is added.
        doc.node_mut(id).unwrap().extras_mut().connector_waypoints = moved.iter().map(|w| Point::new(w[0], w[1])).collect();
        let ctx = cx(&doc, &selection, &paint);
        let handles = &Handles::of(&ctx)[0];
        assert_eq!((handles.middles.len(), handles.waypoints.len()), (5, 0), "a handle on each leg and none on the waypoints");
        let low = Point::new(280.0, 180.0);
        let mut drag = ConnectorDrag::hit(&ctx, low, Mods::default()).unwrap();
        let down = drag.drag(&ctx, low + Vec2::new(0.0, 40.0), Mods::default());
        assert_eq!(waypoints(down.last().unwrap()), [[220.0, 130.0], [220.0, 220.0], [340.0, 220.0], [340.0, 130.0]]);
        // Near the level of the ends it is drawn onto it, and the route is the single leg again. Alt leaves it be.
        let free = drag.drag(&ctx, Point::new(280.0, 133.0), Mods { alt: true, ..Mods::default() });
        assert_eq!(waypoints(free.last().unwrap()).len(), 4);
        let flat = drag.drag(&ctx, Point::new(280.0, 133.0), Mods::default());
        assert!(waypoints(flat.last().unwrap()).is_empty());
    }

    #[test]
    fn dragging_a_middle_adds_a_waypoint_as_one_step_and_a_cmd_press_adds_or_removes_one() {
        let (mut doc, selection, id, _) = joined_by(Route::Straight);
        let paint = paint();
        let middle = Handles::of(&cx(&doc, &selection, &paint))[0].middles[0].1;
        let ctx = cx(&doc, &selection, &paint);
        let mut drag = ConnectorDrag::hit(&ctx, middle, Mods::default()).unwrap();
        assert!(drag.drag(&ctx, middle + Vec2::new(1.0, 0.0), Mods::default()).is_empty(), "a press that barely moves does nothing");
        let to = middle + Vec2::new(40.0, 13.0);
        let first = drag.drag(&ctx, to, Mods::default());
        assert!(matches!(&first[0], Action::Begin(_)));
        assert_eq!(waypoints(&first[1]), [[to.x, to.y]]);
        let next = drag.drag(&ctx, to + Vec2::new(5.0, 0.0), Mods::default());
        assert_eq!(next.len(), 1, "one step holds the whole drag");
        assert!(matches!(drag.finish()[..], [Action::Commit]));

        // A plain press without a move changes nothing; with Cmd it adds a waypoint on the leg.
        assert!(ConnectorDrag::hit(&ctx, middle, Mods::default()).unwrap().finish().is_empty());
        let cmd = Mods { cmd: true, ..Mods::default() };
        let leg = Point::new(170.0, 130.0);
        assert!(ConnectorDrag::hit(&ctx, leg, Mods::default()).is_none(), "a plain press on the line is left to the tool");
        let added = ConnectorDrag::hit(&ctx, leg, cmd).unwrap().finish();
        assert_eq!(waypoints(&added[0]), [[leg.x, leg.y]]);

        // With Cmd, a press on that waypoint removes it; dragged back between its neighbours it goes too.
        doc.node_mut(id).unwrap().extras_mut().connector_waypoints = vec![Point::new(250.0, 60.0)];
        let ctx = cx(&doc, &selection, &paint);
        let removed = ConnectorDrag::hit(&ctx, Point::new(250.0, 60.0), cmd).unwrap().finish();
        assert!(waypoints(&removed[0]).is_empty());
        let mut back = ConnectorDrag::hit(&ctx, Point::new(250.0, 60.0), Mods::default()).unwrap();
        let ends = Handles::of(&ctx)[0].ends;
        let actions = back.drag(&ctx, ends[0].midpoint(ends[1]), Mods::default());
        assert!(waypoints(actions.last().unwrap()).is_empty());
        assert!(matches!(back.cancel()[..], [Action::Cancel]));
    }

    #[test]
    fn a_dragged_waypoint_is_drawn_into_line_and_a_waypoint_the_route_does_not_need_is_dropped() {
        let (mut doc, selection, id, _) = joined_by(Route::Straight);
        let paint = paint();
        // The line runs from (160, 130) to (400, 130) through two waypoints above it.
        doc.node_mut(id).unwrap().extras_mut().connector_waypoints = vec![Point::new(200.0, 60.0), Point::new(340.0, 60.0)];
        let ctx = cx(&doc, &selection, &paint);
        let mut drag = ConnectorDrag::hit(&ctx, Point::new(340.0, 60.0), Mods::default()).unwrap();
        // With Alt it goes where the pointer is; without, it is drawn onto its neighbour's level.
        let free = drag.drag(&ctx, Point::new(330.0, 65.0), Mods { alt: true, ..Mods::default() });
        assert_eq!(waypoints(free.last().unwrap()), [[200.0, 60.0], [330.0, 65.0]]);
        let near = drag.drag(&ctx, Point::new(330.0, 65.0), Mods::default());
        assert_eq!(waypoints(near.last().unwrap()), [[200.0, 60.0], [330.0, 60.0]]);
        // The other one, dragged onto the line between its neighbours, is not needed: only its neighbour is left.
        let mut down = ConnectorDrag::hit(&ctx, Point::new(200.0, 60.0), Mods::default()).unwrap();
        let flat = down.drag(&ctx, Point::new(250.0, 95.0), Mods::default());
        assert_eq!(waypoints(flat.last().unwrap()), [[340.0, 60.0]]);
    }

    #[test]
    fn a_rounded_elbow_has_one_corner_widget_and_dragging_it_sets_the_radius_of_all_its_corners() {
        let (mut doc, selection, id, _) = joined_by(Route::Rounded);
        let paint = paint();
        // A leg pushed down below the line of the ends gives the elbow four corners.
        doc.node_mut(id).unwrap().extras_mut().connector_waypoints =
            [(220.0, 130.0), (220.0, 250.0), (340.0, 250.0), (340.0, 130.0)].map(Point::from).to_vec();
        let ctx = cx(&doc, &selection, &paint);
        let handles = &Handles::of(&ctx)[0];
        assert_eq!(handles.corners.len(), 1, "one widget stands for all four corners");
        // It is inside the corner it is on: on the side both of the corner's legs run to.
        let (legs, (i, widget)) = (handles.legs.as_ref().unwrap(), handles.corners[0]);
        let corner = legs[i];
        let inward = (legs[i - 1] - corner).normalize() + (legs[i + 1] - corner).normalize();
        assert!((widget - corner).dot(inward) > 0.0, "{widget:?}");
        let radius = |action: &Action| match action {
            Action::Preview(command, params) if command == "connector.set" => params["radius"].as_f64().unwrap(),
            other => panic!("{other:?}"),
        };
        let mut drag = ConnectorDrag::hit(&ctx, widget, Mods::default()).unwrap();
        let wider = drag.drag(&ctx, corner + inward * 30.0, Mods::default());
        assert!(matches!(&wider[0], Action::Begin(_)));
        let (far, near) = (radius(&wider[1]), radius(drag.drag(&ctx, corner + inward * 12.0, Mods::default()).last().unwrap()));
        assert!(far > near && near > 0.0, "further from the corner is a larger radius: {far} and {near}");
        assert_eq!(radius(drag.drag(&ctx, corner - inward * 20.0, Mods::default()).last().unwrap()), 0.0, "past the corner it is sharp");
        assert!(drag.waypoint().is_none() && drag.line().is_none());
        assert!(matches!(drag.finish()[..], [Action::Commit]));
        // A sharp elbow has no corner widgets.
        let (doc, selection, ..) = joined();
        assert!(Handles::of(&cx(&doc, &selection, &paint))[0].corners.is_empty());
    }

    #[test]
    fn a_key_acts_on_the_handle_it_is_on_and_changes_a_corner_from_the_radius_the_connector_keeps() {
        let (mut doc, selection, id, _) = joined_by(Route::Straight);
        let paint = paint();
        // A waypoint on the connector's start, where a pointer takes the end.
        doc.node_mut(id).unwrap().extras_mut().connector_waypoints = vec![Point::new(160.0, 130.0), Point::new(250.0, 60.0)];
        let ctx = cx(&doc, &selection, &paint);
        let removed = delete(&ctx, part_key(0, Part::Waypoint(0))).expect("the waypoint takes Delete");
        assert_eq!(waypoints(&removed.actions[0]), [[250.0, 60.0]]);
        assert!(delete(&ctx, part_key(0, Part::End(false))).is_none(), "an end leaves Delete to the selection");

        // A sharp rounded elbow: its widget stays inside the corner, further in than the radius it shows.
        let (mut doc, selection, id, _) = joined_by(Route::Rounded);
        let node = doc.node_mut(id).unwrap();
        node.extras_mut().connector_waypoints = [(220.0, 130.0), (220.0, 250.0), (340.0, 250.0), (340.0, 130.0)].map(Point::from).to_vec();
        node.extras_mut().connector.as_mut().unwrap().radius = Some(0.0);
        let ctx = cx(&doc, &selection, &paint);
        let handles = &Handles::of(&ctx)[0];
        let (i, widget) = handles.corners[0];
        let shown = Turn::at(handles.legs.as_ref().unwrap(), i).unwrap().along(widget);
        let key = part_key(0, Part::Corner(i));
        let radius = |keyed: Keyed| {
            keyed.actions.iter().find_map(|action| match action {
                Action::Preview(_, params) => params["radius"].as_f64(),
                _ => None,
            })
        };
        assert_eq!(radius(nudge(&ctx, key, Vec2::new(-1.0, 0.0), false, Mods::default())), None, "a sharp corner has no radius to lose");
        let wider = radius(nudge(&ctx, key, Vec2::new(1.0, 0.0), true, Mods::default())).unwrap();
        assert!(wider > 0.0 && wider < shown, "one step up from sharp, not from where the widget stands: {wider} and {shown}");
    }

    /// An elbow with two free ends that was turned a quarter is drawn upright first, where the route from its ends
    /// would start level: its leg handles are on the legs it is drawn with. That holds too when it keeps a waypoint
    /// that is not one of its corners, as a straight connector with a waypoint does once it is made an elbow.
    #[test]
    fn a_turned_elbow_with_free_ends_has_its_handles_on_the_legs_it_is_drawn_with() {
        let drawn = [(100.0, 100.0), (100.0, 200.0), (300.0, 200.0), (300.0, 300.0)].map(Point::from);
        for (route, kept) in [(Route::Elbow, None), (Route::Rounded, None), (Route::Elbow, Some(Point::new(150.0, 260.0)))] {
            let mut doc = Document::new(600.0, 400.0);
            let layer = doc.layers[0].id;
            let (from, to) = (Attachment::free(drawn[0]), Attachment::free(drawn[3]));
            // The line through those corners, kept without waypoints as a turned connector keeps its line.
            let line = route.path_through(from, to, &drawn[1..3], None);
            let mut node = Node::path(doc.alloc_id(), line, Appearance::default_art());
            node.extras_mut().connector = Some(Connector { route, start: None, end: None, keep_copied_route: false, radius: None });
            node.extras_mut().connector_waypoints = kept.into_iter().collect();
            let id = doc.insert(Some(layer), usize::MAX, node).unwrap();
            doc.connectors = true;
            let mut selection = Selection::default();
            selection.set([id]);
            let paint = paint();
            let ctx = cx(&doc, &selection, &paint);
            let handles = &Handles::of(&ctx)[0];
            let legs = handles.legs.as_ref().unwrap();
            assert!(!handles.middles.is_empty(), "{route:?} {kept:?}");
            assert_eq!(legs.len(), drawn.len(), "{route:?}: {legs:?}");
            assert!(legs.iter().zip(&drawn).all(|(leg, corner)| leg.distance(*corner) < 1e-6), "{route:?}: {legs:?}");
            let on_line =
                |p: Point| drawn.windows(2).any(|leg| (p - leg[0]).cross(leg[1] - leg[0]).abs() < 1e-6 && (p - leg[0]).dot(p - leg[1]) <= 0.0);
            assert!(handles.middles.iter().all(|&(_, middle)| on_line(middle)), "{route:?}: {:?}", handles.middles);
        }
    }

    /// A copy of an elbow that lost the shape at one end keeps the line it was drawn with, which has two corners
    /// where the route from its ends has one: its handles are on that line.
    #[test]
    fn a_copied_elbow_that_keeps_its_route_has_its_handles_on_the_line_it_is_drawn_with() {
        for route in [Route::Elbow, Route::Rounded] {
            let mut doc = Document::new(600.0, 600.0);
            let layer = doc.layers[0].id;
            let mut boxes = [NodeId(0); 2];
            for (slot, at) in boxes.iter_mut().zip([100.0, 300.0]) {
                let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(at, at, at + 60.0, at + 60.0)), Appearance::default_art());
                *slot = doc.insert(Some(layer), usize::MAX, node).unwrap();
            }
            let start = Binding { object: boxes[0], port: Port::Bottom };
            let end = Binding { object: boxes[1], port: Port::Top };
            let symbols = doc.symbol_boxes();
            let (a, a_dir) = start.resolve(&doc, &symbols).unwrap();
            let (b, b_dir) = end.resolve(&doc, &symbols).unwrap();
            let line = route.path_between(Attachment { at: a, direction: a_dir }, Attachment { at: b, direction: b_dir });
            let drawn = vectorcraft_doc::connector::drawn_corners(&line.to_bezpath()).unwrap();
            // The copy made with the upper box alone: its end is free where the lower box's port was.
            let mut node = Node::path(doc.alloc_id(), line, Appearance::default_art());
            node.extras_mut().connector = Some(Connector { route, start: Some(start), end: None, keep_copied_route: true, radius: None });
            let id = doc.insert(Some(layer), usize::MAX, node).unwrap();
            doc.connectors = true;
            let mut selection = Selection::default();
            selection.set([id]);
            let paint = paint();
            let ctx = cx(&doc, &selection, &paint);
            let routed = Route::Elbow.path_between(Attachment { at: a, direction: a_dir }, Attachment::free(b)).to_bezpath();
            assert_ne!(routed.elements().len(), drawn.len(), "{route:?}: the route from the ends turns another number of times");
            let handles = &Handles::of(&ctx)[0];
            let legs = handles.legs.as_ref().unwrap();
            assert_eq!(legs.len(), drawn.len(), "{route:?}: {legs:?}");
            let on_line =
                |p: Point| drawn.windows(2).any(|leg| (p - leg[0]).cross(leg[1] - leg[0]).abs() < 1e-6 && (p - leg[0]).dot(p - leg[1]) <= 0.0);
            assert!(!handles.middles.is_empty() && handles.middles.iter().all(|&(_, middle)| on_line(middle)), "{route:?}: {:?}", handles.middles);
        }
    }

    /// A press on a handle of one selected connector takes it where the line of another, selected before it, passes
    /// under the handle.
    #[test]
    fn a_handle_is_pressed_through_the_line_of_another_selected_connector() {
        let mut doc = Document::new(600.0, 400.0);
        let layer = doc.layers[0].id;
        let mut wire = |from: (f64, f64), to: (f64, f64)| {
            let line = Route::Straight.path_between(Attachment::free(from.into()), Attachment::free(to.into()));
            let mut node = Node::path(doc.alloc_id(), line, Appearance::default_art());
            node.extras_mut().connector = Some(Connector { route: Route::Straight, start: None, end: None, keep_copied_route: false, radius: None });
            doc.insert(Some(layer), usize::MAX, node).unwrap()
        };
        let (level, upright) = (wire((0.0, 50.0), (300.0, 50.0)), wire((100.0, 50.0), (100.0, 150.0)));
        doc.connectors = true;
        let mut selection = Selection::default();
        selection.set([level, upright]);
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let drag = ConnectorDrag::hit(&ctx, Point::new(100.0, 50.0), Mods::default()).expect("the end under the pointer");
        assert_eq!((drag.id, drag.part), (upright, Part::End(false)));
    }

    /// An end of one selected connector takes the press where the middle of a leg of another, selected before it, is
    /// under it too, as the canvas ranks the two handles.
    #[test]
    fn an_end_is_pressed_before_the_middle_of_another_connectors_leg() {
        let mut doc = Document::new(600.0, 400.0);
        let layer = doc.layers[0].id;
        let mut wire = |route: Route, from: (f64, f64), to: (f64, f64)| {
            let line = route.path_between(Attachment::free(from.into()), Attachment::free(to.into()));
            let mut node = Node::path(doc.alloc_id(), line, Appearance::default_art());
            node.extras_mut().connector = Some(Connector { route, start: None, end: None, keep_copied_route: false, radius: None });
            doc.insert(Some(layer), usize::MAX, node).unwrap()
        };
        let (elbow, straight) = (wire(Route::Elbow, (0.0, 50.0), (300.0, 50.0)), wire(Route::Straight, (150.0, 50.0), (150.0, 150.0)));
        doc.connectors = true;
        let mut selection = Selection::default();
        selection.set([elbow, straight]);
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let middle = Handles::of(&ctx)[0].middles.iter().map(|&(_, at)| at).find(|at| at.distance(Point::new(150.0, 50.0)) < 1e-6);
        assert!(middle.is_some(), "the elbow's leg has its middle under the other connector's start");
        let drag = ConnectorDrag::hit(&ctx, Point::new(150.0, 50.0), Mods::default()).expect("the end under the pointer");
        assert_eq!((drag.id, drag.part), (straight, Part::End(false)));
    }

    /// With the Smart Connector tool a plain press on an attached end is the tool's, on the port: the handle takes it
    /// only with Cmd. With another tool the handle takes it.
    #[test]
    fn an_attached_end_is_left_to_the_connector_tool_unless_cmd_is_held() {
        let (doc, selection, id, _) = joined();
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let end = Handles::of(&ctx)[0].parts().into_iter().find(|(part, _)| *part == Part::End(true)).unwrap().1;
        let cmd = Mods { cmd: true, ..Mods::default() };
        let taken = |drag: Option<ConnectorDrag>| drag.map(|drag| (drag.id, drag.part));
        assert_eq!(taken(ConnectorDrag::hit_with(&ctx, end, Mods::default(), false)), Some((id, Part::End(true))));
        assert_eq!(taken(ConnectorDrag::hit_with(&ctx, end, Mods::default(), true)), None);
        assert_eq!(taken(ConnectorDrag::hit_with(&ctx, end, cmd, true)), Some((id, Part::End(true))));
    }

    /// An arrow key pressed again on an elbow's leg moves the same leg again: the first press gave it a lead out of
    /// the end, which is not what the keyboard holds.
    #[test]
    fn a_second_arrow_key_moves_the_leg_the_first_one_moved() {
        let (mut doc, selection, id, _) = joined();
        let paint = paint();
        let down = Vec2::new(0.0, 1.0);
        let lowest = |list: &[[f64; 2]]| list.iter().map(|w| w[1]).fold(f64::MIN, f64::max);
        let first = nudge(&cx(&doc, &selection, &paint), part_key(0, Part::Middle(0)), down, false, Mods::default());
        let once = waypoints(&first.actions[1]);
        doc.node_mut(id).unwrap().extras_mut().connector_waypoints = once.iter().map(|w| Point::new(w[0], w[1])).collect();
        let held = first.focus.expect("the keyboard stays on the leg");
        let second = nudge(&cx(&doc, &selection, &paint), held, down, false, Mods::default());
        let twice = waypoints(&second.actions[1]);
        assert_eq!(twice.len(), once.len(), "no new lead: {once:?} then {twice:?}");
        assert!(lowest(&twice) > lowest(&once), "the leg goes further down: {once:?} then {twice:?}");
        let top = |list: &[[f64; 2]]| list.iter().map(|w| w[1]).fold(f64::MAX, f64::min);
        assert_eq!(top(&twice), top(&once), "the leads stay");
    }

    #[test]
    fn dragging_an_end_attaches_it_where_it_is_dropped_and_alt_leaves_it_free() {
        let (doc, selection, id, boxes) = joined();
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let end = Handles::of(&ctx)[0].ends[1];
        // Onto the top edge of the second square.
        let top = Point::new(417.0, 100.0);
        let mut drag = ConnectorDrag::hit(&ctx, end, Mods::default()).unwrap();
        assert!(drag.drag(&ctx, top, Mods::default()).is_empty(), "an end shows where it would go and changes nothing yet");
        assert!(drag.overlays(&ctx).iter().any(|o| matches!(o, Overlay::Path { .. })), "the route it would give is shown");
        let [Action::Exec(command, params)] = &drag.finish()[..] else { panic!("one change") };
        assert_eq!((command.as_str(), &params["id"]), ("connector.set", &json!(id)));
        assert_eq!(params["end"]["object"], json!(boxes[1]));
        assert!(params["end"]["port"]["outline"].is_object(), "{params}");

        let mut free = ConnectorDrag::hit(&ctx, end, Mods::default()).unwrap();
        free.drag(&ctx, top, Mods { alt: true, ..Mods::default() });
        let [Action::Exec(_, params)] = &free.finish()[..] else { panic!("one change") };
        assert_eq!(params["end"], json!([top.x, top.y]));

        // Dropped on the other end, there is nothing to change.
        let mut none = ConnectorDrag::hit(&ctx, end, Mods::default()).unwrap();
        none.drag(&ctx, Handles::of(&ctx)[0].ends[0], Mods { alt: true, ..Mods::default() });
        assert!(none.finish().is_empty());
    }

    /// With Attach to Whole Shapes off, an end dropped inside a shape, away from its outline and ports, stays free,
    /// by the pointer and by an arrow key.
    #[test]
    fn an_end_dropped_inside_a_shape_attaches_to_the_whole_shape_only_while_that_is_on() {
        let (mut doc, selection, id, boxes) = joined();
        doc.node_mut(id).unwrap().extras_mut().connector.as_mut().unwrap().end = None;
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let end = Handles::of(&ctx)[0].ends[1];
        let inside = Point::new(445.0, 145.0);
        let dropped = |whole: bool| {
            let mut drag = ConnectorDrag::hit(&ctx, end, Mods::default()).unwrap().whole_shapes(whole);
            drag.drag(&ctx, inside, Mods::default());
            let [Action::Exec(_, params)] = &drag.finish()[..] else { panic!("one change") };
            params["end"].clone()
        };
        assert_eq!(dropped(true)["object"], json!(boxes[1]), "on, the end is attached to the square");
        assert_eq!(dropped(false), json!([inside.x, inside.y]), "off, it is a free point there");

        // The same by the keyboard: the end starts inside the square and a step toward its middle keeps it inside.
        let mut doc = doc.clone();
        let node = doc.node_mut(id).unwrap();
        node.path_data_mut().unwrap().subpaths[0].anchors.last_mut().unwrap().p = inside;
        let ctx = cx(&doc, &selection, &paint);
        let keyed = |whole: bool| {
            let keyed = nudge_with(&ctx, part_key(0, Part::End(true)), Vec2::new(-1.0, 0.0), false, Mods::default(), whole);
            keyed.actions.iter().find_map(|action| match action {
                Action::Exec(_, params) => Some(params["end"].clone()),
                _ => None,
            })
        };
        assert_eq!(keyed(true).unwrap()["object"], json!(boxes[1]));
        assert!(keyed(false).unwrap().is_array(), "off, the moved end is a free point");
    }

    /// A free end a few points outside the shape that the other end is attached to as a whole moves by an arrow
    /// key, as a free point: it is not held where it is because it may not attach to that shape.
    #[test]
    fn an_arrow_key_moves_a_free_end_beside_the_shape_the_other_end_is_attached_to() {
        let (mut doc, selection, id, boxes) = joined();
        let node = doc.node_mut(id).unwrap();
        let start = Some(Binding { object: boxes[0], port: Port::Auto });
        node.extras_mut().connector = Some(Connector { route: Route::Elbow, start, end: None, keep_copied_route: false, radius: None });
        let beside = Point::new(163.0, 130.0);
        node.path_data_mut().unwrap().subpaths[0].anchors.last_mut().unwrap().p = beside;
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let keyed = nudge(&ctx, part_key(0, Part::End(true)), Vec2::new(1.0, 0.0), false, Mods::default());
        let end = keyed.actions.iter().find_map(|action| match action {
            Action::Exec(_, params) => Some(params["end"].clone()),
            _ => None,
        });
        let end = end.expect("the key moves the end");
        assert!(end[0].as_f64().is_some_and(|x| x > beside.x) && end[1].as_f64() == Some(beside.y), "a free point further right: {end}");
    }

    /// The widget of a corner with a short leg stands nearer the corner than the radius the connector keeps, and
    /// the widget of a sharp corner further in. A drag changes the radius by as far as the pointer moves: it does
    /// not jump to where the widget stands.
    #[test]
    fn a_drag_of_the_corner_widget_changes_the_radius_from_the_one_the_connector_keeps() {
        for kept in [40.0, 0.0] {
            let (mut doc, selection, id, _) = joined_by(Route::Rounded);
            let node = doc.node_mut(id).unwrap();
            // The first leg is 24 pt long and the others much longer.
            node.extras_mut().connector_waypoints = [(184.0, 130.0), (184.0, 330.0), (380.0, 330.0), (380.0, 130.0)].map(Point::from).to_vec();
            node.extras_mut().connector.as_mut().unwrap().radius = Some(kept);
            let paint = paint();
            let ctx = cx(&doc, &selection, &paint);
            let handles = &Handles::of(&ctx)[0];
            let (legs, (i, widget)) = (handles.legs.as_ref().unwrap(), handles.corners[0]);
            let turn = Turn::at(legs, i).unwrap();
            assert!((turn.along(widget) - kept).abs() > 5.0, "the widget is not where the radius {kept} would put it");
            let mut drag = ConnectorDrag::hit(&ctx, widget, Mods::default()).unwrap();
            let radius = |actions: Vec<Action>| match actions.last() {
                Some(Action::Preview(_, params)) => params["radius"].as_f64().unwrap(),
                other => panic!("{other:?}"),
            };
            let step = 4.0;
            let wider = radius(drag.drag(&ctx, widget + turn.inward * step, Mods::default()));
            assert!(wider > kept && wider < kept + 2.0 * step, "{kept}: a little larger, {wider}");
            assert_eq!(radius(drag.drag(&ctx, widget, Mods::default())), kept, "back at the press it is the radius it was");
        }
    }
}
