use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{PathData, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::connector::{
    Attachment, Binding, Connector, Label, MAX_WAYPOINTS, Route, attach, elbow_through, waypoints_around, waypoints_reattached,
};
use vectorcraft_doc::dependencies::dependency_order;
use vectorcraft_doc::dimension::DimensionSource;
use vectorcraft_doc::{Appearance, Arrowhead, Document, Node, NodeId, Selection, SymbolBoxes};

use super::{CommandSpec, Result, Session, bad, cmd, given, has_doc, switch_or};

const CREATE: &str = "connector.create";
const SET: &str = "connector.set";
const LABEL: &str = "connector.label";

#[cfg(test)]
thread_local! {
    static ROUTE_DISCOVERY_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "connector.create",
            "Smart Connector",
            ["Object"],
            None,
            "{start: [x, y] | {object, port}, end: [x, y] | {object, port}, route?: straight|curved|elbow|rounded = rounded, arrow?: bool = true, like?: connector (the new connector takes that connector's appearance and corner radius, and its route and end arrowhead where `route` and `arrow` are not given; `arrow: true` keeps the shape of its end arrowhead), around?: bool = false (an elbow or rounded route that would cross a shape gets waypoints that take it around the shapes; they are found once and kept as waypoints when the objects move), select?: bool = true (false keeps the prior selection)} draws a connector between free points or ports (top, right, bottom, left, center, auto, or {outline: {segment, t}}) on editable shapes and symbols. The path follows the bound objects until an endpoint is moved directly or its object is removed. An outline port is the place t (0 to 1) along a segment of the object's path, counting the segments of every subpath in order, and the connector leaves squarely from the outline there. An auto port attaches to the whole object and uses the side facing the other end, changing side as the objects move. A rounded route is an elbow route with rounded corners → {id}",
            has_doc,
            create
        ),
        cmd!(
            "connector.set",
            "Smart Connector Options",
            [],
            None,
            "{id?: connector (default: the selected connectors), route?: straight|curved|elbow|rounded, radius?: pt | null (the corner radius of a rounded route; null is the default), reroute?: bool = false (with a moved start or end of an elbow that has waypoints: the one to three corners nearest that end are found again, around the shapes in the way, and the rest stay), waypoints?: [[x, y], …] (the points one connector's route passes through in order; [] removes them), nudge?: {index, dx, dy, big?, fine?} (moves one waypoint by the keyboard increment in the direction dx, dy; big is ten times and fine a tenth), start?: [x, y] | {object, port}, end?: [x, y] | {object, port}} changes the routing of connectors, or moves one connector's end to a free point or attaches it to a port (top, right, bottom, left, center, auto, or {outline: {segment, t}}). An end that is not named keeps its attachment → {ids}",
            has_doc,
            set
        ),
        cmd!(
            "connector.label",
            "Smart Connector Label",
            [],
            None,
            "{id: connector, at?: [x, y] (default: the middle of the route), text?: string = \"Label\"} gives the connector its label, a centred point type object of its own with a white backing behind its characters, at the part of the route nearest `at`, and selects it; a connector has one label, so one that has a label gets no other and its label is selected → {id: the label, created: bool}. The label keeps its place along the route and its distance from it as the route changes; moved by hand it takes its new place on the route; it is deleted with its connector. Edit, style and turn it as any type",
            has_doc,
            label
        ),
        cmd!(
            query "connector.get",
            "Smart Connector Info",
            [],
            None,
            "{id} reports a connector's route, endpoints and attached ports → {id, route, radius, start, end, points, waypoints, handles (the middle of each piece of the route between ends and waypoints; a waypoint added for handle i goes at index i)}",
            has_doc,
            get
        ),
    ]
}

fn ends(path: &PathData) -> Option<[Point; 2]> {
    let [part] = path.subpaths.as_slice() else { return None };
    if part.closed || part.anchors.len() < 2 {
        return None;
    }
    Some([part.anchors.first()?.p, part.anchors.last()?.p])
}

fn endpoint(doc: &Document, scope: Option<NodeId>, p: &Value, key: &str, cmd: &str) -> Result<(Option<Binding>, Point)> {
    let value = p.get(key).ok_or_else(|| bad(cmd, format!("Missing `{key}` endpoint")))?;
    if let Some(coords) = value.as_array() {
        let [x, y] = coords.as_slice() else { return Err(bad(cmd, "A free endpoint takes two coordinates")) };
        let point = x.as_f64().zip(y.as_f64()).map(|(x, y)| Point::new(x, y)).filter(|p| p.is_finite());
        return point.map(|point| (None, point)).ok_or_else(|| bad(cmd, "Endpoint coordinates must be finite numbers"));
    }
    let bind: Binding = serde_json::from_value(value.clone()).map_err(|e| bad(cmd, format!("Invalid `{key}` endpoint: {e}")))?;
    if !doc.is_editable(bind.object) || vectorcraft_doc::hit::shaper_hides_object(doc, bind.object, scope) {
        return Err(bad(cmd, "An endpoint needs an editable shape or symbol"));
    }
    let (point, _) = bind.resolve(doc, &doc.symbol_boxes()).ok_or_else(|| bad(cmd, "The selected artwork has no connector ports"))?;
    Ok((Some(bind), point))
}

fn route_param(p: &Value, cmd: &str) -> Result<Option<Route>> {
    p.get("route")
        .map(|route| serde_json::from_value(route.clone()).map_err(|_| bad(cmd, "Route must be straight, curved, elbow or rounded")))
        .transpose()
}

/// Both ends of a route: each bound end where its port is, each free end at its point.
fn route_ends(doc: &Document, boxes: &SymbolBoxes, ends: [(Option<Binding>, Point); 2], existing: bool) -> [Attachment; 2] {
    let [from, to] = attach(doc, boxes, ends, existing);
    [from.unwrap_or(Attachment::free(ends[0].1)), to.unwrap_or(Attachment::free(ends[1].1))]
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let (start, a) = endpoint(&st.doc, st.isolation, p, "start", CREATE)?;
    let (end, b) = endpoint(&st.doc, st.isolation, p, "end", CREATE)?;
    let [from, to] = route_ends(&st.doc, &st.doc.symbol_boxes(), [(start, a), (end, b)], false);
    if from.at == to.at {
        return Err(bad(CREATE, "The endpoints must be at different positions"));
    }
    // The connector whose look the new one takes: its appearance, and its route and radius unless they are given.
    let like = match given(p, "like") {
        None => None,
        Some(id) => {
            let node = id.as_u64().and_then(|id| st.doc.node(NodeId(id)));
            let found = node.and_then(|node| Some((node.extras().connector?, Appearance::clone(&node.appearance))));
            Some(found.ok_or_else(|| bad(CREATE, "`like` must be the id of a smart connector"))?)
        }
    };
    let route = route_param(p, CREATE)?.or(like.as_ref().map(|(connector, _)| connector.route)).unwrap_or(Route::Rounded);
    let radius = like.as_ref().and_then(|(connector, _)| connector.radius);
    let parent = st.target_parent_for_path()?;
    let arrow = match given(p, "arrow") {
        None => None,
        Some(_) => Some(switch_or(p, "arrow", false, CREATE)?),
    };
    let copied = like.is_some();
    let mut appearance = match like {
        Some((_, appearance)) => appearance,
        None => {
            let stroke = if s.paint.stroke.is_none() { Paint::solid(Color::BLACK) } else { s.paint.stroke.clone() };
            Appearance::basic(Paint::None, stroke, s.paint.stroke_width.max(1.0))
        }
    };
    // The way around shapes is looked for once, here: after this the connector keeps the waypoints it was given.
    let waypoints = if switch_or(p, "around", false, CREATE)? {
        waypoints_around(&st.doc, &st.doc.symbol_boxes(), route, from, to, [start.map(|b| b.object), end.map(|b| b.object)])
    } else {
        Vec::new()
    };
    if let Some(stroke) = appearance.stroke_mut() {
        if !copied {
            // An arrowhead's tip is on the connector's end, so that it touches the shape the end is attached to.
            stroke.arrow_align = vectorcraft_doc::appearance::ArrowAlign::Tip;
            // Twice the size a 1 pt line's arrowhead has, so that the direction reads on a diagram.
            stroke.arrow_scale = (200.0, 200.0);
        }
        // A copied end arrowhead stays as it is unless `arrow` says otherwise, and `arrow` keeps its shape.
        match arrow {
            Some(false) => stroke.end_arrow = None,
            None if copied => {}
            Some(true) if stroke.end_arrow.is_some() => {}
            // A connector that follows no other has an end arrowhead unless `arrow` is false.
            Some(true) | None => stroke.end_arrow = Some(Arrowhead::Triangle),
        }
    }
    let id = s.edit("Smart Connector", |doc, selection| {
        let id = doc.alloc_id();
        let mut node = Node::path(id, route.path_through(from, to, &waypoints, radius), appearance);
        node.extras_mut().connector = Some(Connector { route, start, end, keep_copied_route: false, radius });
        node.extras_mut().connector_waypoints = waypoints;
        doc.insert(parent, usize::MAX, node)?;
        selection.set([id]);
        Ok(id)
    })?;
    Ok(json!({"id": id}))
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let doc = &st.doc;
    let is_connector = |id: NodeId| doc.node(id).is_some_and(|node| node.extras().connector.is_some());
    let ids: Vec<NodeId> = match p.get("id") {
        Some(id) => vec![id.as_u64().map(NodeId).ok_or_else(|| bad(SET, "`id` must be a connector id"))?],
        None => st.selection.objects.iter().copied().filter(|&id| is_connector(id)).collect(),
    };
    if ids.is_empty() {
        return Err(bad(SET, "Select a smart connector or give its id"));
    }
    if let Some(&id) = ids.iter().find(|&&id| !is_connector(id) || !doc.is_editable(id)) {
        return Err(bad(SET, format!("Object {} is not an editable smart connector", id.0)));
    }
    let route = route_param(p, SET)?;
    let mut moved = [None, None];
    for (slot, key) in moved.iter_mut().zip(["start", "end"]) {
        if p.get(key).is_some() {
            *slot = Some(endpoint(doc, st.isolation, p, key, SET)?);
        }
    }
    let radius = match p.get("radius") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(r) => Some(Some(r.as_f64().filter(|r| r.is_finite() && *r >= 0.0).ok_or_else(|| bad(SET, "`radius` must be 0 or more, or null"))?)),
    };
    let waypoints = match p.get("waypoints") {
        None => None,
        Some(list) => {
            let list = list.as_array().ok_or_else(|| bad(SET, "`waypoints` must be a list of [x, y] points"))?;
            if list.len() > MAX_WAYPOINTS {
                return Err(bad(SET, format!("A connector keeps at most {MAX_WAYPOINTS} waypoints")));
            }
            let point = |v: &Value| match v.as_array().map(Vec::as_slice) {
                Some([x, y]) => x.as_f64().zip(y.as_f64()).map(|(x, y)| Point::new(x, y)).filter(|p| p.is_finite()),
                _ => None,
            };
            Some(list.iter().map(|v| point(v).ok_or_else(|| bad(SET, "Each waypoint must be [x, y]"))).collect::<Result<Vec<Point>>>()?)
        }
    };
    let nudge = match p.get("nudge") {
        None => None,
        Some(n) => {
            let index = n.get("index").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok());
            let by = |key: &str| n.get(key).and_then(Value::as_f64).filter(|v| v.is_finite());
            let (Some(index), Some(dx), Some(dy)) = (index, by("dx"), by("dy")) else {
                return Err(bad(SET, "`nudge` must be {index, dx, dy}"));
            };
            if waypoints.is_some() {
                return Err(bad(SET, "Give waypoints or a nudge, not both"));
            }
            let step =
                crate::cmd::object::nudge_step(s.prefs.keyboard_increment, switch_or(n, "big", false, SET)?, switch_or(n, "fine", false, SET)?);
            Some((index, craft_geom::Vec2::new(dx * step, dy * step)))
        }
    };
    if route.is_none() && moved == [None, None] && radius.is_none() && waypoints.is_none() && nudge.is_none() {
        return Err(bad(SET, "Give a route, a radius, waypoints, a start or an end to change"));
    }
    if (moved != [None, None] || waypoints.is_some() || nudge.is_some()) && ids.len() != 1 {
        return Err(bad(SET, "An end can be moved and waypoints set on one connector at a time"));
    }
    let reroute = switch_or(p, "reroute", false, SET)?;
    let changed = ids.clone();
    s.edit("Smart Connector Options", move |doc, selection| {
        let mut changes = Vec::new();
        {
            let boxes = doc.symbol_boxes();
            for id in ids {
                let node = doc.node(id).ok_or_else(|| bad(SET, "Unknown connector"))?;
                let mut connector = node.extras().connector.ok_or_else(|| bad(SET, "The object is not a smart connector"))?;
                let mut points = node.path_data().and_then(ends).ok_or_else(|| bad(SET, "The connector has no endpoints"))?;
                // The corners the route has before an end moves, for the ones beside a moved end to be found again.
                let was = {
                    let [from, to] = route_ends(doc, &boxes, [(connector.start, points[0]), (connector.end, points[1])], true);
                    elbow_through(from, to, &node.extras().connector_waypoints)
                };
                connector.route = route.unwrap_or(connector.route);
                connector.radius = radius.unwrap_or(connector.radius);
                let given = waypoints.is_some() || nudge.is_some();
                let mut waypoints = waypoints.clone().unwrap_or_else(|| node.extras().connector_waypoints.clone());
                if let Some((index, by)) = nudge {
                    *waypoints.get_mut(index).ok_or_else(|| bad(SET, "The connector has no waypoint at that index"))? += by;
                }
                for (i, end) in moved.into_iter().enumerate() {
                    let Some((binding, at)) = end else { continue };
                    *(if i == 0 { &mut connector.start } else { &mut connector.end }) = binding;
                    points[i] = at;
                }
                connector.keep_copied_route = false;
                let [from, to] = route_ends(doc, &boxes, [(connector.start, points[0]), (connector.end, points[1])], true);
                if from.at == to.at {
                    return Err(bad(SET, "The endpoints must be at different positions"));
                }
                if let (true, false, [first, last]) = (reroute, given, moved.map(|end| end.is_some()))
                    && first != last
                    && was.len() > 2
                {
                    let ends = [(from, connector.start.map(|b| b.object)), (to, connector.end.map(|b| b.object))];
                    waypoints = waypoints_reattached(doc, &boxes, connector.route, ends, &was[1..was.len() - 1], last);
                }
                let path = connector.route.path_through(from, to, &waypoints, connector.radius);
                changes.push((id, RouteChange { connector: Some(connector), path: Some(path), waypoints: Some(waypoints) }));
            }
        }
        for (id, change) in changes {
            change.apply(doc, id, selection);
        }
        Ok(())
    })?;
    Ok(json!({"ids": changed}))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    const GET: &str = "connector.get";
    let id = p.get("id").and_then(Value::as_u64).map(NodeId).ok_or_else(|| bad(GET, "Missing connector id"))?;
    let st = s.doc()?;
    let node = st.doc.node(id).ok_or_else(|| bad(GET, "Unknown connector"))?;
    let c = node.extras().connector.ok_or_else(|| bad(GET, "The object is not a smart connector"))?;
    let [a, b] = node.path_data().and_then(ends).ok_or_else(|| bad(GET, "The connector has no endpoints"))?;
    let [from, to] = route_ends(&st.doc, &st.doc.symbol_boxes(), [(c.start, a), (c.end, b)], true);
    let waypoints = &node.extras().connector_waypoints;
    let xy = |p: &Point| [p.x, p.y];
    let handles: Vec<_> = c.route.span_middles(from, to, waypoints).iter().map(xy).collect();
    let waypoints: Vec<_> = waypoints.iter().map(xy).collect();
    Ok(
        json!({"id":id,"route":c.route,"radius":c.radius,"start":c.start,"end":c.end,"points":[xy(&a), xy(&b)],"waypoints":waypoints,"handles":handles,"label":label_of(&st.doc, id)}),
    )
}

