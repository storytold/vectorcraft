use std::collections::HashMap;

use craft_geom::kurbo::{ParamCurveArclen, ParamCurveNearest};
use craft_geom::{ParamCurve, PathSeg, Point, Rect, Shape, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::connector::{
    Attachment, Binding, Port, Route, attach_each, elbow_through, radius_around, target_bounds, waypoints_around, waypoints_reattached,
};
use vectorcraft_doc::hit::{HitOptions, shaper_hides, shaper_hides_object};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use crate::builder::{masks_around, masks_key};
use crate::select::hover_inputs;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

pub const ID: &str = "smartConnector";

/// One end of a connector: where it is, and the port that holds it there.
#[derive(Clone, Copy, Debug)]
pub(crate) struct End {
    pub(crate) at: Point,
    pub(crate) binding: Option<Binding>,
}

impl End {
    pub(crate) fn current(self, cx: &ToolContext) -> Option<Self> {
        let Some(binding) = self.binding else { return Some(self) };
        let scope = cx.isolation.or_else(|| cx.doc.pattern_edit.as_ref().map(|edit| edit.layer));
        if !cx.doc.is_editable(binding.object)
            || scope.is_some_and(|id| cx.doc.ancestry(binding.object).is_none_or(|ancestors| !ancestors.contains(&id)))
            || shaper_hides_object(cx.doc, binding.object, cx.isolation)
        {
            return None;
        }
        let (at, _) = binding.resolve(cx.doc, cx.doc.node_boxes().of(cx.doc.node(binding.object)?))?;
        if binding.port == Port::Auto {
            // The side in use depends on the other end, so there is no single port to check against a clip.
            return Some(Self { at, ..self });
        }
        let hit = HitOptions { scope: cx.isolation, outline: cx.outline, skip_guides: true, ..HitOptions::default() };
        masks_around(cx.doc, binding.object, hit).contains_inclusive(at).then_some(Self { at, ..self })
    }

    pub(crate) fn params(self) -> Value {
        self.binding.map_or_else(|| json!([self.at.x, self.at.y]), |b| json!(b))
    }
}

/// Where a route from `start` to `end` attaches: each bound end at its port, each free end at its point. `kept`
/// marks the ends a connector has already, which keep a link that a new end could not take (envelope source art
/// outside Edit Contents), as `connector.set` keeps it.
pub(crate) fn route_ends(cx: &ToolContext, start: End, end: End, kept: [bool; 2]) -> [Attachment; 2] {
    let [from, to] = attach_each(cx.doc, &cx.doc.symbol_boxes(), [(start.binding, start.at), (end.binding, end.at)], kept);
    [from.unwrap_or(Attachment::free(start.at)), to.unwrap_or(Attachment::free(end.at))]
}

/// An end of a selected connector that is being dragged to a new place.
#[derive(Clone, Copy)]
struct Rewire {
    connector: NodeId,
    /// The dragged end is the path's last point.
    end: bool,
    pressed: Point,
}

impl Rewire {
    /// The connector's route and the end that stays where it is, while the connector can be edited.
    fn anchor(self, cx: &ToolContext) -> Option<(Route, End)> {
        let node = cx.doc.node(self.connector).filter(|node| cx.doc.is_editable(node.id))?;
        let connector = node.extras().connector?;
        let [first, last] = connector_ends(node)?;
        let (at, binding) = if self.end { (first, connector.start) } else { (last, connector.end) };
        Some((connector.route, End { at, binding }))
    }

    /// The waypoints and the corner radius the connector has once its dragged end is where `ends` has it, as
    /// `connector.set` with `reroute` leaves them: the corners of an elbow beside that end found again, the rest
    /// kept. `ends` are both ends in path order, each with the object it is attached to.
    fn rerouted(self, cx: &ToolContext, ends: [(Attachment, Option<NodeId>); 2]) -> (Vec<Point>, Option<f64>) {
        let Some((node, connector)) = cx.doc.node(self.connector).and_then(|node| Some((node, node.extras().connector?))) else {
            return (Vec::new(), None);
        };
        let stored = &node.extras().connector_waypoints;
        // The corners the route has before its end moves: the ones it is drawn with when it was turned, as
        // `connector.set` and the handles have them.
        let turned = node.path_data().and_then(|drawn| connector.turned_corners(drawn, stored));
        let was = match connector_ends(node) {
            Some([a, b]) if matches!(connector.route, Route::Elbow | Route::Rounded) => turned.unwrap_or_else(|| {
                let [from, to] = route_ends(cx, End { at: a, binding: connector.start }, End { at: b, binding: connector.end }, [true; 2]);
                elbow_through(from, to, stored)
            }),
            _ => Vec::new(),
        };
        let waypoints = match was.as_slice() {
            [_, corners @ .., _] if !corners.is_empty() => {
                waypoints_reattached(cx.doc, &cx.doc.symbol_boxes(), connector.route, ends, corners, self.end)
            }
            // A level elbow has no corners to keep: the way is found as for a new connector.
            [_, _] => waypoints_around(cx.doc, &cx.doc.symbol_boxes(), connector.route, ends[0].0, ends[1].0, ends.map(|(_, object)| object)),
            _ => stored.clone(),
        };
        (waypoints, connector.radius)
    }
}

pub(crate) fn connector_ends(node: &Node) -> Option<[Point; 2]> {
    let [part] = node.path_data()?.subpaths.as_slice() else { return None };
    (!part.closed && part.anchors.len() >= 2).then(|| Some([part.anchors.first()?.p, part.anchors.last()?.p]))?
}

/// A plus sign of two lines `reach` long each way from `at`.
fn plus(overlays: &mut Vec<Overlay>, at: Point, reach: f64, color: [u8; 3]) {
    for arm in [Vec2::new(reach, 0.0), Vec2::new(0.0, reach)] {
        overlays.push(Overlay::Line { a: at - arm, b: at + arm, color, dashed: false });
    }
}

/// Last document and view whose usable ports were measured, ordered front to back.
#[derive(Clone, Debug)]
struct PortTargets {
    revision: (u64, u64),
    /// The fonts, plug-ins and placed files as they were, which the box of a symbol instance depends on.
    inputs: (u64, u64),
    isolation: Option<NodeId>,
    ports: Vec<End>,
    /// The objects that have ports, with their extents.
    objects: Vec<(NodeId, Rect)>,
}

impl PortTargets {
    fn gather(cx: &ToolContext) -> Self {
        let (doc, inputs) = (cx.doc, hover_inputs());
        let symbols = doc.symbol_boxes();
        let editable = doc.editable();
        // Ports can be reached even where the shape paints nothing, such as an empty rectangle's center.
        let mut ports = Vec::new();
        let mut objects = Vec::new();
        let mut collect = |node: &Node| {
            if editable(node.id) {
                objects.extend(target_bounds(doc, node, &symbols).map(|bounds| (node.id, bounds)));
                ports.extend(Binding::on_object(doc, node, &symbols).map(|(binding, at, _)| End { at, binding: Some(binding) }));
            }
        };
        if let Some(n) = cx.isolation.and_then(|id| doc.node(id)) {
            if editable(n.id) {
                walk_port_objects(n, cx.isolation, &mut collect);
            }
        } else {
            for layer in doc.layers.iter().rev().filter(|layer| doc.pattern_edit.as_ref().is_none_or(|edit| edit.layer == layer.id)) {
                walk_port_objects(layer, cx.isolation, &mut collect);
            }
        }
        Self { revision: cx.revision, inputs, isolation: cx.isolation, ports, objects }
    }

    fn is_current(&self, cx: &ToolContext) -> bool {
        self.revision == cx.revision && self.isolation == cx.isolation && self.inputs == hover_inputs()
    }
}

fn walk_port_objects(node: &Node, scope: Option<NodeId>, collect: &mut impl FnMut(&Node)) {
    if !node.visible || node.locked || node.is_template() || node.is_ruler_guide() {
        return;
    }
    // A compound is one object outside isolation. Inside it, its own members are editable.
    match &node.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::SymbolInstance { .. } => return collect(node),
        NodeKind::Compound { .. } if scope != Some(node.id) => return collect(node),
        NodeKind::Envelope { editing: false, .. } => return,
        _ => {}
    }
    let Some(children) = node.children() else { return };
    for (index, child) in children.iter().enumerate().rev() {
        if !shaper_hides(node, index, scope) {
            walk_port_objects(child, scope, collect);
        }
    }
}