/// `roots` and, after them, the label of each connector among them that is not among them or inside one of them
/// already: a label is copied with its connector.
pub(crate) fn with_labels(doc: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let mut all = roots.to_vec();
    if !doc.connectors {
        return all;
    }
    let mut labels = Vec::new();
    doc.walk(|node| {
        if let Some(label) = node.extras().connector_label
            && roots.contains(&label.connector)
        {
            labels.push(node.id);
        }
    });
    for label in labels {
        if !doc.ancestry(label).is_some_and(|up| up.iter().any(|id| roots.contains(id))) {
            all.push(label);
        }
    }
    all
}

/// The text object that labels connector `id`.
fn label_of(doc: &Document, id: NodeId) -> Option<NodeId> {
    let mut found = None;
    doc.walk(|node| {
        if found.is_none() && node.extras().connector_label.is_some_and(|label| label.connector == id) {
            found = Some(node.id);
        }
    });
    found
}

fn label(s: &mut Session, p: &Value) -> Result<Value> {
    use vectorcraft_doc::{AppearanceItem, Effect, FillLayer, Justify, NodeKind, TextObject};
    let id = p.get("id").and_then(Value::as_u64).map(NodeId).ok_or_else(|| bad(LABEL, "Missing connector id"))?;
    let at = match p.get("at") {
        None => None,
        Some(at) => {
            let point = at.as_array().and_then(|xy| Some(Point::new(xy.first()?.as_f64()?, xy.get(1)?.as_f64()?))).filter(|p| p.is_finite());
            Some(point.ok_or_else(|| bad(LABEL, "`at` takes two finite coordinates"))?)
        }
    };
    let text = match p.get("text") {
        None => "Label",
        Some(text) => text.as_str().filter(|text| !text.is_empty()).ok_or_else(|| bad(LABEL, "`text` must be a string that is not empty"))?,
    };
    let st = s.doc()?;
    let node = st.doc.node(id).ok_or_else(|| bad(LABEL, "Unknown connector"))?;
    if node.extras().connector.is_none() {
        return Err(bad(LABEL, "The object is not a smart connector"));
    }
    if let Some(existing) = label_of(&st.doc, id) {
        s.select(|_, selection| selection.set([existing]))?;
        return Ok(json!({"id": existing, "created": false}));
    }
    let route = node.path_data().ok_or_else(|| bad(LABEL, "The connector has no route"))?.clone();
    let parent = st.doc.parent_of(id);
    let system_layout = st.doc.setup.system_layout;
    let style = super::create::new_type_style(s, &json!({}), LABEL)?;
    let mut type_object = TextObject::point(Point::ZERO, text, style);
    type_object.para = super::create::new_type_para();
    type_object.para.justify = Justify::Center;
    type_object.system_layout = system_layout;
    super::typecmd::refresh_bounds(&mut type_object);
    let made = s.edit("Smart Connector Label", |doc, selection| {
        let label_id = doc.alloc_id();
        let mut made = Node::new(label_id, NodeKind::Text(Box::new(type_object)));
        // A white fill of the label's own below its characters, a little larger than they are, hides the line
        // under the label.
        let mut backing = FillLayer::new(Paint::solid(Color::WHITE));
        backing.effects.push(Effect {
            id: "convertToShape.rectangle".into(),
            params: json!({"relative": true, "extraW": 8, "extraH": 4}),
            visible: true,
        });
        made.appearance.items.insert(0, AppearanceItem::Fill(backing));
        made.appearance.set_contents_at(1);
        let center = made.geometric_bounds().map_or(Point::ZERO, |bounds| bounds.center());
        let place =
            Label::on(id, &route, at.unwrap_or_else(|| Label { connector: id, at: 0.5, offset: Vec2::ZERO, placed: Point::ZERO }.center(&route)));
        // A new label sits on the line itself.
        let place = Label { offset: Vec2::ZERO, ..place };
        let place = Label { placed: place.center(&route), ..place };
        if let NodeKind::Text(t) = &mut made.kind {
            t.xf = craft_geom::Affine::translate(place.placed - center) * t.xf;
        }
        made.extras_mut().connector_label = Some(place);
        // Above its connector, so that its backing covers the line.
        let index = doc.index_path(id).and_then(|path| path.last().map(|i| i + 1)).unwrap_or(usize::MAX);
        doc.insert(parent, index, made)?;
        selection.set([label_id]);
        Ok(label_id)
    })?;
    Ok(json!({"id": made, "created": true}))
}

/// Keeps each connector label at its place on its connector's route, in the same history step as the edit that
/// changed the route. A label whose center is not where it was put has been moved by hand: it takes the place on
/// the route nearest to where it is now. A label whose connector is gone goes with it, and one whose connector is
/// an ordinary path now is type like any other.
pub(crate) fn refresh_labels(doc: &mut Arc<Document>, selection: &mut Selection) {
    enum Change {
        Remove,
        Unlink,
        Place(Label, Vec2),
    }
    let mut labels = Vec::new();
    doc.walk(|node| {
        if let Some(label) = node.extras().connector_label {
            labels.push((node.id, label, node.geometric_bounds().map(|bounds| bounds.center())));
        }
    });
    let mut changes = Vec::new();
    for (id, label, center) in labels {
        let Some(connector) = doc.node(label.connector) else {
            changes.push((id, Change::Remove));
            continue;
        };
        let Some(route) = connector.path_data().filter(|_| connector.extras().connector.is_some()) else {
            changes.push((id, Change::Unlink));
            continue;
        };
        let Some(center) = center else { continue };
        let now = if center.distance(label.placed) > 1e-6 { Label::on(label.connector, route, center) } else { label };
        let now = Label { placed: now.center(route), ..now };
        if now != label || now.placed.distance(center) > 1e-9 {
            changes.push((id, Change::Place(now, now.placed - center)));
        }
    }
    if changes.is_empty() {
        return;
    }
    let doc = Arc::make_mut(doc);
    for (id, change) in changes {
        match change {
            Change::Remove => {
                if doc.remove(id).is_ok() {
                    selection.remove(id);
                }
            }
            Change::Unlink => {
                if let Some(node) = doc.node_mut(id) {
                    node.extras_mut().connector_label = None;
                }
            }
            Change::Place(label, by) => {
                let Some(node) = doc.node_mut(id) else { continue };
                node.extras_mut().connector_label = Some(label);
                if let vectorcraft_doc::NodeKind::Text(t) = &mut node.kind {
                    t.xf = craft_geom::Affine::translate(by) * t.xf;
                }
            }
        }
    }
}

/// Keep updates in the same history step as the edit that moved a bound object. An ordinary
/// anchor edit can detach one end; unrelated edits leave the connector's geometry alone.
/// Returns the document before rerouting so that dependent art can follow the changed paths.
pub(crate) fn refresh(
    doc: &mut Arc<Document>,
    prior_edit: Option<(&Document, &Selection)>,
    selection: &mut Selection,
    bound_art: Option<&mut Vec<NodeId>>,
) -> Option<Arc<Document>> {
    if !doc.connectors {
        return None;
    }
    #[cfg(test)]
    ROUTE_DISCOVERY_PASSES.set(ROUTE_DISCOVERY_PASSES.get() + 1);
    let mut routes = Vec::new();
    let mut groups = Vec::new();
    let mut shapers = Vec::new();
    let mut dimensions = Vec::new();
    doc.walk(|node| {
        if let Some(connector) = node.extras().connector {
            routes.push((node, PreparedRoute::new(node, connector, prior_edit)));
        }
        if let Some(group) = node.extras().objects_on_path.as_deref()
            && node.children().is_some_and(|children| children.iter().any(|child| child.id == group.path))
        {
            groups.push((node.id, group.path));
        }
        if let Some(sources) = super::shaper::source_group(node) {
            shapers.push((node.id, sources.id));
        }
        if let Some(source) = node.extras().dimension.as_deref().and_then(|dimension| dimension.source.as_ref()) {
            dimensions.push((node.id, source));
        }
    });
    if let Some(bound_art) = bound_art
        && (!shapers.is_empty() || doc.dimensions)
    {
        bound_art.extend(
            routes
                .iter()
                .filter_map(|(_, route)| route.connector)
                .flat_map(|connector| [connector.start, connector.end].into_iter().flatten().map(|binding| binding.object)),
        );
        bound_art.sort_unstable();
        bound_art.dedup();
    }
    let any = routes.iter().any(|(_, route)| route.connector.is_some());
    if let Some(order) = PlacementOrder::new(doc, &routes, groups, shapers, &dimensions) {
        let routes: Vec<_> = routes.into_iter().map(|(_, route)| route).collect();
        return order.refresh(doc, &routes, selection);
    }
    let boxes = doc.symbol_boxes();
    let pending: Vec<_> = routes.iter().filter_map(|(node, route)| route.change(node, doc, &boxes, false).map(|change| (node.id, change))).collect();
    drop(boxes);
    if pending.is_empty() {
        if doc.connectors != any {
            Arc::make_mut(doc).connectors = any;
        }
        return None;
    }
    let before_route = doc.clone();
    let doc = Arc::make_mut(doc);
    doc.connectors = any;
    for (id, change) in pending {
        change.apply(doc, id, selection);
    }
    Some(before_route)
}

struct PreparedRoute {
    id: NodeId,
    connector: Option<Connector>,
}

impl PreparedRoute {
    fn new(node: &Node, mut connector: Connector, prior_edit: Option<(&Document, &Selection)>) -> Self {
        let Some([a, b]) = node.path_data().and_then(ends) else { return Self { id: node.id, connector: None } };
        // Detect a drag before moving path members. Their automatic motion does not detach a port.
        if let Some((before, selected)) = prior_edit
            && let Some(old) = before.node(node.id)
            && old.extras().connector == Some(connector)
            && let Some(old_path) = old.path_data()
            && let Some([old_a, old_b]) = ends(old_path)
            && let Some(anchors) = selected.anchors.get(&node.id)
        {
            if a != old_a && anchors.contains(&(0, 0)) {
                connector.start = None;
                connector.keep_copied_route = false;
            }
            if b != old_b && anchors.contains(&(0, old_path.subpaths[0].anchors.len() - 1)) {
                connector.end = None;
                connector.keep_copied_route = false;
            }
        }
        Self { id: node.id, connector: Some(connector) }
    }

    fn change(&self, node: &Node, doc: &Document, boxes: &SymbolBoxes, cyclic: bool) -> Option<RouteChange> {
        let Some(mut connector) = self.connector else { return Some(RouteChange { connector: None, path: None, waypoints: None }) };
        let path = node.path_data()?;
        let [a, b] = ends(path)?;
        let [start, end] = attach(doc, boxes, [(connector.start, a), (connector.end, b)], true);
        connector.start = connector.start.filter(|_| start.is_some());
        connector.end = connector.end.filter(|_| end.is_some());
        let (from, to) = (start.unwrap_or(Attachment::free(a)), end.unwrap_or(Attachment::free(b)));
        connector.keep_copied_route &= (start.is_some() != end.is_some()) && from.at == a && to.at == b;
        // Old files and a newly attached object can form a cycle. Keep the explicit endpoints
        // and stored links until an edit breaks the cycle. A repeated reroute can drift forever.
        let reroutes = !cyclic && !connector.keep_copied_route && (start.is_some() || end.is_some());
        // Waypoints go along when both ends move alike, as when the two attached objects move together.
        let shift = from.at - a;
        let stored = &node.extras().connector_waypoints;
        let waypoints =
            (reroutes && !stored.is_empty() && shift != craft_geom::Vec2::ZERO && shift.is_finite() && ((to.at - b) - shift).hypot() < 1e-6)
                .then(|| stored.iter().map(|w| *w + shift).collect::<Vec<_>>());
        let path = reroutes
            .then(|| connector.route.path_through(from, to, waypoints.as_ref().unwrap_or(stored), connector.radius))
            .filter(|next| next != path);
        (node.extras().connector != Some(connector) || path.is_some()).then_some(RouteChange { connector: Some(connector), path, waypoints })
    }
}

struct RouteChange {
    connector: Option<Connector>,
    path: Option<PathData>,
    /// The waypoints to store, where they change.
    waypoints: Option<Vec<Point>>,
}

impl RouteChange {
    fn apply(self, doc: &mut Document, id: NodeId, selection: &mut Selection) {
        let Some(node) = doc.node_mut(id) else { return };
        node.extras_mut().connector = self.connector;
        if let Some(waypoints) = self.waypoints
            && node.extras().connector_waypoints != waypoints
        {
            node.extras_mut().connector_waypoints = waypoints;
        }
        if let Some(new) = self.path
            && let Some(path) = node.path_data_mut()
        {
            // Generated bends have no identity across a rebuild. Only the endpoints follow it.
            if (selection.anchors.contains_key(&id) || selection.key_anchor.is_some_and(|(key, _)| key == id))
                && let (Some(old_last), Some(new_last)) = (last_anchor(path), last_anchor(&new))
            {
                let mut mapping = vec![None; old_last + 1];
                mapping[0] = Some(0);
                mapping[old_last] = Some(new_last);
                selection.renumber_anchors(id, &[mapping], &new);
            }
            *path = new;
        }
    }
}

struct PlacementOrder {
    groups: Vec<(NodeId, usize)>,
    steps: Vec<usize>,
    cyclic: Vec<bool>,
    waiting_for_dependency: Vec<bool>,
}