/// Finds where a connector's end attaches for a pointer position.
#[derive(Clone, Debug)]
pub(crate) struct Snap {
    /// A place over an object, away from its ports, attaches to the whole object.
    pub(crate) float: bool,
    /// The outline segment the pointer is on, whose quarter marks are shown.
    pub(crate) hint: Option<PathSeg>,
    targets: Option<PortTargets>,
}

impl Default for Snap {
    fn default() -> Self {
        Self { float: true, hint: None, targets: None }
    }
}

pub(crate) struct ConnectorTool {
    start: Option<End>,
    cursor: Option<End>,
    route: Route,
    arrow: bool,
    /// A new connector's arrowheads are drawn at twice the size, with their tips on its ends.
    large_arrow: bool,
    rewire: Option<Rewire>,
    snap: Snap,
    /// A new elbow takes the plain route, not the way around the shapes in it. This is how the tool starts, as
    /// `connector.create` does without `around`.
    direct: bool,
    /// The connector selected last, whose look a new connector takes.
    like: Option<NodeId>,
    /// The current stroke while that connector was last selected: its paint, its weight and the appearance new art
    /// takes. A stroke set since then, with nothing selected, is the look of the next connector instead.
    stroke_then: Option<(crate::Paint, f64, Option<vectorcraft_doc::Appearance>)>,
    /// That connector's route and whether it had an end arrowhead when the options last followed it, so that an
    /// option set since then stays until the connector changes.
    followed: Option<(NodeId, Route, bool)>,
    /// The route and the arrowhead option were set since the pointer last came by: each stays when the options
    /// next follow a connector.
    chosen: [bool; 2],
}

impl Default for ConnectorTool {
    fn default() -> Self {
        Self {
            start: None,
            cursor: None,
            route: Route::Straight,
            arrow: false,
            large_arrow: false,
            rewire: None,
            snap: Snap::default(),
            direct: true,
            like: None,
            stroke_then: None,
            followed: None,
            chosen: [false; 2],
        }
    }
}

/// The places along an outline segment that the pointer sticks to.
const QUARTERS: [f64; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];

impl Snap {
    /// Forgets the measured ports.
    pub(crate) fn clear(&mut self) {
        self.hint = None;
        self.targets = None;
    }

    /// The end a pointer at `at` gives: on an outline, at a port, on a whole object, or free.
    pub(crate) fn at(&mut self, cx: &ToolContext, at: Point) -> End {
        if self.targets.as_ref().is_none_or(|targets| !targets.is_current(cx)) {
            self.targets = Some(PortTargets::gather(cx));
        }
        self.hint = None;
        if let Some((end, piece)) = self.outline_at(cx, at) {
            self.hint = Some(piece);
            return end;
        }
        let limit = cx.tol(11.0).powi(2);
        let hit = HitOptions { scope: cx.isolation, outline: cx.outline, skip_guides: true, ..HitOptions::default() };
        let ports = self.targets.iter().flat_map(|targets| targets.ports.iter().copied());
        let mut near: Vec<(f64, End)> = ports.map(|port| ((port.at - at).hypot2(), port)).filter(|(distance, _)| *distance <= limit).collect();
        // A stable sort keeps the front port first among those equally near.
        near.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        // The shapes in one container share its masks, prepared once.
        let mut masks = HashMap::new();
        let nearest = near.into_iter().map(|(_, port)| port).find(|port| {
            port.binding.is_some_and(|binding| {
                let key = masks_key(cx.doc, binding.object, hit);
                masks.entry(key).or_insert_with(|| masks_around(cx.doc, binding.object, hit)).contains_inclusive(port.at)
            })
        });
        nearest.or_else(|| self.float.then(|| self.object_under(cx, at)).flatten()).unwrap_or(End { at, binding: None })
    }

    /// The nearest place within reach of `at` on the outline of an object with ports, and the segment it is on.
    /// Close to a quarter of the segment, the place is that quarter.
    fn outline_at(&self, cx: &ToolContext, at: Point) -> Option<(End, PathSeg)> {
        let reach = cx.tol(8.0);
        let hit = HitOptions { scope: cx.isolation, outline: cx.outline, skip_guides: true, ..HitOptions::default() };
        // The shapes in one container share its masks, prepared once.
        let mut masks = HashMap::new();
        let mut best: Option<(f64, NodeId, usize, PathSeg, f64)> = None;
        for &(object, bounds) in self.targets.iter().flat_map(|targets| &targets.objects) {
            if !bounds.inflate(reach, reach).contains(at) {
                continue;
            }
            // A projected object's stored path is not where it is drawn.
            let Some(node) = cx.doc.node(object).filter(|node| node.projection().is_none()) else { continue };
            let Some(path) = node.path_data() else { continue };
            for (segment, piece) in path.to_bezpath().segments().enumerate() {
                let near = piece.nearest(at, 1e-3);
                if near.distance_sq <= reach * reach && best.is_none_or(|(least, ..)| near.distance_sq < least) {
                    // A nearer edge that a mask hides does not take the place of one that shows.
                    let key = masks_key(cx.doc, object, hit);
                    if masks.entry(key).or_insert_with(|| masks_around(cx.doc, object, hit)).contains_inclusive(piece.eval(near.t)) {
                        best = Some((near.distance_sq, object, segment, piece, near.t));
                    }
                }
            }
        }
        let (_, object, segment, piece, near) = best?;
        let sticky = cx.tol(6.0);
        // A quarter that a mask hides is no place to stick to: the nearest place, which shows, is taken then.
        let shown = masks_around(cx.doc, object, hit);
        let quarter = QUARTERS
            .into_iter()
            .filter(|&q| piece.eval(q).distance(at) <= sticky && shown.contains_inclusive(piece.eval(q)))
            .min_by(|&a, &b| piece.eval(a).distance(at).total_cmp(&piece.eval(b).distance(at)));
        let t = quarter.unwrap_or(near);
        let place = piece.eval(t);
        let binding = Binding { object, port: Port::Outline { segment: u32::try_from(segment).ok()?, t } };
        Some((End { at: place, binding: Some(binding) }, piece))
    }