impl PlacementOrder {
    fn new(
        doc: &Document,
        routes: &[(&Node, PreparedRoute)],
        groups: Vec<(NodeId, NodeId)>,
        shapers: Vec<(NodeId, NodeId)>,
        dimensions: &[(NodeId, &DimensionSource)],
    ) -> Option<Self> {
        let compound_target = routes.iter().any(|(_, route)| {
            route.connector.is_some_and(|spec| {
                [spec.start, spec.end]
                    .into_iter()
                    .flatten()
                    .any(|binding| doc.node(binding.object).is_some_and(|node| matches!(node.kind, vectorcraft_doc::NodeKind::Compound { .. })))
            })
        });
        if groups.is_empty() && shapers.is_empty() && dimensions.is_empty() && !compound_target {
            return None;
        }
        let route_by_id: HashMap<_, _> =
            routes.iter().enumerate().filter(|(_, (_, route))| route.connector.is_some()).map(|(i, (_, route))| (route.id, i)).collect();
        let groups: Vec<_> = groups.into_iter().filter_map(|(group, path)| Some((group, *route_by_id.get(&path)?))).collect();
        if groups.is_empty() && shapers.is_empty() && dimensions.is_empty() && !compound_target {
            return None;
        }
        let placement_by_id: HashMap<_, _> =
            groups.iter().enumerate().map(|(i, &(group, guide))| (group, (routes.len() + i, routes[guide].1.id))).collect();
        // The session rebuilds Shaper and Dimension art; their inputs can still close a route cycle.
        let shaper_start = routes.len() + groups.len();
        let shaper_by_id: HashMap<_, _> = shapers.iter().enumerate().map(|(i, &(group, source))| (group, (shaper_start + i, source))).collect();
        let dimension_start = shaper_start + shapers.len();
        let dimension_by_id: HashMap<_, _> = dimensions.iter().enumerate().map(|(i, &(group, _))| (group, dimension_start + i)).collect();
        let mut dependencies = vec![Vec::new(); dimension_start + dimensions.len()];
        let mut ancestry = HashMap::new();
        for (i, (_, route)) in routes.iter().enumerate() {
            let Some(spec) = route.connector else { continue };
            // Follow dependencies of the route itself and of both attached objects.
            let nodes = [Some(route.id), spec.start.map(|binding| binding.object), spec.end.map(|binding| binding.object)];
            for id in nodes.into_iter().flatten() {
                let ancestors = ancestry.entry(id).or_insert_with(|| doc.ancestry(id).unwrap_or_default());
                for pair in ancestors.windows(2) {
                    if let Some(&(placement, path)) = placement_by_id.get(&pair[0])
                        && path != pair[1]
                    {
                        dependencies[i].push(placement);
                    }
                    if let Some(&(shaper, sources)) = shaper_by_id.get(&pair[0]) {
                        // The originals feed the Shaper. A port on a generated face follows its result.
                        if id == route.id && pair[1] == sources {
                            dependencies[shaper].push(i);
                        } else if id != route.id && pair[1] != sources {
                            dependencies[i].push(shaper);
                        }
                    }
                    if id != route.id
                        && let Some(&dimension) = dimension_by_id.get(&pair[0])
                    {
                        dependencies[i].push(dimension);
                    }
                }
            }
            for binding in [spec.start, spec.end].into_iter().flatten() {
                if let Some(target) = doc.node(binding.object)
                    && matches!(target.kind, vectorcraft_doc::NodeKind::Compound { .. })
                {
                    target.walk(&mut |child| {
                        if let Some(&dependency) = route_by_id.get(&child.id) {
                            dependencies[i].push(dependency);
                        }
                    });
                }
            }
            dependencies[i].sort_unstable();
            dependencies[i].dedup();
        }
        for (i, &(_, guide)) in groups.iter().enumerate() {
            dependencies[routes.len() + i].push(guide);
        }
        let route_dependencies = &dependencies[..routes.len()];
        if groups.is_empty() && route_dependencies.iter().all(Vec::is_empty) {
            return None;
        }
        for (i, &(_, source)) in dimensions.iter().enumerate() {
            let after = &mut dependencies[dimension_start + i];
            for id in source.nodes() {
                after.extend(route_by_id.get(&id).copied());
                let ancestors = ancestry.entry(id).or_insert_with(|| doc.ancestry(id).unwrap_or_default());
                for pair in ancestors.windows(2) {
                    if let Some(&(placement, path)) = placement_by_id.get(&pair[0])
                        && pair[1] != path
                    {
                        after.push(placement);
                    }
                    if let Some(&(shaper, originals)) = shaper_by_id.get(&pair[0])
                        && pair[1] != originals
                    {
                        after.push(shaper);
                    }
                    after.extend(dimension_by_id.get(&pair[0]).copied());
                }
            }
        }
        let (steps, cyclic) = dependency_order(&dependencies);
        // The session handles acyclic Shapers and Dimensions. Their routes can use the batched pass.
        if groups.is_empty()
            && !cyclic[..routes.len()].contains(&true)
            && dependencies[..routes.len()].iter().all(|after| after.iter().all(|&id| id >= routes.len()))
        {
            return None;
        }
        let waiting_for_dependency = dependencies[..routes.len()].iter().map(|after| !after.is_empty()).collect();
        Some(Self { groups, steps, cyclic, waiting_for_dependency })
    }

    fn refresh(self, doc: &mut Arc<Document>, routes: &[PreparedRoute], selection: &mut Selection) -> Option<Arc<Document>> {
        let mut before_route = None;
        let mut rerouted = vec![false; routes.len()];
        let mut ready: Vec<_> = {
            let boxes = doc.symbol_boxes();
            routes
                .iter()
                .zip(&self.waiting_for_dependency)
                .map(|(route, &waiting)| if waiting { None } else { doc.node(route.id).and_then(|node| route.change(node, doc, &boxes, false)) })
                .collect()
        };
        for step in self.steps {
            if let Some(route) = routes.get(step) {
                let change = if self.waiting_for_dependency[step] {
                    doc.node(route.id).and_then(|node| route.change(node, doc, &doc.symbol_boxes(), self.cyclic[step]))
                } else {
                    ready[step].take()
                };
                if let Some(change) = change {
                    before_route.get_or_insert_with(|| doc.clone());
                    rerouted[step] = change.path.is_some();
                    change.apply(Arc::make_mut(doc), route.id, selection);
                }
            } else if let Some(&(group, guide)) = self.groups.get(step - routes.len())
                && rerouted[guide]
            {
                let doc = Arc::make_mut(doc);
                let placed = super::objects_on_path::place_groups(doc, &[group]);
                super::keep_aligned_in(doc, &placed);
            }
        }
        before_route
    }
}