    /// The frontmost object with ports whose outline encloses `at`, as an automatic attachment.
    fn object_under(&self, cx: &ToolContext, at: Point) -> Option<End> {
        let hit = HitOptions { scope: cx.isolation, outline: cx.outline, skip_guides: true, ..HitOptions::default() };
        let symbols = cx.doc.symbol_boxes();
        self.targets.iter().flat_map(|targets| &targets.objects).filter(|(_, bounds)| bounds.contains(at)).find_map(|&(object, _)| {
            let node = cx.doc.node(object)?;
            // Only type and symbol instances are drawn through a projection, and they have no path to test here: a
            // path is drawn where it is stored.
            if node.path_data().is_some_and(|path| !path.to_bezpath().contains(at)) || !masks_around(cx.doc, object, hit).contains_inclusive(at) {
                return None;
            }
            let binding = Binding { object, port: Port::Auto };
            let (at, _) = binding.resolve(cx.doc, &symbols)?;
            Some(End { at, binding: Some(binding) })
        })
    }
}

/// The marks for the ends of a route being placed: each attached end's sign, and the quarters of the outline
/// segment under the pointer, unless they would crowd each other.
pub(crate) fn end_marks(cx: &ToolContext, overlays: &mut Vec<Overlay>, ends: &[(End, Point)], hint: Option<PathSeg>) {
    let color = cx.smart_guide_color;
    let symbols = cx.doc.symbol_boxes();
    for &(end, at) in ends {
        let Some(binding) = end.binding else { continue };
        // An automatic attachment outlines the whole object it holds on to.
        if binding.port == Port::Auto
            && let Some(bounds) = cx.doc.node(binding.object).and_then(|node| target_bounds(cx.doc, node, &symbols))
        {
            overlays.push(Overlay::Path { path: bounds.to_path(0.1), color, width: 1.0, dashed: true });
        }
        if matches!(binding.port, Port::Outline { .. }) {
            plus(overlays, at, cx.tol(6.0), color);
        } else {
            overlays.push(Overlay::CurvePoint { p: at, color, filled: true, size: 5.0 });
        }
    }
    if let Some(piece) = hint.filter(|piece| piece.arclen(0.5) / 4.0 >= cx.tol(14.0)) {
        for q in QUARTERS {
            plus(overlays, piece.eval(q), cx.tol(3.0), color);
        }
    }
}

impl ConnectorTool {
    /// The end of a selected connector under `at`, to drag to a new attachment. An end that is attached is taken
    /// only with `cmd`: a plain press there is on the port it is attached to, and starts another connector from it.
    fn rewire_at(cx: &ToolContext, at: Point, cmd: bool) -> Option<Rewire> {
        let reach = cx.tol(8.0);
        cx.selection.objects.iter().find_map(|&connector| {
            let node = cx.doc.node(connector).filter(|node| cx.doc.is_editable(node.id))?;
            let bound = node.extras().connector?;
            let [first, last] = connector_ends(node)?;
            let end = last.distance(at) <= first.distance(at);
            let attached = if end { bound.end } else { bound.start }.is_some();
            ((cmd || !attached) && (if end { last } else { first }).distance(at) <= reach).then_some(Rewire { connector, end, pressed: at })
        })
    }

    /// The attached end of a selected connector under `at`, with the binding it has: a press there without Cmd
    /// starts another connector from the same port, and from the whole shape when that end is attached to one.
    fn attached_end_at(cx: &ToolContext, at: Point) -> Option<End> {
        let reach = cx.tol(8.0);
        cx.selection.objects.iter().find_map(|&connector| {
            let node = cx.doc.node(connector).filter(|node| cx.doc.is_editable(node.id))?;
            let bound = node.extras().connector?;
            let [first, last] = connector_ends(node)?;
            let (place, binding) = if last.distance(at) <= first.distance(at) { (last, bound.end) } else { (first, bound.start) };
            (binding.is_some() && place.distance(at) <= reach).then_some(End { at: place, binding })
        })
    }

    /// Takes the route and end arrowhead of the last selected connector as the options for the next one, and
    /// remembers that connector for its look.
    fn follow(&mut self, cx: &ToolContext) {
        let [route_chosen, arrow_chosen] = std::mem::take(&mut self.chosen);
        let selected = cx.selection.objects.iter().rev().find_map(|&id| {
            let node = cx.doc.node(id)?;
            let arrow = node.appearance.stroke().is_some_and(|stroke| stroke.end_arrow.is_some());
            Some((id, node.extras().connector?.route, arrow))
        });
        let Some(selected) = selected else { return };
        self.like = Some(selected.0);
        if !self.stroke_kept(cx) {
            self.stroke_then = Some((cx.paint.stroke.clone(), cx.paint.stroke_width, cx.paint.appearance.clone()));
        }
        if self.followed != Some(selected) {
            self.followed = Some(selected);
            if !route_chosen {
                self.route = selected.1;
            }
            if !arrow_chosen {
                self.arrow = selected.2;
            }
        }
    }

    /// Whether the current stroke is the one it was while the followed connector was last selected.
    fn stroke_kept(&self, cx: &ToolContext) -> bool {
        self.stroke_then.as_ref().is_some_and(|(paint, width, appearance)| {
            *paint == cx.paint.stroke && *width == cx.paint.stroke_width && *appearance == cx.paint.appearance
        })
    }

    fn reset(&mut self) {
        self.snap.hint = None;
        self.start = None;
        self.cursor = None;
        self.rewire = None;
    }

    /// The route being previewed and its two ends in path order.
    fn preview(&self, cx: &ToolContext, end: End) -> Option<(Route, [End; 2])> {
        match self.rewire {
            Some(rewire) => {
                let (route, anchor) = rewire.anchor(cx)?;
                Some((route, if rewire.end { [anchor, end] } else { [end, anchor] }))
            }
            None => Some((self.route, [self.start?.current(cx)?, end])),
        }
    }
}