fn last_anchor(path: &PathData) -> Option<usize> {
    path.subpaths.first()?.anchors.len().checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Vec2;
    use vectorcraft_doc::connector::Port;

    fn corners(session: &Session, id: &Value) -> Vec<Point> {
        let doc = &session.active().unwrap().doc;
        doc.node(NodeId(id.as_u64().unwrap())).unwrap().path_data().unwrap().subpaths[0].anchors.iter().map(|anchor| anchor.p).collect()
    }

    fn crosses(points: &[Point], x: f64, y: f64) -> bool {
        // Every test box is 60 units square.
        points.windows(2).any(|leg| {
            (1..40).any(|i| {
                let p = leg[0].lerp(leg[1], f64::from(i) / 40.0);
                p.x > x && p.x < x + 60.0 && p.y > y && p.y < y + 60.0
            })
        })
    }

    #[test]
    fn an_automatic_connector_changes_sides_and_stays_outside_its_objects_as_one_moves() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let left = session.execute("shape.rectangle", &json!({"x": 100, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
        let right = session.execute("shape.rectangle", &json!({"x": 400, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
        let ends = json!({"start": {"object": left, "port": "auto"}, "end": {"object": right, "port": "auto"}, "route": "elbow"});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        let query = json!({"id": id});
        let before = session.execute("connector.get", &query).unwrap();
        assert_eq!(before["points"], json!([[160.0, 330.0], [400.0, 330.0]]), "side by side, the facing sides join");
        assert_eq!(before["start"]["port"], "auto");

        // Each position of the second box puts a different pair of sides face to face.
        for (x, y) in [(100.0, 600.0), (100.0, 0.0), (400.0, 600.0), (-200.0, 300.0), (130.0, 420.0)] {
            session.execute("object.move", &json!({"ids": [right], "dx": x - 400.0, "dy": y - 300.0})).unwrap();
            let points = corners(&session, &id);
            assert!(points.len() >= 2, "a route has a leg at {x},{y}: {points:?}");
            assert!(points.windows(2).all(|leg| leg[0].x == leg[1].x || leg[0].y == leg[1].y), "right-angle legs at {x},{y}: {points:?}");
            assert!(!crosses(&points, 100.0, 300.0) && !crosses(&points, x, y), "outside both boxes at {x},{y}: {points:?}");
            let (first, last) = (points[0], points[points.len() - 1]);
            let on_edge = |p: Point, x: f64, y: f64| p.x >= x && p.x <= x + 60.0 && p.y >= y && p.y <= y + 60.0;
            assert!(on_edge(first, 100.0, 300.0) && on_edge(last, x, y), "both ends stay on their boxes at {x},{y}: {points:?}");
            let toward = Point::new(x + 30.0, y + 30.0) - Point::new(130.0, 330.0);
            assert!((first - Point::new(130.0, 330.0)).dot(toward) > 0.0, "the start uses a side that faces the moved box at {x},{y}: {points:?}");
            let now = session.execute("connector.get", &query).unwrap();
            assert_eq!((&now["start"], &now["end"]), (&before["start"], &before["end"]), "the attachments are kept");
            session.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(session.execute("connector.get", &query).unwrap(), before);
        }
    }

    #[test]
    fn a_connector_drawn_around_a_shape_keeps_that_way_as_waypoints_when_a_shape_moves() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let bounds = |session: &Session, id: &Value| {
            let doc = &session.active().unwrap().doc;
            vectorcraft_doc::connector::target_bounds(doc, doc.node(NodeId(id.as_u64().unwrap())).unwrap(), &doc.symbol_boxes()).unwrap()
        };
        let (a, b) = (bounds(&session, &left), bounds(&session, &right));
        // A shape in the gap between the two, on the line the plain elbow takes.
        let gap = json!({"x": a.x1 + (b.x0 - a.x1) * 0.4, "y": a.y0.min(b.y0) - 5.0, "width": (b.x0 - a.x1) * 0.2, "height": a.y1.max(b.y1) - a.y0.min(b.y0) + 10.0});
        session.execute("shape.rectangle", &gap).unwrap();
        let ends = |around: bool| json!({"start": {"object": left, "port": "auto"}, "end": {"object": right, "port": "auto"}, "route": "elbow", "around": around});
        let waypoints = |session: &mut Session, id: &Value| session.execute("connector.get", &json!({"id": id})).unwrap()["waypoints"].clone();
        let plain = session.execute("connector.create", &ends(false)).unwrap()["id"].clone();
        assert_eq!(waypoints(&mut session, &plain), json!([]), "without `around` the elbow crosses the shape");
        let id = session.execute("connector.create", &ends(true)).unwrap()["id"].clone();
        let drawn = waypoints(&mut session, &id);
        assert!(!drawn.as_array().unwrap().is_empty(), "the way around is kept as waypoints");
        // Moving a connected shape reroutes through the same waypoints: no new way around is looked for.
        session.execute("object.move", &json!({"ids": [right], "dx": 0.0, "dy": 80.0})).unwrap();
        assert_eq!(waypoints(&mut session, &id), drawn);
    }

    #[test]
    fn a_connector_label_follows_its_route_keeps_the_place_it_is_moved_to_and_goes_with_its_connector() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": "elbow"});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        let made = session.execute("connector.label", &json!({"id": id, "text": "yes"})).unwrap();
        assert_eq!(made["created"], true);
        let label = NodeId(made["id"].as_u64().unwrap());
        assert_eq!(session.execute("connector.get", &json!({"id": id})).unwrap()["label"], made["id"]);
        // Where the label is, and how far that is from the place its link gives it on the route as it is now.
        let placed = |session: &Session| {
            let doc = &session.active().unwrap().doc;
            let node = doc.node(label).unwrap();
            let link = node.extras().connector_label.unwrap();
            let route = doc.node(link.connector).unwrap().path_data().unwrap();
            let center = node.geometric_bounds().unwrap().center();
            (center, center.distance(link.center(route)), link.offset)
        };
        let (first, off, offset) = placed(&session);
        assert!(off < 1e-6 && offset.hypot() < 1e-6, "a new label is on the line: {off} {offset:?}");
        // The route changes: the label goes with it.
        session.execute("object.move", &json!({"ids": [right], "dx": 0.0, "dy": 90.0})).unwrap();
        let (moved, off, _) = placed(&session);
        assert!(off < 1e-6 && moved.distance(first) > 1.0, "{first:?} {moved:?} {off}");
        // Moved by hand, it keeps its distance from the line as the route changes again.
        session.execute("object.move", &json!({"ids": [label.0], "dx": 17.0, "dy": -14.0})).unwrap();
        let (_, off, offset) = placed(&session);
        assert!(off < 1e-6 && offset.hypot() > 1.0, "the move is the label's offset: {off} {offset:?}");
        session.execute("object.move", &json!({"ids": [left], "dx": 0.0, "dy": 40.0})).unwrap();
        let (_, off, after) = placed(&session);
        assert!(off < 1e-6 && (after - offset).hypot() < 1e-6, "{off} {after:?}");
        // A connector has one label.
        let again = session.execute("connector.label", &json!({"id": id})).unwrap();
        assert_eq!((again["created"].clone(), again["id"].clone()), (json!(false), made["id"].clone()));
        // The label goes with its connector, and comes back with it.
        session.execute("select.set", &json!({"ids": [id]})).unwrap();
        session.execute("edit.clear", &json!({})).unwrap();
        assert!(session.active().unwrap().doc.node(label).is_none());
        session.execute("edit.undo", &json!({})).unwrap();
        assert!(session.active().unwrap().doc.node(label).is_some());
    }

    #[test]
    fn a_duplicated_or_pasted_connector_is_a_connector_joined_to_the_copies_made_with_it() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": "rounded"});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        let copies = |session: &mut Session, ids: Value| {
            session.execute("select.set", &json!({"ids": ids})).unwrap();
            session.execute("edit.duplicate", &json!({})).unwrap();
            session.active().unwrap().selection.objects.clone()
        };
        // Alone: the copy keeps its route but holds on to nothing.
        let alone = copies(&mut session, json!([id]));
        let copy = session.execute("connector.get", &json!({"id": alone[0].0})).unwrap();
        assert_eq!((copy["route"].clone(), copy["start"].clone(), copy["end"].clone()), (json!("rounded"), Value::Null, Value::Null));
        // With the objects it joins: the copy joins their copies.
        let all = copies(&mut session, json!([left, right, id]));
        let doc = &session.active().unwrap().doc;
        let wire = all.iter().find_map(|id| doc.node(*id)?.extras().connector).unwrap();
        let joined = [wire.start.unwrap().object, wire.end.unwrap().object];
        assert!(joined.iter().all(|end| all.contains(end)), "{joined:?} among {all:?}");
        // Copied and pasted, as duplicated.
        session.execute("select.set", &json!({"ids": [id]})).unwrap();
        session.execute("edit.copy", &json!({})).unwrap();
        session.execute("edit.paste", &json!({})).unwrap();
        let pasted = session.active().unwrap().selection.objects.clone();
        let doc = &session.active().unwrap().doc;
        assert!(pasted[0] != NodeId(id.as_u64().unwrap()) && doc.node(pasted[0]).unwrap().extras().connector.is_some());
    }

    #[test]
    fn a_label_is_duplicated_and_pasted_with_its_connector_and_labels_the_copy() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        let label = session.execute("connector.label", &json!({"id": id})).unwrap()["id"].clone();
        // The labels in the document, each with the connector it labels.
        let labels = |session: &Session| {
            let mut found = Vec::new();
            session.active().unwrap().doc.walk(|node| found.extend(node.extras().connector_label.map(|label| (node.id.0, label.connector.0))));
            found.sort_unstable();
            found
        };
        let original = (label.as_u64().unwrap(), id.as_u64().unwrap());
        assert_eq!(labels(&session), [original]);
        for copy in ["edit.duplicate", "edit.paste"] {
            let before = labels(&session);
            session.execute("select.set", &json!({"ids": [id]})).unwrap();
            if copy == "edit.paste" {
                session.execute("edit.copy", &json!({})).unwrap();
            }
            session.execute(copy, &json!({})).unwrap();
            let made: Vec<_> = labels(&session).into_iter().filter(|label| !before.contains(label)).collect();
            let [(text, wire)] = made[..] else { panic!("{copy}: one more label, of the copy: {made:?}") };
            let doc = &session.active().unwrap().doc;
            assert!(wire != original.1 && doc.node(NodeId(wire)).unwrap().extras().connector.is_some(), "{copy}");
            // Only the connector's copy is selected, and its label is on its line.
            assert_eq!(session.active().unwrap().selection.objects, [NodeId(wire)], "{copy}");
            let node = doc.node(NodeId(text)).unwrap();
            let on_line = node.extras().connector_label.unwrap().center(doc.node(NodeId(wire)).unwrap().path_data().unwrap());
            assert!(node.geometric_bounds().unwrap().center().distance(on_line) < 1e-6, "{copy}");
        }
    }

    #[test]
    fn an_end_moved_with_reroute_finds_the_corners_beside_it_again_and_without_it_keeps_the_waypoints() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": "elbow"});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        // The route is taken far below both boxes before it comes back up to the end.
        let detour = json!([[200.0, 130.0], [200.0, 380.0], [300.0, 380.0], [300.0, 270.0]]);
        let waypoints = |session: &mut Session| session.execute("connector.get", &json!({"id": id})).unwrap()["waypoints"].clone();
        let top = json!({"object": right, "port": "top"});
        session.execute("connector.set", &json!({"id": id, "waypoints": detour})).unwrap();
        session.execute("connector.set", &json!({"id": id, "end": top})).unwrap();
        assert_eq!(waypoints(&mut session), detour, "a moved end alone keeps every waypoint");
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("connector.set", &json!({"id": id, "end": top, "reroute": true})).unwrap();
        let now = waypoints(&mut session);
        assert_ne!(now, detour, "the corners beside the moved end are found again");
        assert_eq!(now[0], detour[0], "the corner by the other end stays");
    }

    #[test]
    fn waypoints_stay_on_the_route_and_follow_when_both_shapes_move_together() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let ends = json!({"start": {"object": left, "port": "auto"}, "end": {"object": right, "port": "auto"}, "route": "rounded", "arrow": true});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        let query = json!({"id": id});
        let info = session.execute("connector.get", &query).unwrap();
        assert_eq!(info["handles"].as_array().unwrap().len(), 1, "a route without waypoints offers one new waypoint");
        let node = |session: &Session| session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
        assert_eq!(node(&session).appearance.stroke().unwrap().arrow_align, vectorcraft_doc::appearance::ArrowAlign::Tip);
        assert_eq!(node(&session).appearance.stroke().unwrap().arrow_scale, (200.0, 200.0));
        let on_route = |session: &Session, p: Point| {
            let path = node(session).path_data().unwrap().to_bezpath();
            // A rounded corner at the waypoint cuts it by less than the radius, which is 3 pt here.
            path.segments().any(|piece| craft_geom::kurbo::ParamCurveNearest::nearest(&piece, p, 1e-6).distance_sq < 9.0)
        };
        let waypoint = |session: &mut Session| {
            let w = session.execute("connector.get", &query).unwrap()["waypoints"][0].clone();
            Point::new(w[0].as_f64().unwrap(), w[1].as_f64().unwrap())
        };
        session.execute("connector.set", &json!({"id": id, "waypoints": [[180.0, 20.0]], "radius": 3.0})).unwrap();
        let first = waypoint(&mut session);
        assert!(on_route(&session, first), "the route passes through the waypoint");
        assert_eq!(session.execute("connector.get", &query).unwrap()["handles"].as_array().unwrap().len(), 2);

        // One shape moves: the waypoint stays and the route still passes through it.
        session.execute("object.move", &json!({"ids": [right], "dx": 15.0, "dy": 60.0})).unwrap();
        assert_eq!(waypoint(&mut session), first);
        assert!(on_route(&session, first));

        // Both shapes move alike: the waypoint goes with them.
        session.execute("object.move", &json!({"ids": [left, right], "dx": 40.0, "dy": -10.0})).unwrap();
        let moved = waypoint(&mut session);
        assert!((moved - first - Vec2::new(40.0, -10.0)).hypot() < 1e-6, "{moved:?}");
        assert!(on_route(&session, moved));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(waypoint(&mut session), first, "undo puts the waypoint back with the shapes");

        // The connector moved with its shapes carries its waypoint once.
        session.execute("object.move", &json!({"ids": [left, right, id], "dx": 5.0, "dy": 5.0})).unwrap();
        assert!((waypoint(&mut session) - first - Vec2::new(5.0, 5.0)).hypot() < 1e-6);

        // A nudge moves the waypoint in the direction given, further with `big`.
        let before = waypoint(&mut session);
        session.execute("connector.set", &json!({"id": id, "nudge": {"index": 0, "dx": 1, "dy": 0}})).unwrap();
        let small = waypoint(&mut session) - before;
        session.execute("connector.set", &json!({"id": id, "nudge": {"index": 0, "dx": 1, "dy": 0, "big": true}})).unwrap();
        let big = waypoint(&mut session) - before - small;
        assert!(small.x > 0.0 && small.y == 0.0 && big.x > small.x, "{small:?} {big:?}");
        assert!(session.execute("connector.set", &json!({"id": id, "nudge": {"index": 4, "dx": 1, "dy": 0}})).is_err());

        session.execute("connector.set", &json!({"id": id, "waypoints": []})).unwrap();
        assert!(session.execute("connector.get", &query).unwrap()["waypoints"].as_array().unwrap().is_empty());
        for bad in [json!({"id": id, "waypoints": [[1.0]]}), json!({"id": id, "radius": -1.0}), json!({"id": id, "waypoints": "none"})] {
            assert!(session.execute("connector.set", &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_outline_end_keeps_its_place_on_the_path_as_the_shape_moves_and_turns() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let port = json!({"outline": {"segment": 1, "t": 0.2}});
        let ends = json!({"start": {"object": left, "port": port}, "end": {"object": right, "port": "auto"}, "route": "elbow"});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        let query = json!({"id": id});
        let place = |session: &mut Session| {
            let doc = &session.active().unwrap().doc;
            let piece = doc.node(NodeId(left.as_u64().unwrap())).unwrap().path_data().unwrap().to_bezpath().segments().nth(1).unwrap();
            craft_geom::ParamCurve::eval(&piece, 0.2)
        };
        let start = |session: &mut Session| {
            let points = session.execute("connector.get", &query).unwrap()["points"].clone();
            Point::new(points[0][0].as_f64().unwrap(), points[0][1].as_f64().unwrap())
        };
        let before = place(&mut session);
        assert!(start(&mut session).distance(before) < 1e-9);
        assert_eq!(session.execute("connector.get", &query).unwrap()["start"]["port"], port);
        session.execute("object.move", &json!({"ids": [left], "dx": 40, "dy": -25})).unwrap();
        assert!(start(&mut session).distance(before + Vec2::new(40.0, -25.0)) < 1e-9, "the end moves with its shape");
        session.execute("object.rotate", &json!({"ids": [left], "angle": 30})).unwrap();
        let turned = place(&mut session);
        assert!(turned.distance(before + Vec2::new(40.0, -25.0)) > 1.0 && start(&mut session).distance(turned) < 1e-9, "and turns with it");
        assert!(
            session.execute("connector.set", &json!({"id": id, "start": {"object": left, "port": {"outline": {"segment": 40, "t": 0.5}}}})).is_err()
        );
    }

    #[test]
    fn a_connector_made_like_another_takes_its_look_route_and_radius() {
        let mut session = Session::new();
        two_boxes(&mut session);
        let first = session.execute("connector.create", &json!({"start": [20, 300], "end": [120, 360], "route": "rounded", "arrow": true})).unwrap();
        session.execute("connector.set", &json!({"radius": 3})).unwrap();
        session.execute("stroke.set", &json!({"weight": 5, "dash": [4, 2]})).unwrap();
        session.execute("select.none", &json!({})).unwrap();
        let node = |session: &Session, id: &Value| session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
        let model = node(&session, &first["id"]);

        let second = session.execute("connector.create", &json!({"start": [220, 300], "end": [320, 360], "like": first["id"]})).unwrap();
        let copy = node(&session, &second["id"]);
        assert_eq!(copy.appearance, model.appearance, "the stroke, its dashes and its arrowhead are the first connector's");
        let (made, from) = (copy.extras().connector.unwrap(), model.extras().connector.unwrap());
        assert_eq!((made.route, made.radius), (from.route, from.radius));

        // What the command is given wins over the connector it follows, and the rest of the look stays.
        let plain = json!({"start": [220, 20], "end": [320, 80], "like": first["id"], "route": "straight", "arrow": false});
        let third = session.execute("connector.create", &plain).unwrap();
        let third = node(&session, &third["id"]);
        let (stroke, was) = (third.appearance.stroke().unwrap(), model.appearance.stroke().unwrap());
        assert_eq!(third.extras().connector.unwrap().route, Route::Straight);
        assert!(stroke.end_arrow.is_none() && was.end_arrow.is_some());
        assert_eq!((stroke.width, &stroke.dash), (was.width, &was.dash));

        let rectangle = session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        assert!(session.execute("connector.create", &json!({"start": [0, 0], "end": [9, 9], "like": rectangle})).is_err(), "a shape is no connector");
    }

    #[test]
    fn connector_set_changes_the_route_and_reattaches_an_end() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let id = session
            .execute("connector.create", &json!({"start": {"object": left, "port": "right"}, "end": [300, 150], "route": "straight"}))
            .unwrap()["id"]
            .clone();
        let query = json!({"id": id});
        assert_eq!(corners(&session, &id).len(), 2);

        // With no id the selected connector is changed.
        session.execute("connector.set", &json!({"route": "elbow", "end": {"object": right, "port": "auto"}})).unwrap();
        let attached = session.execute("connector.get", &query).unwrap();
        assert_eq!((&attached["route"], &attached["end"]["port"], &attached["start"]["port"]), (&json!("elbow"), &json!("auto"), &json!("right")));
        let points = corners(&session, &id);
        assert!(points.len() > 2 && !crosses(&points, 80.0, 100.0) && !crosses(&points, 340.0, 240.0), "{points:?}");
        session.execute("object.move", &json!({"ids": [right], "dx": 0, "dy": -140})).unwrap();
        assert_eq!(
            session.execute("connector.get", &query).unwrap()["points"],
            json!([[140.0, 130.0], [340.0, 130.0]]),
            "the new end follows its box"
        );

        session.execute("connector.set", &json!({"id": id, "end": [250, 300]})).unwrap();
        let freed = session.execute("connector.get", &query).unwrap();
        assert_eq!((&freed["end"], &freed["points"][1]), (&Value::Null, &json!([250.0, 300.0])));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap()["end"]["port"], "auto");

        for (params, why) in [
            (json!({"id": id}), "nothing to change"),
            (json!({"id": left, "route": "curved"}), "not a connector"),
            (json!({"id": id, "route": "zigzag"}), "unknown route"),
            (json!({"id": id, "end": {"object": id, "port": "auto"}}), "a connector has no ports"),
            (json!({"id": id, "end": [140, 130]}), "both ends at one point"),
        ] {
            assert!(session.execute("connector.set", &params).is_err(), "{why}");
        }
        session.execute("select.none", &json!({})).unwrap();
        assert!(session.execute("connector.set", &json!({"route": "curved"})).is_err(), "nothing is selected");
    }

    #[test]
    fn envelope_ports_suspend_existing_links_and_reject_new_ones() {
        use craft_geom::{Affine, Rect};
        use vectorcraft_doc::NodeKind;
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, grid_points};
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let target = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
        let envelope = s
            .edit("Envelope fixture", |doc, _| {
                let rect = doc.node(target).unwrap().clone();
                doc.remove(target)?;
                let id = doc.alloc_id();
                doc.insert(
                    Some(doc.layers[0].id),
                    0,
                    Node::new(
                        id,
                        NodeKind::Envelope {
                            content: vec![Arc::new(rect)],
                            kind: Box::new(EnvelopeKind::Mesh {
                                rows: 1,
                                cols: 1,
                                points: grid_points(Rect::new(300.0, 300.0, 400.0, 400.0), 1, 1),
                                handles: vec![],
                            }),
                            fidelity: 50.0,
                            editing: false,
                            options: EnvelopeOptions::NEW,
                            frame: Box::new(Affine::IDENTITY),
                        },
                    ),
                )?;
                Ok(id)
            })
            .unwrap();
        let params = json!({"start": [20, 20], "end": {"object": target.0, "port": "right"}});
        assert!(s.execute("connector.create", &params).is_err());
        s.select(|_, selection| selection.set([envelope])).unwrap();
        s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
        let wire = s.execute("connector.create", &params).unwrap()["id"].clone();
        let query = json!({"id": wire});
        let before = s.execute("connector.get", &query).unwrap();
        s.select(|_, selection| selection.set([envelope])).unwrap();
        s.execute("object.envelope.editContents", &json!({"editing": false})).unwrap();
        assert_eq!(s.execute("connector.get", &query).unwrap(), before);
        assert!(s.execute("connector.create", &params).is_err());
        s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
        s.execute("object.move", &json!({"ids": [target], "dx": 25, "dy": 0})).unwrap();
        assert_ne!(s.execute("connector.get", &query).unwrap()["points"], before["points"]);
        s.select(|_, selection| selection.set([envelope])).unwrap();
        s.execute("object.envelope.editContents", &json!({"editing": false})).unwrap();
        s.edit("Remove hidden source", |doc, _| {
            doc.remove(target)?;
            Ok(())
        })
        .unwrap();
        assert!(s.execute("connector.get", &query).unwrap()["end"].is_null());
        assert!(s.execute("connector.create", &params).is_err());
        assert!(s.execute("connector.create", &json!({"start": [20, 20], "end": {"object": 999999, "port": "right"}})).is_err());
    }

    fn revision_editing_mask() -> (Session, NodeId) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let obj = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 500, "height": 400})).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.makeOpacityMask", &json!({"ids": [obj]})).unwrap();
        assert!(s.doc().unwrap().doc.mask_edit.is_some());
        (s, NodeId(obj))
    }

    #[test]
    fn revision_mask_stores_final_dimension_route() {
        let (mut s, obj) = revision_editing_mask();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let dimension = s
            .execute(
                "dimension.create",
                &json!({"source": {"kind": "extent", "node": target}, "orientation": "horizontal", "options": {"units": "pt"}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let line = horizontal_dimension_line(&s.doc().unwrap().doc, NodeId(dimension));
        let wire =
            s.execute("connector.create", &json!({"start": [140, 350], "end": {"object": line, "port": "center"}})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.move", &json!({"ids": [target], "dx": 25, "dy": 0})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let live = doc.node(NodeId(wire)).unwrap().path_data().unwrap();
        let mut stored = None;
        doc.node(obj).unwrap().extras().mask.as_ref().unwrap().art.walk(&mut |n| {
            if n.id == NodeId(wire) {
                stored = n.path_data().cloned();
            }
        });
        assert_eq!(stored.as_ref(), Some(live));
    }

    #[test]
    fn mask_release_remaps_only_internal_links() {
        let (mut s, obj) = revision_editing_mask();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let wire =
            s.execute("connector.create", &json!({"start": [140, 350], "end": {"object": target, "port": "right"}})).unwrap()["id"].as_u64().unwrap();
        s.edit("External binding fixture", |doc, _| {
            doc.node_mut(NodeId(wire)).unwrap().extras_mut().connector.as_mut().unwrap().start = Some(Binding { object: obj, port: Port::Right });
            Ok(())
        })
        .unwrap();
        s.execute("transparency.releaseOpacityMask", &json!({"id": obj})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut released = None;
        doc.walk(|node| {
            if let Some(connector) = node.extras().connector {
                released = Some((node.id, connector));
            }
        });
        let (copy, connector) = released.expect("released connector");
        assert_ne!(copy, NodeId(wire));
        assert!(connector.start.is_none());
        let binding = connector.end.expect("internal binding");
        assert_ne!(json!(binding.object), target);
        let old = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        s.execute("object.move", &json!({"ids": [binding.object], "dx": 25, "dy": 0})).unwrap();
        assert_eq!(s.execute("connector.get", &json!({"id": copy})).unwrap()["points"][1], json!([old.x + 25.0, old.y]));
    }

    #[test]
    fn mask_copy_keeps_the_route_after_dropping_an_external_link() {
        for reenter in [false, true] {
            let (mut s, obj) = revision_editing_mask();
            let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
            let wire = s
                .execute("connector.create", &json!({"start": [250, 0], "end": {"object": target, "port": "right"}, "route": "elbow"}))
                .unwrap()["id"]
                .as_u64()
                .map(NodeId)
                .unwrap();
            s.edit("External binding fixture", |doc, _| {
                doc.node_mut(wire).unwrap().extras_mut().connector.as_mut().unwrap().start = Some(Binding { object: obj, port: Port::Top });
                Ok(())
            })
            .unwrap();
            let before = s.doc().unwrap().doc.node(wire).unwrap().path_data().unwrap().clone();
            assert_eq!(before.subpaths[0].anchors.len(), 3);

            if reenter {
                s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
                s.execute("transparency.editOpacityMask", &json!({"id": obj})).unwrap();
            } else {
                s.execute("transparency.releaseOpacityMask", &json!({"id": obj})).unwrap();
            }
            let doc = &s.doc().unwrap().doc;
            let mut copied = None;
            doc.walk(|node| {
                if let Some(connector) = node.extras().connector {
                    copied = Some((node.id, connector));
                }
            });
            let (copy, connector) = copied.unwrap();
            assert_ne!(copy, wire);
            assert!(connector.start.is_none());
            let binding = connector.end.unwrap();
            assert_ne!(json!(binding.object), target);
            assert_eq!(doc.node(copy).unwrap().path_data(), Some(&before));
            s.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 20, "height": 20})).unwrap();
            assert_eq!(s.doc().unwrap().doc.node(copy).unwrap().path_data(), Some(&before));
            s.execute("object.move", &json!({"ids": [binding.object], "dx": 25, "dy": 0})).unwrap();
            let after = s.doc().unwrap().doc.node(copy).unwrap().path_data().unwrap();
            assert_eq!(ends(after).unwrap(), [Point::new(250.0, 0.0), Point::new(205.0, 120.0)]);
            assert_eq!(after.subpaths[0].anchors.len(), 4);
        }
    }

    #[test]
    fn reroute_keeps_endpoint_identity_and_clears_generated_bends() {
        for (picks, key, expected, expected_key, shrink, segment) in [
            (vec![(0, 0), (0, 2)], (0, 2), vec![(0, 0)], None, true, false),
            (vec![(0, 3)], (0, 3), vec![(0, 2)], Some((0, 2)), true, false),
            (vec![(0, 1), (0, 2)], (0, 1), vec![], None, false, true),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let a = Point::new(10.0, 10.0);
            let b = Point::new(80.0, 80.0);
            let dir = Vec2::new(0.0, 1.0);
            let old = Route::Elbow.path(a, b, dir, dir);
            let new = Route::Elbow.path(a, b + Vec2::new(10.0, 10.0), if shrink { Vec2::ZERO } else { dir }, dir);
            assert_eq!(last_anchor(&old), Some(3));
            assert_eq!(last_anchor(&new), Some(if shrink { 2 } else { 3 }));
            let id = doc.alloc_id();
            doc.insert(Some(doc.layers[0].id), 0, Node::path(id, old, Appearance::default_art())).unwrap();
            let mut selection = Selection::default();
            selection.anchors.insert(id, picks.into_iter().collect());
            selection.key_anchor = Some((id, key));
            if segment {
                selection.segments.insert(id, [(0, 1)].into_iter().collect());
            }
            RouteChange { connector: None, path: Some(new), waypoints: None }.apply(&mut doc, id, &mut selection);
            assert_eq!(selection.anchors.get(&id).cloned().unwrap_or_default(), expected.into_iter().collect());
            assert_eq!(selection.key_anchor, expected_key.map(|anchor| (id, anchor)));
            assert!(!selection.segments.contains_key(&id));
        }
    }

    #[test]
    fn revision_mask_reentry_keeps_internal_bindings() {
        let (mut s, obj) = revision_editing_mask();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        s.execute("connector.create", &json!({"start": [140, 350], "end": {"object": target, "port": "right"}})).unwrap();
        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        s.execute("transparency.editOpacityMask", &json!({"id": obj.0})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut wire = None;
        doc.node(doc.mask_edit.unwrap().layer).unwrap().walk(&mut |n| {
            if n.extras().connector.is_some() {
                wire = Some(n.id);
            }
        });
        let wire = wire.expect("reopened connector");
        let binding = doc.node(wire).unwrap().extras().connector.unwrap().end.unwrap();
        let old = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        s.execute("object.move", &json!({"ids": [binding.object.0], "dx": 25, "dy": 0})).unwrap();
        assert_eq!(s.execute("connector.get", &json!({"id": wire.0})).unwrap()["points"][1], json!([old.x + 25.0, old.y]));
    }

    #[test]
    fn revision_symbol_creation_update_and_duplicate_keep_bindings() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let wire = s.execute("connector.create", &json!({"start": [140, 350], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Bound", "ids": [target, wire]})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let art = &doc.symbols.iter().find(|x| x.name == "Bound").unwrap().art;
        let mut binding = None;
        art.walk(&mut |n| {
            if let Some(c) = n.extras().connector {
                binding = c.end;
            }
        });
        let binding = binding.expect("stored binding");
        let mut found = false;
        art.walk(&mut |n| found |= n.id == binding.object);
        assert!(found);
        s.execute("symbol.edit", &json!({"name": "Bound"})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut count = 0;
        doc.node(doc.symbol_edit.as_ref().unwrap().layer).unwrap().walk(&mut |n| {
            count += usize::from(n.extras().connector.is_some());
        });
        assert_eq!(count, 1);
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        s.execute("symbol.duplicate", &json!({"name": "Bound", "newName": "Copy"})).unwrap();
        let target = s.execute("shape.rectangle", &json!({"x": 200, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let wire = s.execute("connector.create", &json!({"start": [240, 350], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        s.execute("symbol.update", &json!({"name": "Bound", "ids": [target, wire]})).unwrap();
        for name in ["Bound", "Copy"] {
            let doc = &s.doc().unwrap().doc;
            let art = &doc.symbols.iter().find(|x| x.name == name).unwrap().art;
            let mut binding = None;
            art.walk(&mut |n| {
                if let Some(c) = n.extras().connector {
                    binding = c.end;
                }
            });
            let binding = binding.expect("retained definition binding");
            let mut found = false;
            art.walk(&mut |n| found |= n.id == binding.object);
            assert!(found);
        }
    }

    #[test]
    fn a_connector_follows_its_bound_port_and_undo_restores_both() {
        for route in ["straight", "curved", "elbow"] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let left = session.execute("shape.rectangle", &json!({"x": 80, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
            let right = session.execute("shape.rectangle", &json!({"x": 340, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
            let id = session
                .execute(
                    "connector.create",
                    &json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": route}),
                )
                .unwrap()["id"]
                .clone();
            let query = json!({"id": id});
            let before = session.execute("connector.get", &query).unwrap();
            assert_eq!(before["points"], json!([[140.0, 130.0], [340.0, 130.0]]), "{route}");

            session.execute("object.move", &json!({"ids": [left], "dx": 15, "dy": 20})).unwrap();
            let moved = session.execute("connector.get", &query).unwrap();
            assert_eq!(moved["points"], json!([[155.0, 150.0], [340.0, 130.0]]), "{route}");
            assert_eq!((&moved["start"], &moved["end"]), (&before["start"], &before["end"]));

            session.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(session.execute("connector.get", &query).unwrap(), before, "{route}");
        }
    }

    fn two_boxes(session: &mut Session) -> (Value, Value) {
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let left = session.execute("shape.rectangle", &json!({"x": 80, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
        let right = session.execute("shape.rectangle", &json!({"x": 340, "y": 240, "width": 60, "height": 60})).unwrap()["id"].clone();
        (left, right)
    }

    #[test]
    fn reversing_a_connector_reverses_both_live_bindings_and_undo_restores_them() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let id = session
            .execute(
                "connector.create",
                &json!({"start":{"object":left,"port":"bottom"},"end":{"object":right,"port":"top"},"arrow":true,"route":"elbow"}),
            )
            .unwrap()["id"]
            .clone();
        let query = json!({"id": id});
        let before = session.execute("connector.get", &query).unwrap();
        session.execute("select.set", &json!({"ids": [id]})).unwrap();
        assert_eq!(session.execute("path.reverse", &json!({})).unwrap()["changed"], 1);
        let reversed = session.execute("connector.get", &query).unwrap();
        assert_eq!(reversed["start"], before["end"]);
        assert_eq!(reversed["end"], before["start"]);
        assert_eq!(reversed["points"], json!([before["points"][1], before["points"][0]]));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap(), before);
    }

    #[test]
    fn a_detached_elbow_end_stays_selected_when_the_route_loses_a_corner() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let id = session
            .execute("connector.create", &json!({"start":{"object":left,"port":"bottom"},"end":{"object":right,"port":"top"},"route":"elbow"}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let node = NodeId(id);
        session.execute("select.anchors", &json!({"id": id, "mode": "set", "anchors": [[0, 3]]})).unwrap();
        session.execute("object.move", &json!({"dx": 30, "dy": 15})).unwrap();
        let query = json!({"id": id});
        let detached = session.execute("connector.get", &query).unwrap();
        assert!(detached["end"].is_null());
        assert_eq!(detached["points"], json!([[110.0, 160.0], [400.0, 255.0]]));
        assert_eq!(session.doc().unwrap().selection.anchors.get(&node).map(|items| items.iter().copied().collect::<Vec<_>>()), Some(vec![(0, 2)]));
        session.execute("object.move", &json!({"dx": 8, "dy": 7})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap()["points"], json!([[110.0, 160.0], [408.0, 262.0]]));
    }

    fn attach_members(session: &mut Session, path: &Value) -> [NodeId; 2] {
        let members = [90, 280].map(|x| {
            let id = session.execute("shape.rectangle", &json!({"x": x, "y": 320, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            NodeId(id)
        });
        session.execute("object.objectsOnPath.attach", &json!({"path": path, "ids": members.map(|id| id.0)})).unwrap();
        members
    }

    fn member_center(session: &Session, id: NodeId) -> Point {
        session.doc().unwrap().doc.bounds_of(&[id], false).unwrap().center()
    }

    #[test]
    fn objects_on_a_connector_follow_an_ordinary_port_move() {
        let mut session = Session::new();
        let (_, target) = two_boxes(&mut session);
        let path =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        let [first, last] = attach_members(&mut session, &path);
        assert_eq!(member_center(&session, last), Point::new(400.0, 270.0));

        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        assert_eq!(member_center(&session, first), Point::new(100.0, 270.0));
        assert_eq!(member_center(&session, last), Point::new(420.0, 270.0));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), Point::new(400.0, 270.0));
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), Point::new(420.0, 270.0));
    }

    #[test]
    fn a_connector_bound_to_an_object_on_another_connector_follows_in_the_same_edit() {
        let mut session = Session::new();
        let (_, target) = two_boxes(&mut session);
        let guide =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        let [first, last] = attach_members(&mut session, &guide);
        let binding = Binding { object: last, port: Port::Right };
        let wire = session.execute("connector.create", &json!({"start": [320, 220], "end": binding})).unwrap()["id"].clone();
        let query = json!({"id": wire});
        let original_wire = session.execute("connector.get", &query).unwrap();
        let original_last = member_center(&session, last);
        assert_eq!(original_wire["points"][1], json!([original_last.x + 10.0, original_last.y]));

        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        let moved_last = member_center(&session, last);
        assert_eq!(moved_last, original_last + Vec2::new(20.0, 0.0));
        assert_eq!(member_center(&session, first), Point::new(100.0, 270.0));
        let moved = session.execute("connector.get", &query).unwrap();
        assert_eq!(moved["start"], original_wire["start"]);
        assert_eq!(moved["points"][0], original_wire["points"][0]);
        assert_eq!(moved["end"], original_wire["end"]);
        assert_eq!(moved["points"][1], json!([moved_last.x + 10.0, moved_last.y]));

        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), original_last);
        assert_eq!(session.execute("connector.get", &query).unwrap(), original_wire);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), moved_last);
        assert_eq!(session.execute("connector.get", &query).unwrap(), moved);
    }

    #[test]
    fn a_nested_member_port_updates_the_next_two_connectors_in_order() {
        let mut session = Session::new();
        let (_, target) = two_boxes(&mut session);
        let guide =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        let rect = |session: &mut Session, x: i64| {
            session.execute("shape.rectangle", &json!({"x": x, "y": 320, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let first = rect(&mut session, 90);
        let port_shape = rect(&mut session, 280);
        let same_group = rect(&mut session, 305);
        session.execute("select.set", &json!({"ids": [port_shape, same_group]})).unwrap();
        let nested = session.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        session.execute("object.objectsOnPath.attach", &json!({"path": guide, "ids": [first, nested], "pivot": 4, "rotate": 0})).unwrap();
        let next =
            session.execute("connector.create", &json!({"start": [320, 270], "end": {"object": port_shape, "port": "right"}})).unwrap()["id"].clone();
        let [_, end_member] = attach_members(&mut session, &next);
        let last =
            session.execute("connector.create", &json!({"start": [320, 220], "end": {"object": end_member, "port": "right"}})).unwrap()["id"].clone();
        let initial = session.execute("connector.get", &json!({"id": last})).unwrap();
        let origin = initial["points"][1][0].as_f64().unwrap();

        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        for (connector, member) in [(&next, NodeId(port_shape)), (&last, end_member)] {
            let center = member_center(&session, member);
            let wire = session.execute("connector.get", &json!({"id": connector})).unwrap();
            assert_eq!(wire["points"][1], json!([center.x + 10.0, center.y]));
        }
        let moved = session.execute("connector.get", &json!({"id": last})).unwrap();
        assert_eq!(moved["points"][1][0].as_f64().unwrap(), origin + 20.0);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &json!({"id": last})).unwrap(), initial);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &json!({"id": last})).unwrap(), moved);
    }

    #[test]
    fn a_connector_bound_to_its_own_path_member_does_not_drift_on_unrelated_edits() {
        let mut session = Session::new();
        let (unrelated, _) = two_boxes(&mut session);
        let right = session.execute("shape.rectangle", &json!({"x": 390, "y": 260, "width": 20, "height": 20})).unwrap()["id"].clone();
        let left = session.execute("shape.rectangle", &json!({"x": 90, "y": 250, "width": 20, "height": 20})).unwrap()["id"].clone();
        let wire =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": right, "port": "right"}})).unwrap()["id"].clone();
        session.execute("object.objectsOnPath.attach", &json!({"path": wire, "ids": [left, right], "pivot": 4, "rotate": 0})).unwrap();
        let query = json!({"id": wire});
        let previous = session.execute("connector.get", &query).unwrap();
        let member = NodeId(right.as_u64().unwrap());
        let center = member_center(&session, member);
        assert_eq!(previous["end"], json!({"object": right, "port": "right"}));
        for dx in [4, 6] {
            session.execute("object.move", &json!({"ids": [unrelated], "dx": dx, "dy": 0})).unwrap();
            assert_eq!(session.execute("connector.get", &query).unwrap(), previous);
            assert_eq!(member_center(&session, member), center);
        }
        session.execute("object.objectsOnPath.detach", &json!({"member": right})).unwrap();
        let restored = session.execute("connector.get", &query).unwrap();
        assert_eq!(restored["end"], previous["end"]);
        assert_eq!(restored["points"][1], json!([center.x + 10.0, center.y]));
    }

    #[test]
    fn dependent_art_follows_a_connector_while_its_symbol_is_being_edited() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let text = session
            .execute("text.create", &json!({"x": 32, "y": 28, "text": "words ".repeat(250), "size": 14, "area": {"width": 450, "height": 300}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let shape = session.execute("shape.rectangle", &json!({"x": 40, "y": 60, "width": 40, "height": 40})).unwrap()["id"].clone();
        session.execute("symbol.new", &json!({"name": "Source", "ids": [shape]})).unwrap();
        let instance = session.execute("symbol.place", &json!({"name": "Source", "x": 290, "y": 210})).unwrap()["id"].as_u64().unwrap();
        let binding = Binding { object: NodeId(instance), port: Port::Right };
        let id = session.execute("connector.create", &json!({"start": [100, 210], "end": binding})).unwrap()["id"].clone();
        let query = json!({"id": id});
        let source = json!({"source": {"kind": "extent", "node": id}, "options": {"units": "pt"}});
        let dimension = session.execute("dimension.create", &source).unwrap()["id"].as_u64().unwrap();
        let [_, last] = attach_members(&mut session, &id);
        let elbow = session.execute("connector.create", &json!({"start": [90, 60], "end": binding, "route": "elbow"})).unwrap()["id"].clone();
        session.execute("object.textWrap.make", &json!({"ids": [elbow], "offset": 6})).unwrap();
        let measure = |session: &Session| {
            let doc = &session.doc().unwrap().doc;
            doc.node(NodeId(dimension)).unwrap().extras().dimension.as_deref().unwrap().b
        };
        let wrap = |session: &Session| {
            let node = session.doc().unwrap().doc.node(NodeId(text)).unwrap();
            let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("expected area text") };
            text.wrap.clone()
        };
        let before_measure = measure(&session);
        assert_eq!(before_measure, Point::new(310.0, 210.0));
        assert_eq!(member_center(&session, last), before_measure);
        session.execute("symbol.edit", &json!({"id": instance})).unwrap();
        let before = session.execute("connector.get", &query).unwrap()["points"][1].clone();
        let before_wrap = wrap(&session);
        assert!(!before_wrap.is_empty());
        let doc = &session.doc().unwrap().doc;
        let editing = doc.symbol_edit.as_ref().unwrap().layer;
        let art = doc.node(editing).unwrap().children().unwrap()[0].id;
        session.execute("object.scale", &json!({"ids": [art.0], "sx": 200, "sy": 100})).unwrap();
        let doc = &session.doc().unwrap().doc;
        assert!(doc.symbol_edit.is_some());
        let (port, _) = binding.resolve(doc, &doc.symbol_boxes()).unwrap();
        let expected = json!([port.x, port.y]);
        assert_ne!(expected, before);
        assert_eq!(session.execute("connector.get", &query).unwrap()["points"][1], expected);
        assert_eq!(measure(&session), port, "the dimension follows the updated connector in the same edit");
        assert_eq!(member_center(&session, last), port);
        let widened_wrap = wrap(&session);
        assert!(widened_wrap != before_wrap && !widened_wrap.is_empty());
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap()["points"][1], before);
        assert_eq!(measure(&session), before_measure);
        assert_eq!(member_center(&session, last), before_measure);
        assert_eq!(wrap(&session), before_wrap);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(measure(&session), port);
        assert_eq!(member_center(&session, last), port);
        assert_eq!(wrap(&session), widened_wrap);
    }

    #[test]
    fn shaper_art_follows_a_connector_while_its_symbol_is_being_edited() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let seed = session.execute("shape.rectangle", &json!({"x": 40, "y": 60, "width": 40, "height": 40})).unwrap()["id"].clone();
        session.execute("symbol.new", &json!({"name": "Port", "ids": [seed]})).unwrap();
        let symbol = session.execute("symbol.place", &json!({"name": "Port", "x": 290, "y": 300})).unwrap()["id"].clone();
        let shape = session.execute("shape.rectangle", &json!({"x": 150, "y": 140, "width": 100, "height": 120})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [shape], "color": "#54c97c"})).unwrap();
        let wire = session
            .execute("connector.create", &json!({"start": [100, 100], "end": {"object": symbol, "port": "right"}, "route": "elbow"}))
            .unwrap()["id"]
            .clone();
        let shaper =
            session.execute("shaper.scribble", &json!({"ids": [shape, wire], "points": [[165, 176], [183, 184], [169, 197]]})).unwrap()["id"]
                .as_u64()
                .unwrap();
        let check_fill_edge = |session: &Session, left: f64| {
            let doc = &session.doc().unwrap().doc;
            let children = doc.node(NodeId(shaper)).unwrap().children().unwrap();
            let mut fills =
                children.iter().filter(|node| node.name.as_deref().is_some_and(|name| name.starts_with(vectorcraft_doc::shaper::FILL_PREFIX)));
            let fill = fills.next().unwrap();
            assert!(fills.next().is_none());
            let bounds = fill.geometric_bounds().unwrap();
            assert!((bounds.min_x() - left).abs() < 1e-6 && (bounds.max_x() - 250.0).abs() < 1e-6, "{bounds:?}");
        };
        session.execute("symbol.edit", &json!({"id": symbol})).unwrap();
        check_fill_edge(&session, 205.0);
        let doc = &session.doc().unwrap().doc;
        let layer = doc.symbol_edit.as_ref().unwrap().layer;
        let art = doc.node(layer).unwrap().children().unwrap()[0].id;
        session.execute("object.scale", &json!({"ids": [art.0], "sx": 200, "sy": 100})).unwrap();
        check_fill_edge(&session, 215.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check_fill_edge(&session, 205.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check_fill_edge(&session, 215.0);
    }

    #[test]
    fn a_connector_follows_the_fill_rebuilt_after_editing_a_shaper_original() {
        let (mut session, group, original, fill) = shaper_original_move_case();
        let binding = json!({"object": fill, "port": "left"});
        let wire = session.execute("connector.create", &json!({"start": [250, 150], "end": binding})).unwrap()["id"].clone();
        let check = |session: &mut Session, expected_x: f64| {
            let doc = &session.doc().unwrap().doc;
            let port = Binding { object: fill, port: Port::Left }.resolve(doc, &doc.symbol_boxes()).unwrap().0;
            assert!((port.x - expected_x).abs() < 1e-6, "{port:?}");
            let connector = session.execute("connector.get", &json!({"id": wire})).unwrap();
            assert_eq!(connector["end"], binding);
            assert_eq!(connector["points"][1], json!([port.x, port.y]));
        };
        enter_shaper_construction(&mut session, group, original);
        check(&mut session, 0.0);
        session.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        check(&mut session, 10.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check(&mut session, 0.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check(&mut session, 10.0);
    }

    #[test]
    fn a_dimension_measures_the_fill_rebuilt_after_editing_a_shaper_original() {
        let (mut session, group, original, fill) = shaper_original_move_case();
        let dimension = NodeId(
            session
                .execute(
                    "dimension.create",
                    &json!({"source": {"kind": "extent", "node": fill}, "orientation": "horizontal", "options": {"units": "pt"}}),
                )
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let check = |session: &Session, expected_width: f64| {
            let doc = &session.doc().unwrap().doc;
            let width = doc.node(fill).unwrap().geometric_bounds().unwrap().width();
            assert!((width - expected_width).abs() < 1e-6, "fill width is {width}");
            let measured = doc.node(dimension).unwrap().extras().dimension.as_deref().unwrap();
            assert_eq!(measured.source.as_ref().unwrap().nodes(), vec![fill]);
            assert!((measured.length - width).abs() < 1e-6, "dimension measures {}; fill width is {width}", measured.length);
        };
        enter_shaper_construction(&mut session, group, original);
        check(&session, 150.0);
        session.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        check(&session, 140.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check(&session, 150.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check(&session, 140.0);
    }

    #[test]
    fn a_connector_follows_a_redrawn_dimension_line_in_the_same_edit() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let target = session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let dimension = NodeId(
            session
                .execute(
                    "dimension.create",
                    &json!({"source": {"kind": "extent", "node": target}, "orientation": "horizontal", "options": {"units": "pt"}}),
                )
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let doc = &session.doc().unwrap().doc;
        let binding = Binding { object: horizontal_dimension_line(doc, dimension), port: Port::Center };
        let initial = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        let wire = session.execute("connector.create", &json!({"start": [300, 280], "end": binding})).unwrap()["id"].clone();
        let check = |session: &mut Session, dx: f64| {
            let doc = &session.doc().unwrap().doc;
            let port = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
            assert!(port.distance(initial + Vec2::new(dx, 0.0)) < 1e-6, "{port:?}");
            let connector = session.execute("connector.get", &json!({"id": wire})).unwrap();
            assert_eq!(connector["end"], json!(binding));
            assert_eq!(connector["points"][1], json!([port.x, port.y]));
        };
        check(&mut session, 0.0);
        session.execute("object.move", &json!({"ids": [target], "dx": 25, "dy": 0})).unwrap();
        check(&mut session, 25.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check(&mut session, 0.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check(&mut session, 25.0);
    }

    /// A connector in a blend key is routed again after the dimension it follows is redrawn. The
    /// edit stores the match of its final path, whose other end the closed shape now folds from.
    #[test]
    fn a_blend_stores_the_match_of_a_key_rerouted_by_a_redrawn_dimension() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        check_rerouted_blend_key(session, |_| None);
    }

    /// The symbol being edited keeps the match too.
    #[test]
    fn an_edited_symbol_stores_the_match_of_a_rerouted_blend_key() {
        check_rerouted_blend_key(editing_symbol(), |doc| Some(doc.symbols.iter().find(|x| x.name == "Test").unwrap().art.clone()));
    }

    /// The opacity mask being edited keeps the match too.
    #[test]
    fn an_edited_opacity_mask_stores_the_match_of_a_rerouted_blend_key() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let object = session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 700, "height": 500})).unwrap()["id"].as_u64().unwrap();
        let mask = session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone();
        session.execute("select.set", &json!({"ids": [object, mask]})).unwrap();
        session.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        session.execute("transparency.editOpacityMask", &json!({})).unwrap();
        check_rerouted_blend_key(session, |doc| Some(doc.node(NodeId(object)).unwrap().extras().mask.as_ref().unwrap().art.clone()));
    }

    /// Blends a connector that follows a dimension, moves what the dimension measures, and checks
    /// the blend's stored match. `saved` returns the art that the layer being edited is kept as.
    fn check_rerouted_blend_key(mut session: Session, saved: impl Fn(&Document) -> Option<Arc<Node>>) {
        let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
        let target = id(session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap());
        let source = json!({"kind": "extent", "node": target});
        let dimension =
            id(session.execute("dimension.create", &json!({"source": source, "orientation": "horizontal", "options": {"units": "pt"}})).unwrap());
        let line = horizontal_dimension_line(&session.doc().unwrap().doc, dimension);
        let wire =
            id(session.execute("connector.create", &json!({"start": [300, 280], "end": Binding { object: line, port: Port::Center }})).unwrap());
        // A diamond that starts at its right corner.
        let diamond = id(session.execute("path.create", &json!({"d": "M440 400 L400 440 L360 400 L400 360 Z"})).unwrap());
        let mut grouped = |child: NodeId| {
            session.execute("select.set", &json!({"ids": [child]})).unwrap();
            id(session.execute("object.group", &json!({})).unwrap())
        };
        let keys = [grouped(wire), grouped(diamond)];
        let blend = id(session.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap());
        let stored = |session: &Session| {
            let doc = &session.doc().unwrap().doc;
            let vectorcraft_doc::NodeKind::Blend { children, spec } = &doc.node(blend).unwrap().kind else { panic!("expected a blend") };
            let drawn = vectorcraft_doc::blend::blend_matches(children, spec);
            assert_eq!(spec.matches, drawn, "the stored match describes the final keys");
            if let Some(art) = saved(doc) {
                let mut kept = None;
                art.walk(&mut |n| {
                    if let vectorcraft_doc::NodeKind::Blend { spec, .. } = &n.kind {
                        kept = Some(spec.matches.iter().map(|pair| pair.contours.clone()).collect::<Vec<_>>());
                    }
                });
                assert_eq!(kept, Some(drawn.iter().map(|pair| pair.contours.clone()).collect()), "the saved art keeps the match");
            }
            drawn[0].contours[0].fold
        };
        let first = stored(&session);
        assert!(first.is_some(), "the open connector folds to pair with the diamond");
        session.execute("object.move", &json!({"ids": [target], "dx": 400, "dy": 0})).unwrap();
        let moved = stored(&session);
        assert_ne!(moved, first, "the connector now folds from its other end");
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(stored(&session), first);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(stored(&session), moved);
    }

    #[test]
    fn redrawing_an_unrelated_dimension_does_not_rescan_connectors() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let measured = session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let dimension = NodeId(
            session
                .execute(
                    "dimension.create",
                    &json!({"source": {"kind": "extent", "node": measured}, "orientation": "horizontal", "options": {"units": "pt"}}),
                )
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let line = horizontal_dimension_line(&session.doc().unwrap().doc, dimension);
        let extent = |session: &Session| session.doc().unwrap().doc.node(line).unwrap().geometric_bounds().unwrap();
        let first = extent(&session);
        let no_connector = ROUTE_DISCOVERY_PASSES.get();
        session.execute("object.move", &json!({"ids": [measured], "dx": 10, "dy": 0})).unwrap();
        assert_eq!(ROUTE_DISCOVERY_PASSES.get() - no_connector, 0);
        assert!((extent(&session).min_x() - first.min_x() - 10.0).abs() < 1e-6);

        let other = session.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 40, "height": 40})).unwrap()["id"].clone();
        let connector =
            session.execute("connector.create", &json!({"start": [400, 280], "end": {"object": other, "port": "right"}})).unwrap()["id"].clone();
        let original = session.execute("connector.get", &json!({"id": connector})).unwrap();
        let before_edit = ROUTE_DISCOVERY_PASSES.get();
        session.execute("object.move", &json!({"ids": [measured], "dx": 15, "dy": 0})).unwrap();
        assert_eq!(ROUTE_DISCOVERY_PASSES.get() - before_edit, 1);
        assert!((extent(&session).min_x() - first.min_x() - 25.0).abs() < 1e-6);
        assert_eq!(session.execute("connector.get", &json!({"id": connector})).unwrap(), original);
    }

    #[test]
    fn a_connector_in_a_dimension_feedback_cycle_keeps_its_endpoints_and_binding() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let wire = NodeId(session.execute("connector.create", &json!({"start": [100, 100], "end": [260, 100]})).unwrap()["id"].as_u64().unwrap());
        let dimension = NodeId(
            session
                .execute(
                    "dimension.create",
                    &json!({"source": {"kind": "extent", "node": wire}, "orientation": "horizontal", "options": {"units": "pt"}}),
                )
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let doc = &session.doc().unwrap().doc;
        let binding = Binding { object: horizontal_dimension_line(doc, dimension), port: Port::Center };
        let port = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        assert!(port.distance(Point::new(260.0, 100.0)) > 1.0);
        session
            .edit("Bind connector", |doc, _| {
                doc.node_mut(wire).unwrap().extras_mut().connector.as_mut().unwrap().end = Some(binding);
                Ok(())
            })
            .unwrap();
        session.execute("shape.rectangle", &json!({"x": 410, "y": 100, "width": 10, "height": 20})).unwrap();
        let connector = session.execute("connector.get", &json!({"id": wire})).unwrap();
        assert_eq!(connector["end"], json!(binding));
        assert_eq!(connector["points"], json!([[100.0, 100.0], [260.0, 100.0]]));
    }

    fn horizontal_dimension_line(doc: &Document, dimension: NodeId) -> NodeId {
        doc.node(dimension)
            .unwrap()
            .children()
            .unwrap()
            .iter()
            .find(|node| node.path_data().is_some() && node.geometric_bounds().is_some_and(|bounds| bounds.width() > 40.0))
            .unwrap()
            .id
    }

    #[test]
    fn a_connector_follows_two_successive_shaper_rebuilds_in_one_edit() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let target = session.execute("shape.rectangle", &json!({"x": 270, "y": 280, "width": 40, "height": 40})).unwrap()["id"].clone();
        let first = session.execute("shape.rectangle", &json!({"x": 150, "y": 140, "width": 100, "height": 120})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [first], "color": "#54c97c"})).unwrap();
        let incoming = session
            .execute("connector.create", &json!({"start": [100, 100], "end": {"object": target, "port": "right"}, "route": "elbow"}))
            .unwrap()["id"]
            .clone();
        let first_group = NodeId(
            session.execute("shaper.scribble", &json!({"ids": [first, incoming], "points": [[165, 176], [183, 184], [169, 197]]})).unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let first_fill = only_shaper_fill(&session, first_group);
        let second = session.execute("shape.rectangle", &json!({"x": 110, "y": 130, "width": 100, "height": 50})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [second], "color": "#8b72e4"})).unwrap();
        let middle = session
            .execute("connector.create", &json!({"start": [100, 100], "end": {"object": first_fill, "port": "left"}, "route": "elbow"}))
            .unwrap()["id"]
            .clone();
        let second_group = NodeId(
            session.execute("shaper.scribble", &json!({"ids": [second, middle], "points": [[125, 145], [128, 155], [124, 165]]})).unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let second_fill = only_shaper_fill(&session, second_group);
        let binding = Binding { object: second_fill, port: Port::Left };
        let outgoing = session.execute("connector.create", &json!({"start": [400, 350], "end": binding})).unwrap()["id"].clone();
        let check = |session: &mut Session, expected_x: f64| {
            let doc = &session.doc().unwrap().doc;
            let port = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
            assert!((port.x - expected_x).abs() < 1e-6, "{port:?}");
            let connector = session.execute("connector.get", &json!({"id": outgoing})).unwrap();
            assert_eq!(connector["end"], json!(binding));
            assert_eq!(connector["points"][1], json!([port.x, port.y]));
        };
        check(&mut session, 152.5);
        let before_edit = ROUTE_DISCOVERY_PASSES.get();
        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        assert_eq!(ROUTE_DISCOVERY_PASSES.get() - before_edit, 3);
        check(&mut session, 157.5);
        session.execute("edit.undo", &json!({})).unwrap();
        check(&mut session, 152.5);
        session.execute("edit.redo", &json!({})).unwrap();
        check(&mut session, 157.5);
    }

    fn shaper_original_move_case() -> (Session, NodeId, NodeId, NodeId) {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
        let left = session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [left], "color": "#ff0000"})).unwrap();
        let right = session.execute("shape.rectangle", &json!({"x": 50, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [right], "color": "#0000ff"})).unwrap();
        let group = NodeId(
            session
                .execute("shaper.scribble", &json!({"ids": [left, right], "points": [[25, 20], [75, 35], [30, 50], [125, 65], [75, 80], [125, 85]]}))
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let fill = only_shaper_fill(&session, group);
        (session, group, NodeId(left.as_u64().unwrap()), fill)
    }

    fn enter_shaper_construction(session: &mut Session, group: NodeId, original: NodeId) {
        use crate::ViewInfo;
        use vectorcraft_tools::{PointerEvent, PointerKind};

        session.execute("select.set", &json!({"ids": [group]})).unwrap();
        let view = ViewInfo { smart_guides: false, ..Default::default() };
        session.select_tool("shaper", view).unwrap();
        session.pointer(&PointerEvent::new(PointerKind::DoubleClick, 25.0, 50.0), view).unwrap();
        session.select_tool("selection", view).unwrap();
        assert_eq!(session.doc().unwrap().selection.objects, vec![original]);
    }

    /// These fixtures have one generated fill, and its identity survives a source edit.
    fn only_shaper_fill(session: &Session, group: NodeId) -> NodeId {
        let doc = &session.doc().unwrap().doc;
        let mut fills = doc
            .node(group)
            .unwrap()
            .children()
            .unwrap()
            .iter()
            .filter(|node| node.name.as_deref().is_some_and(|name| name.starts_with(vectorcraft_doc::shaper::FILL_PREFIX)));
        let fill = fills.next().unwrap().id;
        assert!(fills.next().is_none());
        fill
    }

    #[test]
    fn connector_stays_bound_to_a_flattened_live_line() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].clone();
        let start = json!({"object": line, "port": "right"});
        let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [2, 0, 0, 0, 0, 40]})).unwrap();
        let info = s.execute("connector.get", &connector).unwrap();
        assert_eq!(info["start"], start);
        assert_eq!(info["points"][0], json!([280.0, 40.0]));
    }

    #[test]
    fn edited_flattened_line_keeps_its_port_endpoint_through_shear() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].clone();
        let start = json!({"object": line, "port": "right"});
        let wire = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [1, 0, 0, 0, 0, 20]})).unwrap();
        s.execute("select.anchors", &json!({"id": line, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 40})).unwrap();
        assert_eq!(s.execute("connector.get", &wire).unwrap()["points"][0], json!([140.0, 60.0]));
        s.execute("object.transform", &json!({"ids": [line], "matrix": [1, 0, -2, 1, 100, 0]})).unwrap();
        assert_eq!(s.execute("connector.get", &wire).unwrap()["points"][0], json!([120.0, 60.0]));
        s.execute("path.reverse", &json!({"ids": [line]})).unwrap();
        let info = s.execute("connector.get", &wire).unwrap();
        assert_eq!(info["start"], start);
        assert_eq!(info["points"][0], json!([120.0, 60.0]));
    }

    #[test]
    fn subdividing_a_flattened_line_keeps_its_binding() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].clone();
        let end = json!({"object": line, "port": "right"});
        let wire = s.execute("connector.create", &json!({"start": [350, 350], "end": end})).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [1, 2, 0, 0, 0, 0]})).unwrap();
        let before = s.execute("connector.get", &wire).unwrap();
        for segment in [0, 1] {
            s.execute("path.insertAnchor", &json!({"id": line, "segment": segment, "t": 0.37})).unwrap();
            assert_eq!(s.execute("connector.get", &wire).unwrap(), before);
        }
        s.execute("path.reverse", &json!({"ids": [line]})).unwrap();
        assert_eq!(s.execute("connector.get", &wire).unwrap(), before);
        s.execute("select.anchors", &json!({"id": line, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("path.moveAnchors", &json!({"dx": 1, "dy": 0})).unwrap();
        assert!(s.execute("connector.get", &wire).unwrap()["end"].is_null());
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.execute("connector.get", &wire).unwrap(), before);
        s.execute("select.anchors", &json!({"id": line, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("path.moveAnchors", &json!({"dx": 100, "dy": 200})).unwrap();
        assert!(s.execute("connector.get", &wire).unwrap()["end"].is_null());
    }

    #[test]
    fn singular_shear_preserves_the_port_position() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 40})).unwrap()["id"].as_u64().map(NodeId).unwrap();
        let start = json!({"object": line, "port": "top"});
        let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
        let before = s.execute("connector.get", &connector).unwrap();
        let x = before["points"][0][0].as_f64().unwrap();
        let y = before["points"][0][1].as_f64().unwrap();

        s.execute("object.transform", &json!({"ids": [line], "matrix": [1, 0, 1, 0, 0, 0]})).unwrap();
        let after = s.execute("connector.get", &connector).unwrap();
        assert_eq!(after["start"], start);
        assert_eq!(after["points"][0], json!([x + y, 0.0]));

        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        s.execute("object.expandShape", &json!({})).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [0, 1, -1, 0, 160, 0]})).unwrap();
        let after = s.execute("connector.get", &connector).unwrap();
        assert_eq!(after["start"], start);
        assert_eq!(after["points"][0], json!([160.0, x + y]));

        let saved = serde_json::to_value(&s.doc().unwrap().doc).unwrap();
        let loaded: Document = serde_json::from_value(saved).unwrap();
        let top = Binding { object: line, port: Port::Top };
        assert_eq!(top.resolve(&loaded, &loaded.symbol_boxes()), Some((Point::new(160.0, x + y), Vec2::new(0.0, -1.0))));

        s.execute("select.anchors", &json!({"id": line, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 60})).unwrap();
        let resized = s.execute("connector.get", &connector).unwrap();
        assert_eq!(resized["start"], start);
        assert_eq!(resized["points"][0], json!([160.0, 120.0 + 2.0 * (x + y - 120.0)]));
    }

    #[test]
    fn rebuilt_live_line_has_usable_ports_after_collapse() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].as_u64().map(NodeId).unwrap();
        s.execute("object.transform", &json!({"ids": [line], "matrix": [0, 0, 0, 0, 100, 20]})).unwrap();
        s.execute("object.setLiveShape", &json!({"ids": [line], "lineLength": 40})).unwrap();

        let start = json!({"object": line, "port": "right"});
        let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
        let info = s.execute("connector.get", &connector).unwrap();
        assert_eq!(info["points"][0], json!([140.0, 20.0]));
        let doc = &s.doc().unwrap().doc;
        let top = Binding { object: line, port: Port::Top };
        assert_eq!(top.resolve(doc, &doc.symbol_boxes()), Some((Point::new(120.0, 20.0), Vec2::new(0.0, -1.0))));
    }

    #[test]
    fn flattening_keeps_the_reflected_line_port() {
        for (end, port, reflection, flatten) in
            [((140, 20), "right", [-1, 0, 0, 1, 240, 0], [1, 0, 0, 0, 0, 20]), ((100, 60), "bottom", [1, 0, 0, -1, 0, 80], [0, 0, 0, 1, 100, 0])]
        {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": end.0, "y2": end.1})).unwrap()["id"].clone();
            let start = json!({"object": line, "port": port});
            let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
            s.execute("object.transform", &json!({"ids": [line], "matrix": reflection})).unwrap();
            let reflected = s.execute("connector.get", &connector).unwrap();
            assert_eq!(reflected["points"][0], json!([100.0, 20.0]));

            s.execute("object.transform", &json!({"ids": [line], "matrix": flatten})).unwrap();
            let flattened = s.execute("connector.get", &connector).unwrap();
            assert_eq!(flattened["start"], start);
            assert_eq!(flattened["points"][0], reflected["points"][0], "{port} port");
        }
    }

    #[test]
    fn expanding_a_flattened_line_keeps_its_connector_bound() {
        for (command, options) in [("object.expand", json!({"object": true, "stroke": false, "fill": false})), ("object.expandShape", json!({}))] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let line = s.execute("shape.line", &json!({"x1": 100, "y1": 20, "x2": 140, "y2": 20})).unwrap()["id"].as_u64().map(NodeId).unwrap();
            let start = json!({"object": line, "port": "right"});
            let connector = s.execute("connector.create", &json!({"start": start, "end": [350, 350]})).unwrap();
            s.execute("object.transform", &json!({"ids": [line], "matrix": [2, 0, 0, 0, 0, 40]})).unwrap();
            let before = s.doc().unwrap().doc.node(line).unwrap().path_data().unwrap().clone();

            s.execute("select.set", &json!({"ids": [line]})).unwrap();
            s.execute(command, &options).unwrap();
            let expanded = s.doc().unwrap().doc.node(line).unwrap();
            assert!(expanded.live_shape().is_none());
            assert_eq!(expanded.path_data(), Some(&before));
            let info = s.execute("connector.get", &connector).unwrap();
            assert_eq!(info["start"], start, "{command}");
            assert_eq!(info["points"][0], json!([280.0, 40.0]));

            s.execute("object.transform", &json!({"ids": [line], "matrix": [0, 1, -1, 0, 160, 0]})).unwrap();
            let moved = s.execute("connector.get", &connector).unwrap();
            assert_eq!(moved["start"], start);
            assert_eq!(moved["points"][0], json!([120.0, 280.0]));
        }
    }

    #[test]
    fn command_binds_only_visible_shaper_art() {
        let (mut s, group, original, fill) = shaper_original_move_case();
        let to = |id| json!({"start": [350, 350], "end": {"object": id, "port": "center"}});
        assert!(s.execute("connector.create", &to(original)).is_err());
        assert!(s.execute("connector.create", &to(fill)).is_ok());
        enter_shaper_construction(&mut s, group, original);
        assert!(s.execute("connector.create", &to(fill)).is_err());
        assert!(s.execute("connector.create", &to(original)).is_ok());
        s.execute("object.exitIsolation", &json!({})).unwrap();
        assert!(s.execute("connector.create", &to(original)).is_err());
    }

    #[test]
    fn command_binds_an_individually_isolated_shaper_original() {
        let (mut s, _, original, _) = shaper_original_move_case();
        let other = {
            let doc = &s.doc().unwrap().doc;
            let originals = doc.node(doc.parent_of(original).unwrap()).unwrap();
            originals.children().unwrap().iter().find(|node| node.id != original).unwrap().id
        };
        let to = |id| json!({"start": [350, 350], "end": {"object": id, "port": "center"}});
        s.execute("object.isolate", &json!({"id": original})).unwrap();
        assert_eq!(s.doc().unwrap().isolation, Some(original));
        assert!(s.execute("connector.create", &to(other)).is_err());
        let connector = s.execute("connector.create", &to(original)).unwrap();
        assert_eq!(s.execute("connector.get", &connector).unwrap()["end"], to(original)["end"]);
        s.execute("object.exitIsolation", &json!({})).unwrap();
        assert!(s.execute("connector.create", &to(original)).is_err());
    }

    #[test]
    fn a_connector_in_a_shaper_feedback_cycle_keeps_its_endpoints_and_binding() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let shape = session.execute("shape.rectangle", &json!({"x": 150, "y": 140, "width": 100, "height": 120})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [shape], "color": "#54c97c"})).unwrap();
        let wire = NodeId(
            session.execute("connector.create", &json!({"start": [100, 100], "end": [310, 300], "route": "elbow"})).unwrap()["id"].as_u64().unwrap(),
        );
        let group = NodeId(
            session.execute("shaper.scribble", &json!({"ids": [shape, wire], "points": [[165, 176], [183, 184], [169, 197]]})).unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        let fill = only_shaper_fill(&session, group);
        let binding = Binding { object: fill, port: Port::Left };
        let doc = &session.doc().unwrap().doc;
        let port = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        let original = ends(doc.node(wire).unwrap().path_data().unwrap()).unwrap();
        assert!(original[1].distance(port) > 1.0);

        session
            .edit("Bind connector", |doc, _| {
                doc.node_mut(wire).unwrap().extras_mut().connector.as_mut().unwrap().end = Some(binding);
                Ok(())
            })
            .unwrap();
        for x in [410, 450] {
            session.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 10, "height": 20})).unwrap();
            let connector = session.execute("connector.get", &json!({"id": wire})).unwrap();
            assert_eq!(connector["end"], json!(binding));
            assert_eq!(connector["points"], json!(original.map(|point| [point.x, point.y])));
        }
    }

    #[test]
    fn an_ordinary_connector_move_updates_the_dimension_of_a_rebuilt_shaper_fill() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let target = session.execute("shape.rectangle", &json!({"x": 270, "y": 280, "width": 40, "height": 40})).unwrap()["id"].clone();
        let shape = session.execute("shape.rectangle", &json!({"x": 150, "y": 140, "width": 100, "height": 120})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [shape], "color": "#54c97c"})).unwrap();
        let wire = session
            .execute("connector.create", &json!({"start": [100, 100], "end": {"object": target, "port": "right"}, "route": "elbow"}))
            .unwrap()["id"]
            .clone();
        let shaper =
            session.execute("shaper.scribble", &json!({"ids": [shape, wire], "points": [[165, 176], [183, 184], [169, 197]]})).unwrap()["id"]
                .as_u64()
                .unwrap();
        let fill = only_shaper_fill(&session, NodeId(shaper));
        let binding = json!({"object": fill, "port": "left"});
        let outgoing = session.execute("connector.create", &json!({"start": [350, 130], "end": binding})).unwrap()["id"].clone();
        let dimension = session
            .execute(
                "dimension.create",
                &json!({"source": {"kind": "extent", "node": fill}, "orientation": "horizontal", "options": {"units": "pt"}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let check_fill_and_measurement = |session: &mut Session, expected_left: f64| {
            let doc = &session.doc().unwrap().doc;
            let bounds = doc.node(fill).unwrap().geometric_bounds().unwrap();
            assert!((bounds.min_x() - expected_left).abs() < 1e-6 && (bounds.max_x() - 250.0).abs() < 1e-6, "{bounds:?}");
            let d = doc.node(NodeId(dimension)).unwrap().extras().dimension.as_deref().unwrap();
            assert_eq!(d.source.as_ref().unwrap().nodes(), vec![fill]);
            assert!((d.length - bounds.width()).abs() < 1e-6, "dimension measures {}; fill width is {}", d.length, bounds.width());
            let port = Binding { object: fill, port: Port::Left }.resolve(doc, &doc.symbol_boxes()).unwrap().0;
            let connector = session.execute("connector.get", &json!({"id": outgoing})).unwrap();
            assert_eq!(connector["end"], binding);
            assert_eq!(connector["points"][1], json!([port.x, port.y]));
        };
        check_fill_and_measurement(&mut session, 205.0);
        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        check_fill_and_measurement(&mut session, 215.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check_fill_and_measurement(&mut session, 205.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check_fill_and_measurement(&mut session, 215.0);
    }
    #[test]
    fn review_compound_port_waits_for_connector_children() {
        let mut session = Session::new();
        let (left, _) = two_boxes(&mut session);
        let wire = session.execute("connector.create", &json!({"start": [200, 180], "end": {"object": left, "port": "right"}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let compound = session
            .edit("Compound fixture", |doc, _| {
                let child = doc.remove(NodeId(wire))?;
                let id = doc.alloc_id();
                doc.insert(
                    Some(doc.layers[0].id),
                    0,
                    Node::new(id, vectorcraft_doc::NodeKind::Compound { children: vec![child], rule: craft_geom::FillRule::NonZero }),
                )?;
                Ok(id)
            })
            .unwrap();
        let binding = Binding { object: compound, port: Port::Left };
        let outer = session.execute("connector.create", &json!({"start": [400, 300], "end": binding})).unwrap()["id"].clone();
        session.execute("object.move", &json!({"ids": [left], "dx": -50, "dy": 0})).unwrap();
        let doc = &session.doc().unwrap().doc;
        let port = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        assert_eq!(session.execute("connector.get", &json!({"id": outer})).unwrap()["points"][1], json!([port.x, port.y]));
    }

    fn editing_symbol() -> Session {
        let mut s = Session::new();
        let (left, _) = two_boxes(&mut s);
        s.execute("symbol.new", &json!({"name": "Test", "ids": [left]})).unwrap();
        s.execute("symbol.edit", &json!({"name": "Test"})).unwrap();
        s
    }

    #[test]
    fn review_symbol_reentry_remaps_internal_connector_bindings() {
        let mut s = editing_symbol();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let wire =
            s.execute("connector.create", &json!({"start": [300, 280], "end": {"object": target, "port": "right"}})).unwrap()["id"].as_u64().unwrap();
        let external = s.doc().unwrap().doc.layers[0]
            .children()
            .unwrap()
            .iter()
            .find(|node| matches!(node.kind, vectorcraft_doc::NodeKind::Path { .. }))
            .unwrap()
            .id;
        s.edit("External binding fixture", |doc, _| {
            doc.node_mut(NodeId(wire)).unwrap().extras_mut().connector.as_mut().unwrap().start =
                Some(Binding { object: external, port: Port::Right });
            Ok(())
        })
        .unwrap();
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        // A file reopened with connectors only in stored symbol art has no live routes yet.
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).connectors = false;
        s.execute("symbol.edit", &json!({"name": "Test"})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let layer = doc.symbol_edit.as_ref().unwrap().layer;
        let mut found = None;
        doc.node(layer).unwrap().walk(&mut |n| {
            if let Some(c) = n.extras().connector {
                assert!(c.start.is_none(), "targets outside the copied artwork are detached");
                found = Some((n.id, c.end.unwrap()));
            }
        });
        let (wire, binding) = found.expect("reentry keeps the connector");
        let old = binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        s.execute("object.move", &json!({"ids": [binding.object], "dx": 25, "dy": 0})).unwrap();
        assert_eq!(s.execute("connector.get", &json!({"id": wire})).unwrap()["points"][1], json!([old.x + 25.0, old.y]));
    }

    #[test]
    fn review_symbol_stores_final_dimension_connector_route() {
        let mut s = editing_symbol();
        let target = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 40})).unwrap()["id"].clone();
        let dimension = s
            .execute(
                "dimension.create",
                &json!({"source": {"kind": "extent", "node": target}, "orientation": "horizontal", "options": {"units": "pt"}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let line = horizontal_dimension_line(&s.doc().unwrap().doc, NodeId(dimension));
        let wire =
            s.execute("connector.create", &json!({"start": [140, 800], "end": {"object": line, "port": "center"}, "route": "curved"})).unwrap()["id"]
                .as_u64()
                .unwrap();
        // Keep an outside instance and its connector off the symbol editing layer.
        let (outer, outside_binding) = s
            .edit("Outside symbol connector fixture", |doc, _| {
                let layer = doc.layers[0].id;
                let instance = doc.alloc_id();
                doc.insert(
                    Some(layer),
                    usize::MAX,
                    Node::new(
                        instance,
                        vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Test".into(), xf: craft_geom::Affine::translate((300.0, 100.0)) },
                    ),
                )?;
                let binding = Binding { object: instance, port: Port::Left };
                let (end, direction) = binding.resolve(doc, &doc.symbol_boxes()).unwrap();
                let outer = doc.alloc_id();
                let mut node =
                    Node::path(outer, Route::Straight.path(Point::new(450.0, 80.0), end, Vec2::ZERO, direction), Appearance::default_art());
                node.extras_mut().connector =
                    Some(Connector { route: Route::Straight, start: None, end: Some(binding), keep_copied_route: false, radius: None });
                doc.insert(Some(layer), usize::MAX, node)?;
                Ok((outer, binding))
            })
            .unwrap();
        s.execute("object.move", &json!({"ids": [target], "dx": 25, "dy": 0})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let live = doc.node(NodeId(wire)).unwrap().path_data().unwrap();
        let mut stored = None;
        doc.symbols.iter().find(|s| s.name == "Test").unwrap().art.walk(&mut |n| {
            if n.id == NodeId(wire) {
                stored = Some(n.path_data().unwrap().clone());
            }
        });
        let expected = live.transformed(doc.symbol_edit.as_ref().unwrap().xf.inverse());
        assert_eq!(stored.as_ref(), Some(&expected));
        let port = outside_binding.resolve(doc, &doc.symbol_boxes()).unwrap().0;
        assert_eq!(s.execute("connector.get", &json!({"id": outer})).unwrap()["points"][1], json!([port.x, port.y]));
    }

    #[test]
    fn compound_connector_cycle_keeps_geometry_and_links_stable() {
        let mut session = Session::new();
        two_boxes(&mut session);
        let wire = session.execute("connector.create", &json!({"start": [200, 180], "end": [300, 180]})).unwrap()["id"].as_u64().unwrap();
        let original_points = session.execute("connector.get", &json!({"id": wire})).unwrap()["points"].clone();
        session
            .edit("Compound cycle fixture", |doc, _| {
                let mut child = doc.remove(NodeId(wire))?;
                let compound = doc.alloc_id();
                Arc::make_mut(&mut child).extras_mut().connector.as_mut().unwrap().end = Some(Binding { object: compound, port: Port::Left });
                doc.insert(
                    Some(doc.layers[0].id),
                    0,
                    Node::new(compound, vectorcraft_doc::NodeKind::Compound { children: vec![child], rule: craft_geom::FillRule::NonZero }),
                )?;
                Ok(())
            })
            .unwrap();
        let before = session.execute("connector.get", &json!({"id": wire})).unwrap();
        assert_eq!(before["points"], original_points, "a cycle retains its explicit endpoints");
        for _ in 0..2 {
            session.execute("shape.rectangle", &json!({"x": 400, "y": 300, "width": 10, "height": 10})).unwrap();
            assert_eq!(session.execute("connector.get", &json!({"id": wire})).unwrap(), before);
        }
    }
}