impl Tool for ConnectorTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn options(&self) -> Value {
        json!({"route":self.route,"arrow":self.arrow,"largeArrow":self.large_arrow,"float":self.snap.float,"around":!self.direct})
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        match (key, value) {
            ("route", Value::String(s)) if matches!(s.as_str(), "straight" | "curved" | "elbow" | "rounded") => Ok(()),
            ("route", _) => Err("Route must be straight, curved, elbow, or rounded".into()),
            ("arrow", Value::Bool(_)) => Ok(()),
            ("arrow", _) => Err("Arrow must be on or off".into()),
            ("largeArrow", Value::Bool(_)) => Ok(()),
            ("largeArrow", _) => Err("Large Arrowhead must be on or off".into()),
            ("float", Value::Bool(_)) => Ok(()),
            ("float", _) => Err("Attach to Whole Shapes must be on or off".into()),
            ("around", Value::Bool(_)) => Ok(()),
            ("around", _) => Err("Route Around Shapes must be on or off".into()),
            _ => Err(format!("Unknown Smart Connector option `{key}`")),
        }
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        match key {
            "route" => {
                if let Ok(route) = serde_json::from_value(value.clone()) {
                    self.route = route;
                    self.chosen[0] = true;
                }
            }
            "arrow" => {
                if let Some(arrow) = value.as_bool() {
                    self.arrow = arrow;
                    self.chosen[1] = true;
                }
            }
            "largeArrow" => {
                if let Some(large) = value.as_bool() {
                    self.large_arrow = large;
                }
            }
            "float" => {
                if let Some(float) = value.as_bool() {
                    self.snap.float = float;
                }
            }
            "around" => {
                if let Some(around) = value.as_bool() {
                    self.direct = !around;
                }
            }
            _ => {}
        }
    }

    fn busy(&self) -> bool {
        self.start.is_some()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        if !ev.pos.is_finite() {
            self.reset();
            return vec![];
        }
        if let Some(rewire) = self.rewire {
            self.start = rewire.anchor(cx).map(|(_, anchor)| anchor);
            if self.start.is_none() {
                self.rewire = None;
            }
        } else {
            self.start = self.start.and_then(|start| start.current(cx));
        }
        self.follow(cx);
        let end = self.snap.at(cx, ev.pos);
        self.cursor = Some(end);
        match ev.kind {
            PointerKind::Down => {
                self.rewire = Self::rewire_at(cx, ev.pos, ev.mods.cmd);
                self.start = match self.rewire {
                    Some(rewire) => rewire.anchor(cx).map(|(_, anchor)| anchor),
                    // The pointer alone would take a fixed place on the outline under an end that is attached.
                    None => Some(Self::attached_end_at(cx, ev.pos).and_then(|end| end.current(cx)).unwrap_or(end)),
                };
            }
            PointerKind::Up => {
                let rewire = self.rewire.take();
                let Some(start) = self.start.take() else { return vec![] };
                // The end of a connector that stays where it is keeps its link.
                let [from, to] = route_ends(cx, start, end, [rewire.is_some(), false]);
                let same_object =
                    start.binding.zip(end.binding).is_some_and(|(a, b)| a.object == b.object && (a.port == Port::Auto || b.port == Port::Auto));
                if same_object || from.at.distance(to.at) < cx.tol(2.0) {
                    return vec![];
                }
                return match rewire {
                    Some(rewire) if rewire.pressed.distance(ev.pos) < cx.tol(2.0) => vec![],
                    Some(rewire) => {
                        let key = if rewire.end { "end" } else { "start" };
                        vec![Action::Exec("connector.set".into(), json!({"id": rewire.connector, key: end.params(), "reroute": true}))]
                    }
                    None => {
                        let mut params =
                            json!({"start":start.params(),"end":end.params(),"route":self.route,"arrow":self.arrow,"around":!self.direct});
                        if self.large_arrow {
                            params["largeArrow"] = json!(true);
                        }
                        // A remembered connector that is gone leaves the new one with the default look, and so does
                        // a stroke that was set after it was last selected: the new one takes that stroke.
                        let followed = self.like.filter(|_| self.stroke_kept(cx));
                        if let Some(like) = followed.filter(|&id| cx.doc.node(id).is_some_and(|node| node.extras().connector.is_some())) {
                            params["like"] = json!(like);
                        }
                        vec![Action::Exec("connector.create".into(), params)]
                    }
                };
            }
            _ => {}
        }
        vec![]
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape {
            self.reset();
        }
        vec![]
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        self.busy() && key == ToolKey::Escape
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.reset();
        self.snap.clear();
        vec![]
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some(end) = self.cursor.and_then(|end| end.current(cx)) else { return vec![] };
        let color = cx.smart_guide_color;
        let mut overlays = Vec::new();
        let shown = if self.start.is_some() { self.preview(cx, end) } else { None };
        let ends = match shown {
            Some((route, [first, last])) => {
                let kept = self.rewire.map_or([false; 2], |rewire| [rewire.end, !rewire.end]);
                let [from, to] = route_ends(cx, first, last, kept);
                let ends = [first.binding.map(|b| b.object), last.binding.map(|b| b.object)];
                // What the release gives: a moved end keeps the connector's waypoints but for the corners beside it,
                // and a new connector takes the way around shapes and the corner radius of the connector it follows.
                let (waypoints, radius) = match self.rewire {
                    Some(rewire) => rewire.rerouted(cx, [(from, ends[0]), (to, ends[1])]),
                    None => {
                        let waypoints =
                            if self.direct { Vec::new() } else { waypoints_around(cx.doc, &cx.doc.symbol_boxes(), route, from, to, ends) };
                        // The radius of the followed connector, when the release follows it (see the release), less
                        // where a corner that wide would cut through a shape the route goes around.
                        let radius = self.like.filter(|_| self.stroke_kept(cx)).and_then(|id| cx.doc.node(id)?.extras().connector?.radius);
                        let with = [(from, ends[0]), (to, ends[1])];
                        let radius = radius_around(cx.doc, &cx.doc.symbol_boxes(), route, with, &waypoints, radius);
                        (waypoints, radius)
                    }
                };
                overlays.push(Overlay::Path {
                    path: route.path_through(from, to, &waypoints, radius).to_bezpath(),
                    color,
                    width: 1.0,
                    dashed: false,
                });
                vec![(first, from.at), (last, to.at)]
            }
            None => vec![(end, end.at)],
        };
        end_marks(cx, &mut overlays, &ends, self.snap.hint);
        overlays
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Crosshair
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{HELD_OUTSIDE_INPUTS, cx, doc_masked_by_a_letter, doc_with_live_rect, doc_with_masked_square, hold_outside_inputs, paint};
    use craft_geom::Vec2;
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::connector::Port;
    use vectorcraft_doc::{Document, Selection};

    /// The ports measured for a pointer move serve the next ones, until the fonts, plug-ins or placed files
    /// change, which can change the box of a symbol instance.
    #[test]
    fn ports_are_measured_again_after_a_change_outside_the_document() {
        let _held = hold_outside_inputs();
        let (doc, _) = doc_with_live_rect();
        let (selection, paint) = (Selection::default(), paint());
        let cx = cx(&doc, &selection, &paint);
        let mut tool = ConnectorTool::default();
        let mut bound = |inputs: u64, forget: bool| {
            HELD_OUTSIDE_INPUTS.set(Some((inputs, 0)));
            if forget && let Some(targets) = &mut tool.snap.targets {
                targets.ports.clear();
                targets.objects.clear();
            }
            tool.snap.at(&cx, Point::new(150.0, 150.0)).binding.is_some()
        };
        assert_eq!([bound(1, false), bound(1, true), bound(2, false)], [true, false, true]);
    }

    /// The end of a connector bound to a symbol instance is found again without measuring the
    /// symbol's art again.
    #[test]
    fn an_end_bound_to_a_symbol_instance_keeps_the_measurements_of_its_art() {
        let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
        let (mut doc, rect) = doc_with_live_rect();
        let art = doc.remove(rect).unwrap();
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art });
        let object = doc.alloc_id();
        let kind = NodeKind::SymbolInstance { symbol: "Art".into(), xf: craft_geom::Affine::IDENTITY };
        doc.insert(Some(doc.layers[0].id), 0, Node::new(object, kind)).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let cx = cx(&doc, &selection, &paint);
        let end = End { at: Point::ZERO, binding: Some(Binding { object, port: Port::Center }) };
        let center = Point::new(150.0, 150.0);
        let before = vectorcraft_doc::art_boxes_measured();
        assert_eq!(end.current(&cx).unwrap().at, center);
        let first = vectorcraft_doc::art_boxes_measured();
        assert!(first > before, "the first time measures the art");
        assert_eq!(end.current(&cx).unwrap().at, center);
        assert_eq!(vectorcraft_doc::art_boxes_measured(), first, "the second time uses the kept measurements");
    }

    #[test]
    fn revision_held_start_tracks_edits_and_cancels_deleted_targets() {
        let (mut doc, object) = doc_with_live_rect();
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        tool.pointer(&cx(&doc, &selection, &paint), &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        doc.node_mut(object).unwrap().transform(craft_geom::Affine::translate((50.0, 0.0)), false);
        let ctx = ToolContext { revision: (1, 1), ..cx(&doc, &selection, &paint) };
        let overlays = tool.overlays(&ctx);
        let Overlay::Path { path, .. } = &overlays[0] else { panic!("missing preview") };
        assert_eq!(path.elements()[0], craft_geom::PathEl::MoveTo(Point::new(200.0, 150.0)));
        // Release at the new start must not commit a zero-length connector.
        assert!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 200.0, 150.0)).is_empty());
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 200.0, 150.0));
        doc.node_mut(object).unwrap().locked = true;
        let locked = ToolContext { revision: (2, 2), ..cx(&doc, &selection, &paint) };
        assert!(tool.overlays(&locked).is_empty());
        assert!(tool.pointer(&locked, &PointerEvent::new(PointerKind::Up, 300.0, 300.0)).is_empty());
        doc.node_mut(object).unwrap().locked = false;
        let ctx = ToolContext { revision: (3, 3), ..cx(&doc, &selection, &paint) };
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 200.0, 150.0));
        doc.remove(object).unwrap();
        let ctx = ToolContext { revision: (4, 4), ..cx(&doc, &selection, &paint) };
        assert!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 300.0, 300.0)).is_empty());
        // Free starts survive document revisions.
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 20.0, 20.0));
        assert_eq!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 40.0, 40.0)).len(), 1);
    }

    #[test]
    fn shaper_source_gesture_survives_only_while_the_source_is_shown() {
        use std::sync::Arc;

        let (mut doc, object) = doc_with_live_rect();
        let source = doc.remove(object).unwrap();
        let originals = doc.alloc_id();
        let shaper = doc.alloc_id();
        let mut group = Node::group(shaper, vec![Arc::new(Node::group(originals, vec![source]))]);
        group.extras_mut().shaper = Some(Box::default());
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let selection = Selection::default();
        let paint = paint();
        let normal = cx(&doc, &selection, &paint);
        let construction = ToolContext { isolation: Some(originals), ..cx(&doc, &selection, &paint) };
        let down = PointerEvent::new(PointerKind::Down, 150.0, 150.0);
        let up = PointerEvent::new(PointerKind::Up, 300.0, 300.0);
        let mut tool = ConnectorTool::default();
        assert!(tool.snap.at(&normal, down.pos).binding.is_none());
        tool.pointer(&construction, &down);
        assert_eq!(tool.start.unwrap().binding, Some(Binding { object, port: Port::Center }));
        assert_eq!(tool.pointer(&construction, &up).len(), 1);
        tool.pointer(&construction, &down);
        assert!(tool.overlays(&normal).is_empty());
        assert!(tool.pointer(&normal, &up).is_empty());

        let isolated = ToolContext { isolation: Some(object), ..normal };
        tool.pointer(&isolated, &down);
        let actions = tool.pointer(&isolated, &up);
        let [Action::Exec(command, params)] = actions.as_slice() else { panic!("expected a connector creation command") };
        assert_eq!(command, "connector.create");
        assert_eq!(params["start"], json!(Binding { object, port: Port::Center }));
    }

    #[test]
    fn retained_start_must_still_be_in_the_view_scope() {
        let (mut doc, object) = doc_with_live_rect();
        let group = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), 0, Node::group(group, vec![])).unwrap();
        let selection = Selection::default();
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let down = PointerEvent::new(PointerKind::Down, 150.0, 150.0);
        let up = PointerEvent::new(PointerKind::Up, 300.0, 300.0);
        let mut tool = ConnectorTool::default();
        tool.pointer(&ctx, &down);
        let same_scope = ToolContext { isolation: Some(object), ..cx(&doc, &selection, &paint) };
        assert_eq!(tool.pointer(&same_scope, &up).len(), 1);
        tool.pointer(&ctx, &down);
        let other_scope = ToolContext { isolation: Some(group), ..cx(&doc, &selection, &paint) };
        assert!(tool.pointer(&other_scope, &up).is_empty());
    }

    #[test]
    fn unpainted_rectangle_center_can_start_a_bound_connector() {
        let (doc, object) = doc_with_live_rect();
        let selection = Selection::default();
        let paint = paint();
        for outline in [false, true] {
            let cx = ToolContext { outline, ..cx(&doc, &selection, &paint) };
            let mut tool = ConnectorTool::default();
            tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
            let done = tool.pointer(&cx, &PointerEvent::new(PointerKind::Up, 240.0, 240.0));
            assert_eq!(
                done,
                vec![Action::Exec(
                    "connector.create".into(),
                    json!({
                        "start": Binding { object, port: Port::Center },
                        "end": [240.0, 240.0],
                        "route": Route::Straight,
                        "arrow": false,
                        "around": false,
                    })
                )],
                "the hollow center binds in both views"
            );
        }
    }

    #[test]
    fn connector_snaps_to_ports_within_reach_and_refreshes_after_a_change() {
        let (mut doc, object) = doc_with_live_rect();
        let mut above = doc.node(object).unwrap().clone();
        let top = doc.alloc_id();
        above.id = top;
        doc.insert(Some(doc.layers[0].id), 1, above).unwrap();
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        let at = Point::new(150.0, 150.0);
        let ctx = cx(&doc, &selection, &paint);
        assert_eq!(tool.snap.at(&ctx, at).binding, Some(Binding { object: top, port: Port::Center }), "the front object wins a tie");
        assert_eq!(
            tool.snap.at(&ctx, Point::new(175.0, 150.0)).binding,
            Some(Binding { object: top, port: Port::Auto }),
            "away from the ports, the interior attaches to the whole front object"
        );
        tool.set_option("float", &json!(false));
        assert_eq!(tool.snap.at(&ctx, Point::new(175.0, 150.0)).binding, None, "the interior alone does not snap");
        tool.set_option("float", &json!(true));
        doc.node_mut(top).unwrap().locked = true;
        let ctx = ToolContext { revision: (1, 1), ..cx(&doc, &selection, &paint) };
        assert_eq!(tool.snap.at(&ctx, at).binding, Some(Binding { object, port: Port::Center }), "a revision drops the locked front object's ports");
    }

    /// A second live rectangle like the first, moved by `(dx, dy)`.
    fn add_rect(doc: &mut Document, like: NodeId, dx: f64, dy: f64) -> NodeId {
        let mut copy = doc.node(like).unwrap().clone();
        copy.id = doc.alloc_id();
        copy.transform(craft_geom::Affine::translate((dx, dy)), false);
        doc.insert(Some(doc.layers[0].id), 1, copy).unwrap()
    }

    #[test]
    fn a_drag_between_two_shape_interiors_previews_and_draws_an_automatic_connector() {
        let (mut doc, left) = doc_with_live_rect();
        let right = add_rect(&mut doc, left, 250.0, 0.0);
        let selection = Selection::default();
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let mut tool = ConnectorTool::default();
        tool.set_option("route", &json!("elbow"));
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 120.0, 180.0));
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Move, 430.0, 120.0));
        let overlays = tool.overlays(&ctx);
        let Overlay::Path { path, .. } = &overlays[0] else { panic!("missing preview") };
        let on_path =
            |p: Point| path.elements().iter().any(|el| matches!(el, craft_geom::PathEl::MoveTo(q) | craft_geom::PathEl::LineTo(q) if *q == p));
        assert!(on_path(Point::new(200.0, 150.0)) && on_path(Point::new(350.0, 150.0)), "the preview joins the facing sides: {path:?}");
        assert_eq!(overlays.iter().filter(|o| matches!(o, Overlay::Path { dashed: true, .. })).count(), 2, "both held shapes are outlined");
        let auto = |object| json!(Binding { object, port: Port::Auto });
        assert_eq!(
            tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 430.0, 120.0)),
            vec![Action::Exec(
                "connector.create".into(),
                json!({"start": auto(left), "end": auto(right), "route": "elbow", "arrow": false, "around": false})
            )]
        );
        // A drag that ends inside the shape it began in draws nothing.
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 120.0, 180.0));
        assert!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 180.0, 120.0)).is_empty());
    }

    #[test]
    fn the_pointer_attaches_anywhere_on_an_outline_and_sticks_to_its_quarters() {
        let (doc, object) = doc_with_live_rect();
        let selection = Selection::default();
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let mut tool = ConnectorTool::default();
        let lines = |tool: &ConnectorTool, cx: &ToolContext| tool.overlays(cx).iter().filter(|o| matches!(o, Overlay::Line { .. })).count();

        // Between two quarters the place under the pointer is kept.
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Move, 203.0, 137.0));
        let free = tool.cursor.unwrap();
        assert!(free.at.distance(Point::new(200.0, 137.0)) < 0.01, "{:?}", free.at);
        let Some(Binding { object: held, port: Port::Outline { segment, t } }) = free.binding else {
            panic!("no outline attachment: {:?}", free.binding)
        };
        assert_eq!(held, object);
        assert!(t > 0.0 && t < 1.0);
        assert_eq!(lines(&tool, &ctx), 12, "a plus at the pointer and one at each quarter of the segment");

        // Near a quarter the place is the quarter, on the same segment.
        let stuck = tool.snap.at(&ctx, Point::new(201.0, 127.0));
        assert_eq!(stuck.at, Point::new(200.0, 125.0));
        assert!(matches!(stuck.binding, Some(Binding { port: Port::Outline { segment: s, t }, .. }) if s == segment && (t == 0.25 || t == 0.75)));

        // Zoomed far out the quarter marks would crowd each other, so only the pointer's plus shows.
        let far = ToolContext { zoom: 0.4, ..cx(&doc, &selection, &paint) };
        tool.pointer(&far, &PointerEvent::new(PointerKind::Move, 203.0, 137.0));
        assert_eq!(lines(&tool, &far), 2);

        // A drag from the outline to a free point draws from that place.
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 203.0, 137.0));
        let done = tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 300.0, 137.0));
        let [Action::Exec(command, params)] = done.as_slice() else { panic!("expected one command: {done:?}") };
        assert_eq!((command.as_str(), &params["end"]), ("connector.create", &json!([300.0, 137.0])));
        assert_eq!(params["start"], json!(free.binding.unwrap()));
    }

    #[test]
    fn dragging_an_end_of_a_selected_connector_reattaches_that_end() {
        use vectorcraft_doc::connector::Connector;
        let (mut doc, left) = doc_with_live_rect();
        let right = add_rect(&mut doc, left, 250.0, 0.0);
        let wire = doc.alloc_id();
        let mut node =
            Node::path(wire, Route::Straight.path(Point::new(200.0, 150.0), Point::new(300.0, 300.0), Vec2::ZERO, Vec2::ZERO), Default::default());
        let start = Some(Binding { object: left, port: Port::Right });
        node.extras_mut().connector = Some(Connector { route: Route::Straight, start, end: None, keep_copied_route: false, radius: None });
        doc.insert(Some(doc.layers[0].id), 2, node).unwrap();
        let paint = paint();
        let press = PointerEvent::new(PointerKind::Down, 301.0, 299.0);
        let release = PointerEvent::new(PointerKind::Up, 400.0, 130.0);

        let unselected = Selection::default();
        let mut tool = ConnectorTool::default();
        let ctx = cx(&doc, &unselected, &paint);
        tool.pointer(&ctx, &press);
        let drawn = tool.pointer(&ctx, &release);
        assert!(matches!(drawn.as_slice(), [Action::Exec(command, _)] if command == "connector.create"), "an unselected connector is left alone");

        let mut selected = Selection::default();
        selected.set([wire]);
        let ctx = cx(&doc, &selected, &paint);
        tool.pointer(&ctx, &press);
        assert!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 301.0, 299.0)).is_empty(), "a click moves nothing");
        tool.pointer(&ctx, &press);
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Move, 400.0, 130.0));
        let overlays = tool.overlays(&ctx);
        let Overlay::Path { path, .. } = &overlays[0] else { panic!("missing preview") };
        assert_eq!(path.elements()[0], craft_geom::PathEl::MoveTo(Point::new(200.0, 150.0)), "the other end stays on its port");
        assert_eq!(
            tool.pointer(&ctx, &release),
            vec![Action::Exec("connector.set".into(), json!({"id": wire, "end": Binding { object: right, port: Port::Auto }, "reroute": true}))]
        );
        // The first point is attached: a press there is on its port and draws another connector from it, and with
        // Cmd it is dragged the same way.
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 200.0, 150.0));
        let second = tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 60.0, 400.0));
        let [Action::Exec(command, params)] = second.as_slice() else { panic!("{second:?}") };
        assert_eq!((command.as_str(), &params["start"]["object"], &params["end"]), ("connector.create", &json!(left), &json!([60.0, 400.0])));
        assert_eq!(params["start"], json!(start), "from the port the pressed end is attached to");
        let cmd = Mods { cmd: true, ..Mods::default() };
        tool.pointer(&ctx, &PointerEvent { mods: cmd, ..PointerEvent::new(PointerKind::Down, 200.0, 150.0) });
        assert_eq!(
            tool.pointer(&ctx, &PointerEvent { mods: cmd, ..PointerEvent::new(PointerKind::Up, 60.0, 400.0) }),
            vec![Action::Exec("connector.set".into(), json!({"id": wire, "start": [60.0, 400.0], "reroute": true}))]
        );
    }

    /// A press on an end that is attached to a whole shape starts the next connector from the whole shape too, though
    /// the end lies on the outline, where the pointer alone takes a fixed place.
    #[test]
    fn a_connector_started_from_an_automatic_end_is_attached_to_the_whole_shape() {
        use vectorcraft_doc::connector::Connector;
        let (mut doc, left) = doc_with_live_rect();
        let whole = Binding { object: left, port: Port::Auto };
        let wire = doc.alloc_id();
        let mut node =
            Node::path(wire, Route::Straight.path(Point::new(200.0, 150.0), Point::new(300.0, 300.0), Vec2::ZERO, Vec2::ZERO), Default::default());
        node.extras_mut().connector =
            Some(Connector { route: Route::Straight, start: Some(whole), end: None, keep_copied_route: false, radius: None });
        doc.insert(Some(doc.layers[0].id), 1, node).unwrap();
        let paint = paint();
        let press = PointerEvent::new(PointerKind::Down, 200.0, 150.0);
        let release = PointerEvent::new(PointerKind::Up, 60.0, 400.0);
        let start_of = |selection: &Selection| {
            let mut tool = ConnectorTool::default();
            let ctx = cx(&doc, selection, &paint);
            tool.pointer(&ctx, &press);
            let drawn = tool.pointer(&ctx, &release);
            let [Action::Exec(command, params)] = drawn.as_slice() else { panic!("{drawn:?}") };
            assert_eq!(command, "connector.create");
            params["start"].clone()
        };
        let mut selected = Selection::default();
        selected.set([wire]);
        assert_eq!(start_of(&selected), json!(whole));
        assert_ne!(start_of(&Selection::default()), json!(whole), "the same press with nothing selected is on the outline");
    }

    #[test]
    fn a_new_connector_follows_the_connector_selected_last_until_an_option_is_set() {
        use vectorcraft_doc::connector::Connector;
        let (mut doc, _) = doc_with_live_rect();
        let wire = |doc: &mut Document, route: Route, y: f64| {
            let id = doc.alloc_id();
            let mut node = Node::path(id, route.path(Point::new(500.0, y), Point::new(600.0, y + 40.0), Vec2::ZERO, Vec2::ZERO), Default::default());
            node.extras_mut().connector = Some(Connector { route, start: None, end: None, keep_copied_route: false, radius: None });
            doc.insert(Some(doc.layers[0].id), 1, node).unwrap()
        };
        let (curved, elbow) = (wire(&mut doc, Route::Curved, 400.0), wire(&mut doc, Route::Elbow, 500.0));
        let paint = paint();
        let draw = |tool: &mut ConnectorTool, doc: &Document, selection: &Selection| {
            let ctx = cx(doc, selection, &paint);
            tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 700.0, 20.0));
            let mut made = tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 800.0, 90.0));
            let Some(Action::Exec(_, params)) = made.pop() else { panic!("no connector drawn") };
            (params["route"].clone(), params["arrow"].clone(), params["like"].clone())
        };
        let mut tool = ConnectorTool::default();
        let none = Selection::default();
        let fresh = draw(&mut tool, &doc, &none);
        assert_eq!(fresh.2, Value::Null, "with no connector to follow the options alone decide");

        let mut both = Selection::default();
        both.set([curved, elbow]);
        assert_eq!(draw(&mut tool, &doc, &both), (json!("elbow"), json!(false), json!(elbow)), "the last of the selected connectors");
        // It is still followed once nothing is selected, and an option set since then is kept.
        tool.set_option("route", &json!("straight"));
        assert_eq!(draw(&mut tool, &doc, &both), (json!("straight"), json!(false), json!(elbow)));
        assert_eq!(draw(&mut tool, &doc, &none), (json!("straight"), json!(false), json!(elbow)));
        let mut one = Selection::default();
        one.set([curved]);
        assert_eq!(draw(&mut tool, &doc, &one), (json!("curved"), json!(false), json!(curved)));

        // An option set before the pointer first comes by is kept, and the other one follows.
        let mut early = ConnectorTool::default();
        early.set_option("route", &json!("straight"));
        assert_eq!(draw(&mut early, &doc, &both), (json!("straight"), json!(false), json!(elbow)));

        // A stroke set with nothing selected is the next connector's: the followed one gives its route, not its look.
        let mut thicker = paint.clone();
        thicker.stroke_width += 3.0;
        let drawn = {
            let ctx = cx(&doc, &none, &thicker);
            tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 700.0, 20.0));
            tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 800.0, 90.0))
        };
        let [Action::Exec(_, params)] = drawn.as_slice() else { panic!("{drawn:?}") };
        assert_eq!((&params["route"], &params["like"]), (&json!("curved"), &Value::Null));
        assert_eq!(draw(&mut tool, &doc, &one).2, json!(curved), "selected again, it is followed again");

        doc.remove(curved).unwrap();
        assert_eq!(draw(&mut tool, &doc, &none).2, Value::Null, "a connector that is gone is not followed");
    }

    #[test]
    fn a_dragged_end_previews_the_route_through_the_waypoints_the_connector_keeps() {
        use vectorcraft_doc::connector::Connector;
        let (mut doc, _) = doc_with_live_rect();
        let wire = doc.alloc_id();
        let mut node =
            Node::path(wire, Route::Straight.path(Point::new(500.0, 400.0), Point::new(600.0, 400.0), Vec2::ZERO, Vec2::ZERO), Default::default());
        node.extras_mut().connector = Some(Connector { route: Route::Straight, start: None, end: None, keep_copied_route: false, radius: None });
        let waypoint = Point::new(550.0, 450.0);
        node.extras_mut().connector_waypoints = vec![waypoint];
        doc.insert(Some(doc.layers[0].id), 1, node).unwrap();
        let mut selection = Selection::default();
        selection.set([wire]);
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let mut tool = ConnectorTool::default();
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 600.0, 400.0));
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Move, 700.0, 420.0));
        let overlays = tool.overlays(&ctx);
        let Overlay::Path { path, .. } = &overlays[0] else { panic!("missing preview") };
        assert!(path.elements().iter().any(|el| el.end_point() == Some(waypoint)), "{path:?}");
    }

    /// An elbow with two free ends that was turned a quarter is drawn upright first. The preview of a drag of its
    /// last end keeps the first corner it is drawn with, as `connector.set` does on the release, and not the corner
    /// the route from its ends would have.
    #[test]
    fn a_dragged_end_of_a_turned_elbow_previews_the_legs_it_is_drawn_with() {
        use vectorcraft_doc::connector::{Attachment, Connector};
        let drawn = [(500.0, 300.0), (500.0, 400.0), (700.0, 400.0), (700.0, 500.0)].map(Point::from);
        let (mut doc, _) = doc_with_live_rect();
        let wire = doc.alloc_id();
        let line = Route::Elbow.path_through(Attachment::free(drawn[0]), Attachment::free(drawn[3]), &drawn[1..3], None);
        let mut node = Node::path(wire, line, Default::default());
        node.extras_mut().connector = Some(Connector { route: Route::Elbow, start: None, end: None, keep_copied_route: false, radius: None });
        doc.insert(Some(doc.layers[0].id), 1, node).unwrap();
        let mut selection = Selection::default();
        selection.set([wire]);
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let mut tool = ConnectorTool::default();
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, drawn[3].x, drawn[3].y));
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Move, drawn[3].x, drawn[3].y + 10.0));
        let overlays = tool.overlays(&ctx);
        let Overlay::Path { path, .. } = &overlays[0] else { panic!("missing preview") };
        assert!(path.elements().iter().any(|el| el.end_point().is_some_and(|p| p.distance(drawn[1]) < 1e-6)), "{path:?}");
    }

    #[test]
    fn connector_does_not_snap_to_a_center_hidden_by_a_clip() {
        let (mut doc, _, clip, art) = doc_with_masked_square();
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        let at = Point::new(450.0, 450.0);
        let ctx = cx(&doc, &selection, &paint);
        assert_eq!(tool.snap.at(&ctx, at).binding, Some(Binding { object: art, port: Port::Center }));
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        *doc.node_mut(clip).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(400.0, 400.0, 430.0, 500.0));
        let ctx = ToolContext { revision: (1, 1), ..cx(&doc, &selection, &paint) };
        assert_eq!(tool.snap.at(&ctx, at).binding, None, "the clipping mask now hides the center port");
        assert!(tool.overlays(&ctx).is_empty());
        assert!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 550.0, 550.0)).is_empty());
    }

    /// A port in the hole of a letter that clips its shape takes no end of a connector, neither a new one
    /// nor one attached before. A port on the letter does, and so does each in Outline view.
    #[test]
    fn a_connector_reaches_the_ports_that_a_mask_of_type_shows() {
        let selection = Selection::default();
        let paint = paint();
        for on_letter in [false, true] {
            let square = |hole: Point, ink: Point| shapes::rectangle(Rect::from_center_size(if on_letter { ink } else { hole }, (60.0, 60.0)));
            let (doc, _, art, [hole, ink]) = doc_masked_by_a_letter(square);
            let at = if on_letter { ink } else { hole };
            let center = Some(Binding { object: art, port: Port::Center });
            let ctx = cx(&doc, &selection, &paint);
            let shown = if on_letter { center } else { None };
            assert_eq!(ConnectorTool::default().snap.at(&ctx, at).binding, shown, "on the letter: {on_letter}");
            let attached = End { at, binding: center };
            assert_eq!(attached.current(&ctx).and_then(|end| end.binding), shown, "on the letter: {on_letter}");
            let outline = ToolContext { outline: true, ..ctx };
            assert_eq!(ConnectorTool::default().snap.at(&outline, at).binding, center, "Outline view has no mask");
        }
    }

    /// A connector end takes the nearest port that shows when a nearer port of the shape is hidden.
    #[test]
    fn a_connector_reaches_past_a_hidden_port_to_one_that_shows() {
        let from_ink = |hole: Point, ink: Point| shapes::rectangle(Rect::from_center_size(hole, (2.0 * (hole.x - ink.x), 20.0)));
        let (doc, _, art, [hole, _]) = doc_masked_by_a_letter(from_ink);
        let (selection, paint) = (Selection::default(), paint());
        // Zoomed out, all the ports are in reach. The center, the top and the bottom are in the hole.
        let ctx = ToolContext { zoom: 0.05, ..cx(&doc, &selection, &paint) };
        let near_center = hole - Vec2::new(5.0, 0.0);
        // The middle of the left side shows: the end is there, held as the place on the outline the pointer is nearest.
        let (left, _) = Binding { object: art, port: Port::Left }.resolve(&doc, &doc.symbol_boxes()).unwrap();
        let end = ConnectorTool::default().snap.at(&ctx, near_center);
        assert_eq!(end.binding.map(|binding| binding.object), Some(art));
        assert!(end.at.distance(left) < 1e-6, "{:?} and {left:?}", end.at);
    }

    #[test]
    fn review_clipping_boundary_ports_snap_but_outside_ports_do_not() {
        let (mut doc, _, _, art) = doc_with_masked_square();
        *doc.node_mut(art).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(400.0, 400.0, 500.0, 500.0));
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        for at in [Point::new(500.0, 450.0), Point::new(450.0, 500.0), Point::new(450.0, 450.0)] {
            assert!(tool.snap.at(&cx(&doc, &selection, &paint), at).binding.is_some(), "{at:?}");
        }
        *doc.node_mut(art).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(400.0, 400.0, 540.0, 500.0));
        let ctx = ToolContext { revision: (2, 2), ..cx(&doc, &selection, &paint) };
        assert!(tool.snap.at(&ctx, Point::new(540.0, 450.0)).binding.is_none());
    }

    /// An end released on a visible edge next to a quarter mark that a mask hides takes the nearest place that
    /// shows, with Attach to Whole Shapes off too.
    #[test]
    fn an_outline_place_beside_a_hidden_quarter_mark_is_taken_where_the_edge_shows() {
        let (mut doc, _, clip, art) = doc_with_masked_square();
        // The top edge runs from 350 to 550, with a quarter mark at 450. The mask ends at 448.
        *doc.node_mut(art).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(350.0, 420.0, 550.0, 480.0));
        *doc.node_mut(clip).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(400.0, 400.0, 448.0, 500.0));
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        tool.set_option("float", &json!(false));
        let end = tool.snap.at(&cx(&doc, &selection, &paint), Point::new(446.0, 420.0));
        let binding = end.binding.expect("the edge shows under the pointer");
        assert!(binding.object == art && matches!(binding.port, Port::Outline { .. }), "{binding:?}");
        assert!(end.at.x <= 448.0 && (end.at.y - 420.0).abs() < 1e-6, "on the part of the edge that shows: {:?}", end.at);
    }

    #[test]
    fn review_envelope_ports_follow_content_edit_visibility() {
        use craft_geom::Affine;
        use std::sync::Arc;
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, grid_points};
        let (mut doc, object) = doc_with_live_rect();
        let rect = doc.node(object).unwrap().clone();
        doc.remove(object).unwrap();
        let id = doc.alloc_id();
        let kind = EnvelopeKind::Mesh { rows: 1, cols: 1, points: grid_points(Rect::new(300.0, 300.0, 400.0, 400.0), 1, 1), handles: vec![] };
        doc.insert(
            Some(doc.layers[0].id),
            0,
            Node::new(
                id,
                NodeKind::Envelope {
                    content: vec![Arc::new(rect)],
                    kind: Box::new(kind),
                    fidelity: 50.0,
                    editing: false,
                    options: EnvelopeOptions::NEW,
                    frame: Box::new(Affine::IDENTITY),
                },
            ),
        )
        .unwrap();
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        assert!(tool.snap.at(&cx(&doc, &selection, &paint), Point::new(150.0, 150.0)).binding.is_none());
        let isolated = ToolContext { isolation: Some(object), ..cx(&doc, &selection, &paint) };
        assert!(tool.snap.at(&isolated, Point::new(150.0, 150.0)).binding.is_none());
        if let NodeKind::Envelope { editing, .. } = &mut doc.node_mut(id).unwrap().kind {
            *editing = true;
        }
        let ctx = ToolContext { revision: (1, 1), ..cx(&doc, &selection, &paint) };
        assert!(tool.snap.at(&ctx, Point::new(150.0, 150.0)).binding.is_some());
        let isolated = ToolContext { isolation: Some(object), ..ctx };
        assert!(tool.snap.at(&isolated, Point::new(150.0, 150.0)).binding.is_some());
        let rect = doc.node(object).unwrap().clone();
        *doc.node_mut(id).unwrap() = Node::group(id, vec![Arc::new(rect)]);
        let isolated = ToolContext { revision: (3, 3), isolation: Some(object), ..cx(&doc, &selection, &paint) };
        assert!(tool.snap.at(&isolated, Point::new(150.0, 150.0)).binding.is_some(), "ordinary group isolation retains ports");
    }
}
