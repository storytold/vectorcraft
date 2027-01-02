use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::connector::{
    Attachment, Before, Binding, Connector, Label, MAX_WAYPOINTS, MovedRoutes, PLACED_ROUNDING, Route, Space, Targets, attach, elbow_through, ends,
    same_path, waypoints_around, waypoints_reattached,
};
use vectorcraft_doc::dependencies::dependency_order;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::dimension::DimensionSource;
use vectorcraft_doc::objects_on_path::{guide_of, place_along};
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::{Appearance, Arrowhead, ChangedMasks, Document, Node, NodeId, Selection, SymbolBoxes, VariantLookup};

use super::gradient::{item_paint_bounds, new_art_paint_on};
use super::newart::lies_as;
use super::repeater::{WrappedMasks, refresh_stored_inline_wrap};
use super::textwrap::WrapRefreshBudget;
use super::{CommandSpec, Result, Session, bad, cmd, given, has_doc, switch_or};

const CREATE: &str = "connector.create";
const SET: &str = "connector.set";
const LABEL: &str = "connector.label";

#[cfg(test)]
thread_local! {
    static ROUTE_DISCOVERY_PASSES: Cell<usize> = const { Cell::new(0) };
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "connector.create",
            "Smart Connector",
            ["Object"],
            None,
            "{start: [x, y] | {object, port}, end: [x, y] | {object, port}, route?: straight|curved|elbow|rounded = straight, arrow?: bool = false, like?: connector (the new connector takes that connector's appearance and corner radius, and its route and end arrowhead where `route` and `arrow` are not given; `arrow: true` keeps the shape of its end arrowhead), largeArrow?: bool = false (the arrowheads are drawn at 200% with their tips on the connector's ends, in place of the stroke's own scale and alignment), around?: bool = false (an elbow or rounded route that would cross a shape gets waypoints that take it around the shapes; they are found once and kept as waypoints when the objects move), select?: bool = true (false keeps the prior selection)} draws a connector between free points or ports (top, right, bottom, left, center, auto, or {outline: {segment, t}}) on editable shapes and symbols. The path follows the bound objects until an endpoint is moved directly or its object is removed. An outline port is the place t (0 to 1) along a segment of the object's path, counting the segments of every subpath in order, and the connector leaves squarely from the outline there. An auto port attaches to the whole object and uses the side facing the other end, changing side as the objects move. A rounded route is an elbow route with rounded corners → {id}",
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
            "{id} reports a connector's route, endpoints and attached ports → {id, route, radius, start, end, points, waypoints, handles (the middle of each piece of the route between ends and waypoints; a waypoint added for handle i goes at index i), label (the id of the text object that labels it, or null)}",
            has_doc,
            get
        ),
    ]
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

/// The waypoints that draw the elbow of connector `node` when it runs the other way: its corners now, in their
/// order now. An elbow's route through its waypoints depends on the end it starts from, so the waypoints it has
/// would draw another line from the other end. `None` for another route, for an elbow without waypoints, and
/// for one that runs straight through its waypoints.
pub(super) fn corners_to_keep(doc: &Document, boxes: &SymbolBoxes, node: &Node) -> Option<Vec<Point>> {
    let connector = node.extras().connector.filter(|connector| matches!(connector.route, Route::Elbow | Route::Rounded))?;
    let waypoints = &node.extras().connector_waypoints;
    if waypoints.is_empty() {
        return None;
    }
    let points = node.path_data().and_then(ends)?;
    let [from, to] = route_ends(doc, boxes, [(connector.start, points[0]), (connector.end, points[1])], true);
    let corners = elbow_through(from, to, waypoints);
    let inner = corners.get(1..corners.len().checked_sub(1)?)?;
    // A route that runs straight through its waypoints has no corner to keep: the waypoints stay, in the other order.
    (!inner.is_empty() && inner.len() <= MAX_WAYPOINTS).then(|| inner.to_vec())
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
            let found = node.and_then(|node| Some((node.extras().connector?, Appearance::clone(&node.appearance), node.geometric_bounds())));
            Some(found.ok_or_else(|| bad(CREATE, "`like` must be the id of a smart connector"))?)
        }
    };
    let route = route_param(p, CREATE)?.or(like.as_ref().map(|(connector, ..)| connector.route)).unwrap_or(Route::Straight);
    let radius = like.as_ref().and_then(|(connector, ..)| connector.radius);
    // Where the followed connector is: a gradient placed on it lies at the same place on the new one.
    let like_bounds = like.as_ref().and_then(|(.., bounds)| *bounds);
    let parent = st.target_parent_for_path()?;
    let arrow = match given(p, "arrow") {
        None => None,
        Some(_) => Some(switch_or(p, "arrow", false, CREATE)?),
    };
    let follows = like.is_some();
    let mut look = match like {
        Some((_, appearance, _)) => super::newart::NewArt::plain(appearance),
        None => {
            let stroke = if s.paint.stroke.is_none() { Paint::solid(Color::BLACK) } else { s.paint.stroke.clone() };
            let mut look = super::newart::NewArt::plain_stroke(&s.paint, stroke, s.paint.stroke_width.max(1.0));
            // The dashes, caps and the rest of the stroke set with nothing selected are the new connector's too.
            if let Some(stroke) = look.appearance.stroke_mut() {
                let mut set = s.new_art_stroke();
                // A stroke that was hidden on the art it came from is shown: the connector has nothing else to draw.
                (set.paint, set.width, set.visible) = (stroke.paint.clone(), stroke.width, true);
                *stroke = set;
            }
            look
        }
    };
    // The way around shapes is looked for once, here: after this the connector keeps the waypoints it was given.
    let waypoints = if switch_or(p, "around", false, CREATE)? {
        waypoints_around(&st.doc, &st.doc.symbol_boxes(), route, from, to, [start.map(|b| b.object), end.map(|b| b.object)])
    } else {
        Vec::new()
    };
    // A corner as wide as the followed connector's can cut through the shape the way around it just clears.
    let ends = [(from, start.map(|b| b.object)), (to, end.map(|b| b.object))];
    let radius = vectorcraft_doc::connector::radius_around(&st.doc, &st.doc.symbol_boxes(), route, ends, &waypoints, radius);
    if let Some(stroke) = look.appearance.stroke_mut() {
        if switch_or(p, "largeArrow", false, CREATE)? {
            // An arrowhead's tip is on the connector's end, so that it touches the shape the end is attached to.
            stroke.arrow_align = vectorcraft_doc::appearance::ArrowAlign::Tip;
            // Twice the size a 1 pt line's arrowhead has, so that the direction reads on a diagram.
            stroke.arrow_scale = (200.0, 200.0);
        }
        // A copied end arrowhead stays as it is unless `arrow` says otherwise, and `arrow` keeps its shape.
        match arrow {
            Some(false) => stroke.end_arrow = None,
            // A connector that follows no other has no end arrowhead unless `arrow` is true.
            None if !follows => stroke.end_arrow = None,
            None => {}
            Some(true) if stroke.end_arrow.is_some() => {}
            Some(true) => stroke.end_arrow = Some(Arrowhead::Triangle),
        }
    }
    let id = s.edit("Smart Connector", |doc, selection| {
        let id = doc.alloc_id();
        let mut node = Node::path(id, route.path_through(from, to, &waypoints, radius), Appearance::default());
        look.place(&mut node);
        if let (Some(from), Some(to)) = (like_bounds, node.geometric_bounds()) {
            node.appearance.rebase_gradients(from, to);
        }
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
            let step = crate::cmd::object::nudge_step(s.keyboard_increment(), switch_or(n, "big", false, SET)?, switch_or(n, "fine", false, SET)?);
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
    // Worked out first, so that a call that changes nothing records no undo step.
    let changes = {
        let doc = &s.doc()?.doc;
        let mut changes = Vec::new();
        {
            let boxes = doc.symbol_boxes();
            for id in ids {
                let node = doc.node(id).ok_or_else(|| bad(SET, "Unknown connector"))?;
                let mut connector = node.extras().connector.ok_or_else(|| bad(SET, "The object is not a smart connector"))?;
                let mut points = node.path_data().and_then(ends).ok_or_else(|| bad(SET, "The connector has no endpoints"))?;
                // An elbow that was turned with both ends free is read from the line it is drawn with: the route from
                // its ends would lay the legs out again.
                let drawn_turned = node.path_data().and_then(|drawn| connector.turned_corners(drawn, &node.extras().connector_waypoints));
                // The corners the route has before an end moves, for the ones beside a moved end to be found again:
                // the ones it is drawn with, as the handles show them.
                let was = drawn_turned.clone().unwrap_or_else(|| {
                    let [from, to] = route_ends(doc, &boxes, [(connector.start, points[0]), (connector.end, points[1])], true);
                    elbow_through(from, to, &node.extras().connector_waypoints)
                });
                let given = waypoints.is_some() || nudge.is_some();
                // It keeps those legs when only its corners change, and so does a copy that keeps its path with an end
                // attached: its corner radius and its kind of elbow change on the line it is drawn with.
                let copied = connector.keep_copied_route;
                let turned = drawn_turned.filter(|_| !given && moved == [None, None]);
                connector.route = route.unwrap_or(connector.route);
                connector.radius = radius.unwrap_or(connector.radius);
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
                // Ends that an edit of the attached shapes brought together are no reason to refuse another change.
                if moved != [None, None] && from.at == to.at {
                    return Err(bad(SET, "The endpoints must be at different positions"));
                }
                if let (true, false, [first, last]) = (reroute, given, moved.map(|end| end.is_some()))
                    && first != last
                    // `was` holds the corners an elbow would have: another route has none to find again.
                    && matches!(connector.route, Route::Elbow | Route::Rounded)
                {
                    let ends = [(from, connector.start.map(|b| b.object)), (to, connector.end.map(|b| b.object))];
                    waypoints = if was.len() > 2 {
                        waypoints_reattached(doc, &boxes, connector.route, ends, &was[1..was.len() - 1], last)
                    } else {
                        // A level elbow has no corners to keep: the way to the new place is found as for a new connector.
                        waypoints_around(doc, &boxes, connector.route, from, to, ends.map(|(_, object)| object))
                    };
                }
                let turned = turned.filter(|_| matches!(connector.route, Route::Elbow | Route::Rounded));
                // The copy goes on keeping the line its corners were changed on.
                connector.keep_copied_route = copied && turned.is_some();
                let extras = node.extras();
                let same = extras.connector == Some(connector) && extras.connector_waypoints == waypoints;
                // A turned elbow that is set to what it has keeps the path it has: the corners drawn again would be
                // the same line with other numbers.
                let path = match turned {
                    Some(_) if same => continue,
                    Some(corners) => connector.route.along(&corners, connector.radius),
                    None => connector.route.path_through(from, to, &waypoints, connector.radius),
                };
                if !same || node.path_data() != Some(&path) {
                    changes.push((id, RouteChange { connector: Some(connector), path: Some(path), waypoints: Some(waypoints) }));
                }
            }
        }
        changes
    };
    if changes.is_empty() {
        return Ok(json!({"ids": changed}));
    }
    s.edit("Smart Connector Options", move |doc, selection| {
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

/// `roots` in paint order with the editable label of each connector among them or inside one of them
/// ([`with_labels`]), each object once: a command that takes a connector into a group or a symbol, or hides it,
/// takes its label too. `roots` as they are when no label is added.
pub(crate) fn with_labels_once(doc: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    labels_once(doc, roots, true)
}

/// [`with_labels_once`] for a command that reads the objects and leaves them as they are, as an export does: a
/// label that is locked goes with its connector too.
pub(crate) fn with_labels_read(doc: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    labels_once(doc, roots, false)
}

/// `roots` as they are and, after them, the editable label of each connector among them or inside one of them,
/// each label once: for a command that locks or hides the objects one by one, or counts them as selected, where
/// their order does not matter and a path of a compound path stays the object it is.
pub(crate) fn with_labels_after(doc: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let mut all = with_labels(doc, roots);
    let mut seen = std::collections::HashSet::new();
    let mut at = 0;
    all.retain(|id| {
        at += 1;
        at <= roots.len() || (seen.insert(*id) && doc.is_editable(*id))
    });
    all
}

fn labels_once(doc: &Document, roots: &[NodeId], editable: bool) -> Vec<NodeId> {
    let mut all = with_labels(doc, roots);
    let mut seen = std::collections::HashSet::new();
    let mut at = 0;
    all.retain(|id| {
        at += 1;
        seen.insert(*id) && (at <= roots.len() || !editable || doc.is_editable(*id))
    });
    if all.len() == roots.len() {
        return roots.to_vec();
    }
    // A layer among `roots` stays in the list.
    super::edit::outermost_in_paint_order(doc, &all)
}

/// `roots` and, after them, the label of each connector among them or inside one of them that is not among them or
/// inside one of them already: a label is copied with its connector. A label is listed once for each time the root
/// that holds its connector is, so that every copy of the connector has its label.
pub(crate) fn with_labels(doc: &Document, roots: &[NodeId]) -> Vec<NodeId> {
    let mut all = roots.to_vec();
    if !doc.connectors {
        return all;
    }
    let mut labels = Vec::new();
    doc.walk(|node| {
        if let Some(label) = node.extras().connector_label {
            labels.push((node.id, label.connector));
        }
    });
    // How many times the root that holds `id` is listed.
    let listed = |id: NodeId| {
        let held = doc.ancestry(id).unwrap_or_default();
        held.iter().map(|up| roots.iter().filter(|root| *root == up).count()).max().unwrap_or(0)
    };
    for (label, connector) in labels {
        if listed(label) == 0 {
            all.extend(std::iter::repeat_n(label, listed(connector)));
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
    // A locked connector gets no label, as it takes no other change.
    if !st.doc.is_editable(id) {
        return Err(bad(LABEL, format!("Object {} is not an editable smart connector", id.0)));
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
        if let NodeKind::Text(t) = &mut made.kind {
            t.xf = craft_geom::Affine::translate(place.center(&route) - center) * t.xf;
        }
        let place = Label { placed: Label::position(&made).unwrap_or(center), ..place };
        made.extras_mut().connector_label = Some(place);
        // Above its connector, so that its backing covers the line.
        let index = doc.index_path(id).and_then(|path| path.last().map(|i| i + 1)).unwrap_or(usize::MAX);
        doc.insert(parent, index, made)?;
        selection.set([label_id]);
        Ok(label_id)
    })?;
    Ok(json!({"id": made, "created": true}))
}

/// Puts the labels in the stored art `nodes` of the connectors that have the new paths `routes` at their places
/// on those, as [`refresh_labels`] keeps the labels on the layers. Stored art is not edited by hand, and a label
/// does not keep where its text was put when it goes into a symbol, so each label takes the place along the
/// route that it has kept.
fn place_stored_labels(nodes: &mut [Arc<Node>], routes: &HashMap<NodeId, PathData>) {
    fn place(slot: &mut Arc<Node>, routes: &HashMap<NodeId, PathData>) {
        let mut any = false;
        slot.walk(&mut |node| any |= node.extras().connector_label.is_some_and(|label| routes.contains_key(&label.connector)));
        if !any {
            return;
        }
        let node = Arc::make_mut(slot);
        if let Some(label) = node.extras().connector_label
            && let Some(route) = routes.get(&label.connector)
            && let (Some(center), Some(position)) = (node.geometric_bounds().map(|bounds| bounds.center()), Label::position(node))
        {
            let by = label.center(route) - center;
            node.extras_mut().connector_label = Some(Label { placed: position + by, ..label });
            if let vectorcraft_doc::NodeKind::Text(t) = &mut node.kind {
                t.xf = craft_geom::Affine::translate(by) * t.xf;
            }
        }
        if let Some(children) = node.children_mut() {
            children.iter_mut().for_each(|child| place(child, routes));
        }
    }
    if !routes.is_empty() {
        nodes.iter_mut().for_each(|node| place(node, routes));
    }
}

/// Keeps each connector label at its place on its connector's route, in the same history step as the edit that
/// changed the route. A label whose center is not where it was put has been moved by hand: it takes the place on
/// the route nearest to where it is now. A label whose connector is gone goes with it, and one whose connector is
/// an ordinary path now is type like any other. So is one whose connector the edit replaced with other art, as
/// Outline Stroke and Expand do: the connector is gone and the document has art that `before`, the document
/// before the edit, did not have.
pub(crate) fn refresh_labels(before: Option<&Document>, doc: &mut Arc<Document>, selection: &mut Selection) {
    enum Change {
        Remove,
        Unlink,
        Place(Label, Vec2),
    }
    let mut labels = Vec::new();
    doc.walk(|node| {
        if let Some(label) = node.extras().connector_label {
            labels.push((node.id, label, node.geometric_bounds().map(|bounds| bounds.center()), Label::position(node)));
        }
    });
    let mut changes = Vec::new();
    let mut replaced = None;
    for (id, label, center, position) in labels {
        let Some(connector) = doc.node(label.connector) else {
            let replaced = *replaced.get_or_insert_with(|| {
                before.is_some_and(|before| {
                    let mut new = false;
                    doc.walk(|node| new |= before.node(node.id).is_none());
                    new
                })
            });
            changes.push((id, if replaced { Change::Unlink } else { Change::Remove }));
            continue;
        };
        let Some(route) = connector.path_data().filter(|_| connector.extras().connector.is_some()) else {
            changes.push((id, Change::Unlink));
            continue;
        };
        let (Some(center), Some(position)) = (center, position) else { continue };
        // A label whose text was moved takes the place its center has now. One that only changed its size or its
        // lines has its text where it was put, and is centered on its place again.
        let now = if position.distance(label.placed) > 1e-6 { Label::on(label.connector, route, center) } else { label };
        let by = now.center(route) - center;
        let now = Label { placed: position + by, ..now };
        if now != label || by.hypot() > 1e-9 {
            changes.push((id, Change::Place(now, by)));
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
            routes.push((node, PreparedRoute::new(doc, node, connector, prior_edit)));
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
    fn new(doc: &Document, node: &Node, mut connector: Connector, prior_edit: Option<(&Document, &Selection)>) -> Self {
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
        // An end on an outline keeps its place when the edit gave the outline other segments.
        if let Some((before, _)) = prior_edit {
            connector.start = connector.start.map(|end| end.on_edited_outline(before, doc, false));
            connector.end = connector.end.map(|end| end.on_edited_outline(before, doc, false));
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
        let stays = |port: Point, end: Point| port.distance(end) < PLACED_ROUNDING;
        connector.keep_copied_route &= (start.is_some() || end.is_some()) && stays(from.at, a) && stays(to.at, b);
        let stored = &node.extras().connector_waypoints;
        let route = |waypoints: &[Point]| connector.route.path_through(from, to, waypoints, connector.radius);
        // A copy attached at both ends whose path is the route between its ports has no other path to keep.
        let routed = connector.keep_copied_route && !cyclic && start.is_some() && end.is_some() && same_path(path, &route(stored));
        // Old files and a newly attached object can form a cycle. Keep the explicit endpoints
        // and stored links until an edit breaks the cycle. A repeated reroute can drift forever.
        let reroutes = !cyclic && !connector.keep_copied_route && (start.is_some() || end.is_some());
        // Waypoints go along when both ends move alike, as when the two attached objects move together.
        let shift = from.at - a;
        let waypoints =
            (reroutes && !stored.is_empty() && shift != craft_geom::Vec2::ZERO && shift.is_finite() && ((to.at - b) - shift).hypot() < 1e-6)
                .then(|| stored.iter().map(|w| *w + shift).collect::<Vec<_>>());
        let path = reroutes.then(|| route(waypoints.as_ref().unwrap_or(stored))).filter(|next| next != path);
        connector.keep_copied_route &= !routed;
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
        let Some(new) = self.path else { return };
        let Some(path) = node.path_data() else { return };
        // Generated bends have no identity across a rebuild. Only the endpoints follow it.
        if (selection.anchors.contains_key(&id) || selection.key_anchor.is_some_and(|(key, _)| key == id))
            && let (Some(old_last), Some(new_last)) = (last_anchor(path), last_anchor(&new))
        {
            let mut mapping = vec![None; old_last + 1];
            mapping[0] = Some(0);
            mapping[old_last] = Some(new_last);
            selection.renumber_anchors(id, &[mapping], &new);
        }
        set_route(node, new);
    }
}

/// Gives the connector `node` the path `new`. A gradient swatch that is fitted to the stroke is fitted
/// to it again.
fn set_route(node: &mut Node, new: PathData) {
    let paint = node.appearance.stroke_paint();
    let fitted = matches!(&paint, Paint::Gradient(g) if g.swatch.is_some() && g.geom.is_some())
        && lies_as(&paint, &new_art_paint_on(&paint, item_paint_bounds(node, None, false)));
    let Some(path) = node.path_data_mut() else { return };
    *path = new;
    if fitted {
        let bounds = item_paint_bounds(node, None, false);
        node.appearance.set_paint_at(None, false, new_art_paint_on(&paint, bounds));
    }
}

/// Route the connectors in stored art again whose symbol instance has its port elsewhere since `before`,
/// after an edit that changed a symbol: in the opacity masks and in the art of symbols, graph designs,
/// pattern tiles (with the tile that pattern editing's Cancel puts back) and the stored brushes. The Shaper
/// Groups there that have such a connector among their originals are made again, area type in that art flows
/// around the new routes, and the variants of symbols follow. Returns whether a route
/// changed. Fails when wrapping the type exceeds the limit of `wrap`.
pub(crate) fn refresh_stored(before: &Document, doc: &mut Arc<Document>, wrap: &mut WrapRefreshBudget) -> Result<bool> {
    if super::same_symbols(before, doc) {
        return Ok(false);
    }
    let mut passes_left = None;
    // A new route changes the box of the compound path it is in, and one in the art of a symbol the boxes of
    // the instances in the art of other symbols.
    while let Some(next) = with_stored_routes(doc, wrap)? {
        let left = passes_left.get_or_insert_with(|| MAX_DRAWN_DEPTH + stored_connectors(doc));
        let previous = std::mem::replace(doc, Arc::new(next));
        refresh_stored_inline_wrap(&previous, Arc::make_mut(doc), wrap)?;
        super::refresh_symbol_variants(&previous, doc, wrap)?;
        *left -= 1;
        if *left == 0 {
            break;
        }
    }
    Ok(passes_left.is_some())
}

/// How connectors in stored art are routed again.
#[derive(Clone, Copy)]
struct Pass<'s, 'd> {
    space: Space<'s, 'd>,
    /// The next id for a face or stroke that a Shaper Group in the art gets.
    next_id: &'s Cell<u64>,
}

impl Pass<'_, '_> {
    fn fresh_id(self) -> NodeId {
        let id = self.next_id.get();
        self.next_id.set(id.saturating_add(1));
        NodeId(id)
    }
}

/// The number of connectors in the art `doc` holds, each opacity mask counted once. A pass of
/// [`refresh_stored`] settles at least one connector of a chain in which each is attached to the art that the
/// one before it is in.
fn stored_connectors(doc: &Document) -> usize {
    let brushes = vectorcraft_brush::library(doc);
    let mut masks = HashSet::new();
    doc.art_roots().map(|n| &**n).chain(brushes.iter().flat_map(vectorcraft_brush::Brush::art)).map(|art| connectors_in(art, &mut masks)).sum()
}

/// The number of connectors in `art` and in its opacity masks that are not in `masks` yet.
fn connectors_in(art: &Node, masks: &mut HashSet<*const Node>) -> usize {
    let mut count = 0;
    walk_with_masks_once(art, masks, &mut |n| count += usize::from(n.extras().connector.is_some()));
    count
}

/// `art`, the art of symbol `name` with a variant's replacements in it, with its connectors on the ports that
/// the replacements have ([`Targets::moved_route`]). `symbols` is for `doc`.
pub(crate) fn on_ports(doc: &Document, name: &str, mut art: Arc<Node>, symbols: &VariantLookup) -> Arc<Node> {
    let mut attached = false;
    walk_with_masks_once(&art, &mut HashSet::new(), &mut |node| {
        attached |= node.extras().connector.is_some_and(|c| c.start.is_some() || c.end.is_some());
    });
    if !attached {
        return art;
    }
    let boxes = symbols.symbol_boxes(doc);
    // The caller gives the art ids of its own.
    let next_id = Cell::new(doc.peek_next_id());
    let pass = Pass { space: Space { boxes: &boxes, actual: actual_size(doc, name) }, next_id: &next_id };
    let mut passes_left = None;
    while let Some(routed) = rerouted_tree(&art, pass, &mut ChangedMasks::default()) {
        let left = passes_left.get_or_insert_with(|| MAX_DRAWN_DEPTH + connectors_in(&art, &mut HashSet::new()));
        art = routed;
        *left -= 1;
        if *left == 0 {
            break;
        }
    }
    art
}

/// `doc` with the connectors in its stored art on their ports as measured now, or `None` when they are
/// there. The symbol being edited takes its art from the editing layer, so it and its variants are left as
/// they are.
fn with_stored_routes(doc: &Document, wrap: &mut WrapRefreshBudget) -> Result<Option<Document>> {
    let mut next = doc.clone();
    let boxes = doc.symbol_boxes();
    let next_id = Cell::new(doc.peek_next_id());
    let mut masks = ChangedMasks::default();
    let bases = doc.variant_bases();
    let edited = doc.symbol_edit.as_ref().map(|edit| &edit.symbol);
    let mut changed = false;
    for symbol in &mut next.symbols {
        // A variant has the size of its base symbol, and gets its art and these routes from it again
        // ([`on_ports`]).
        let base = bases.get(&symbol.name).unwrap_or(&symbol.name);
        if edited == Some(base) {
            continue;
        }
        // Symbols of other sizes route the connectors of a mask in other ways, so they share no masks.
        let pass = Pass { space: Space { boxes: &boxes, actual: actual_size(doc, base) }, next_id: &next_id };
        if let Some(routed) = rerouted_tree(&symbol.art, pass, &mut ChangedMasks::default()) {
            // test-lint: allow lost-symbol-size type that shows the symbol follows its new size in the same edit
            symbol.art = routed;
            changed = true;
        }
    }
    let pass = Pass { space: Space { boxes: &boxes, actual: Affine::IDENTITY }, next_id: &next_id };
    for design in &mut next.graph_designs {
        if let Some(routed) = rerouted_tree(&design.art, pass, &mut masks) {
            design.art = routed;
            changed = true;
        }
    }
    for tile in next.patterns.iter_mut().chain(next.pattern_edit.iter_mut().filter_map(|edit| edit.original.as_mut())) {
        if let Some(routed) = rerouted(&tile.art, pass, &mut masks) {
            tile.art = routed;
            changed = true;
        }
    }
    // [`refresh`] routes the connectors on the layers.
    if let Some(layers) = with_routes(&next.layers, &MovedRoutes::default(), pass, Some(&mut masks)) {
        next.layers = layers;
        changed = true;
    }
    changed |= reroute_in_brushes(&mut next, pass, &mut masks, wrap)?;
    next.raise_next_id(next_id.get());
    Ok(changed.then_some(next))
}

/// The scale from the stored art of symbol `name`, which fills a square, to the symbol's natural size.
fn actual_size(doc: &Document, name: &str) -> Affine {
    let (w, h) = super::brushsym::natural_size(doc, name);
    let side = 2.0 * vectorcraft_doc::SYMBOL_HALF;
    let scale = Affine::scale_non_uniform(w / side, h / side);
    if scale.is_finite() && scale.inverse().is_finite() { scale } else { Affine::IDENTITY }
}

/// [`with_stored_routes`] for the art of the brushes that `next` stores. An entry that does not parse, or
/// that has no connector to route, stays as it was read, and a changed one keeps the fields that its brush
/// doesn't have ([`vectorcraft_brush::update_entry`]).
fn reroute_in_brushes(next: &mut Document, pass: Pass, masks: &mut ChangedMasks, wrap: &mut WrapRefreshBudget) -> Result<bool> {
    if !next.unknown.get(vectorcraft_brush::DOC_KEY).is_some_and(names_connector) {
        return Ok(false);
    }
    let Some(stored) = next.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut) else { return Ok(false) };
    let mut wrapped = WrappedMasks::default();
    let mut changed = false;
    for entry in stored.iter_mut().filter(|entry| names_connector(entry)) {
        let Ok(was) = vectorcraft_brush::Brush::from_json(entry.clone()) else { continue };
        let mut brush = was.clone();
        let mut routed_any = false;
        for art in brush.art_mut() {
            let old = Arc::new(art.clone());
            if let Some(routed) = rerouted_tree(&old, pass, masks) {
                *art = Arc::unwrap_or_clone(wrapped.resolved(&old, &routed, wrap)?);
                routed_any = true;
            }
        }
        if routed_any {
            vectorcraft_brush::update_entry(entry, &was, &brush);
            changed = true;
        }
    }
    Ok(changed)
}

/// Whether an object in the stored art `value` is written with a connector.
fn names_connector(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(names_connector),
        Value::Object(fields) => fields.contains_key("connector") || fields.values().any(names_connector),
        _ => false,
    }
}

/// [`rerouted`] for art with the one root `art`.
fn rerouted_tree(art: &Arc<Node>, pass: Pass, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    rerouted(std::slice::from_ref(art), pass, masks)?.pop()
}

/// The stored art `roots`, whose connectors are attached to objects in it, with the routes that
/// [`Targets::moved_routes`] finds there and in its opacity masks. `None` when it finds none. `masks` is for all
/// the art of one pass at one size, whose objects go on sharing their opacity masks.
fn rerouted(roots: &[Arc<Node>], pass: Pass, masks: &mut ChangedMasks) -> Option<Vec<Arc<Node>>> {
    let space = pass.space;
    let mut found = Targets::new(&nodes_of(roots), space).moved_routes(None);
    let mut next = with_routes(roots, &found, pass, Some(masks))?;
    place_stored_labels(&mut next, &found.routes);
    let mut was = roots.to_vec();
    // An object that was placed along a new route can turn about its port, which changes the routes there. When
    // one of those is a guide too, the objects on it are placed again.
    for _ in 0..found.wires {
        if !found.guides {
            break;
        }
        let turned = Targets::new(&nodes_of(&next), space).moved_routes(Some(&Before::new(&nodes_of(&was), space, &found)));
        let Some(mut routed) = with_routes(&next, &turned, pass, None) else { break };
        place_stored_labels(&mut routed, &turned.routes);
        was = std::mem::replace(&mut next, routed);
        found = turned;
    }
    Some(next)
}

fn nodes_of(roots: &[Arc<Node>]) -> Vec<&Node> {
    roots.iter().map(|root| &**root).collect()
}

/// `nodes` with the paths `moved.routes` for the connectors of those ids and the waypoints that went along, and with the connectors in their opacity
/// masks routed again ([`rerouted`]), or left as they are without `masks`. The objects of an Objects on Path
/// group whose path is one of those connectors follow it, and the result of a Shaper Group with one of them
/// among its originals is made again. `None` when nothing changes.
fn with_routes(nodes: &[Arc<Node>], moved: &MovedRoutes, pass: Pass, mut masks: Option<&mut ChangedMasks>) -> Option<Vec<Arc<Node>>> {
    let space = pass.space;
    let routes = &moved.routes;
    let mut changed: Option<Vec<Arc<Node>>> = None;
    for (i, node) in nodes.iter().enumerate() {
        let mut copy: Option<Node> = None;
        if let Some(route) = routes.get(&node.id)
            && node.extras().connector.is_some()
        {
            let copy = copy.get_or_insert_with(|| (**node).clone());
            if let Some(connector) = copy.extras_mut().connector.as_mut() {
                connector.keep_copied_route = false;
            }
            if let Some(waypoints) = moved.waypoints.get(&node.id) {
                copy.extras_mut().connector_waypoints = waypoints.clone();
            }
            set_route(copy, route.clone());
        }
        if let Some(mask) = node.extras().mask.as_deref()
            && let Some(masks) = masks.as_deref_mut()
            && let Some(art) = masks.changed(&mask.art, |art, masks| rerouted_tree(art, pass, masks))
            && let Some(mask) = copy.get_or_insert_with(|| (**node).clone()).extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
        if let Some(children) = node.children()
            && let Some(children) = with_routes(children, moved, pass, masks.as_deref_mut())
            && let Some(own) = copy.get_or_insert_with(|| (**node).clone()).children_mut()
        {
            *own = children;
        }
        if let Some(copy) = copy.as_mut()
            && guide_of(copy).is_some_and(|guide| routes.contains_key(&guide))
        {
            place_along(node, copy, space.boxes, space.actual);
        }
        if let Some(copy) = copy.as_mut()
            && !routes.is_empty()
        {
            super::shaper::follow_originals(node, copy, &mut || pass.fresh_id());
        }
        if let Some(copy) = copy {
            changed.get_or_insert_with(|| nodes.to_vec())[i] = Arc::new(copy);
        }
    }
    changed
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

    include!("../tests/support/cmd/connector/tests.rs");

    /// Two boxes joined by a connector from the right port of the left box to the left port of
    /// the right box → (left, right, connector).
    fn joined_boxes(s: &mut Session) -> (NodeId, NodeId, NodeId) {
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let rect = |s: &mut Session, x: f64| {
            NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap())
        };
        let (left, right) = (rect(s, 80.0), rect(s, 340.0));
        let wire = s
            .execute("connector.create", &json!({"start": {"object": left.0, "port": "right"}, "end": {"object": right.0, "port": "left"}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        (left, right, NodeId(wire))
    }

    fn ids_of(v: &Value) -> Vec<NodeId> {
        v.as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect()
    }

    fn connector_of(s: &Session, id: NodeId) -> Option<Connector> {
        s.doc().unwrap().doc.node(id).and_then(|n| n.extras().connector)
    }

    /// Edit › Duplicate of a group of two boxes and their connector: the copied connector is
    /// bound to the copied boxes and follows them. Undo takes the copies away.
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
    fn an_end_moved_with_reroute_gives_a_straight_or_curved_route_no_corners() {
        let mut session = Session::new();
        two_boxes(&mut session);
        for route in ["straight", "curved"] {
            let id = session.execute("connector.create", &json!({"start": [20, 300], "end": [120, 360], "route": route})).unwrap()["id"].clone();
            session.execute("connector.set", &json!({"id": id, "end": [150, 390], "reroute": true})).unwrap();
            assert_eq!(session.execute("connector.get", &json!({"id": id})).unwrap()["waypoints"], json!([]), "{route}");
        }
    }

    #[test]
    fn a_label_outside_the_group_its_connector_is_in_is_copied_with_each_copy_of_the_group() {
        let mut s = Session::new();
        let (left, right, wire) = joined_boxes(&mut s);
        s.execute("connector.label", &json!({"id": wire.0})).unwrap();
        s.execute("select.set", &json!({"ids": [left.0, right.0, wire.0]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let group = s.doc().unwrap().selection.objects[0];
        // The connectors that have a label, one entry for each label.
        let labelled = |s: &Session| {
            let mut found = Vec::new();
            s.doc().unwrap().doc.walk(|node| found.extend(node.extras().connector_label.map(|label| label.connector)));
            found.sort_unstable();
            found
        };
        assert_eq!(labelled(&s), [wire]);
        s.execute("edit.duplicate", &json!({"dx": 0, "dy": 150})).unwrap();
        assert_eq!(labelled(&s).len(), 2, "the copied group's connector has a label");
        // The group listed twice is copied twice, and each copy's connector has a label of its own.
        s.execute("object.transform", &json!({"ids": [group.0, group.0], "matrix": [1, 0, 0, 1, 0, 300], "copy": true})).unwrap();
        let mut all = labelled(&s);
        assert_eq!(all.len(), 4);
        all.dedup();
        assert!(all.len() == 4 && all.iter().all(|id| connector_of(&s, *id).is_some()), "{all:?}");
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
        // A workspace that sets its own keyboard increment sets how far a nudge goes, as it does for the arrow keys.
        session.keyboard_increment_override = Some(session.prefs.keyboard_increment * 5.0);
        let before = waypoint(&mut session);
        session.execute("connector.set", &json!({"id": id, "nudge": {"index": 0, "dx": 1, "dy": 0}})).unwrap();
        assert!((waypoint(&mut session) - before).x > small.x * 2.0, "further than with the general preference");
        session.keyboard_increment_override = None;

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
    fn duplicating_a_group_binds_the_copied_connector_to_the_copied_boxes() {
        let mut s = Session::new();
        let (left, right, wire) = joined_boxes(&mut s);
        s.execute("select.set", &json!({"ids": [left.0, right.0, wire.0]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let group = ids_of(&s.execute("edit.duplicate", &json!({"dx": 0, "dy": 150})).unwrap()["ids"])[0];
        let kids: Vec<NodeId> = s.doc().unwrap().doc.node(group).unwrap().children().unwrap().iter().map(|k| k.id).collect();
        let copy = kids.iter().copied().find(|k| connector_of(&s, *k).is_some()).expect("the copied group holds a connector");
        let c = connector_of(&s, copy).unwrap();
        let (start, end) = (c.start.unwrap().object, c.end.unwrap().object);
        assert!(kids.contains(&start) && kids.contains(&end) && start != end, "bound to the copied boxes: {c:?} in {kids:?}");
        assert_eq!(connector_of(&s, wire).map(|c| (c.start.unwrap().object, c.end.unwrap().object)), Some((left, right)));
        let ends_of = |s: &mut Session| s.execute("connector.get", &json!({"id": copy.0})).unwrap()["points"].clone();
        let before = ends_of(&mut s);
        s.execute("select.set", &json!({"ids": [end.0]})).unwrap();
        s.execute("object.move", &json!({"dx": 0, "dy": 40})).unwrap();
        assert_ne!(ends_of(&mut s), before, "the copied connector follows the copied box");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.node(copy).is_none(), "undo removes the copy");
    }

    /// Duplicate Artboard copies a diagram with its connector bound to the copied boxes.
    #[test]
    fn duplicating_an_artboard_binds_the_copied_connector_to_the_copied_boxes() {
        let mut s = Session::new();
        let (_, _, wire) = joined_boxes(&mut s);
        let ids = ids_of(&s.execute("artboard.duplicate", &json!({"index": 0})).unwrap()["ids"]);
        let copy = ids.iter().copied().find(|i| connector_of(&s, *i).is_some()).expect("a copy is still a connector");
        let c = connector_of(&s, copy).unwrap();
        let (start, end) = (c.start.unwrap().object, c.end.unwrap().object);
        assert!(ids.contains(&start) && ids.contains(&end) && start != end, "bound to the copied boxes: {c:?} in {ids:?}");
        assert!(connector_of(&s, wire).is_some());
    }

    /// Two artboards copied together, by Duplicate Artboards or an Alt-drag, with a box on each: the
    /// connector between the boxes is copied bound to their copies.
    #[test]
    fn copying_two_artboards_keeps_the_connector_between_them_bound() {
        for (command, params, key) in [
            ("artboard.duplicate", json!({"indices": [0, 1], "art": true}), "ids"),
            ("artboard.move", json!({"indices": [0, 1], "dx": 0, "dy": 1000, "copy": true, "moveArt": true}), "moved"),
        ] {
            let mut s = Session::new();
            let (_, right, _) = joined_boxes(&mut s);
            s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 500, "height": 400})).unwrap();
            s.execute("select.set", &json!({"ids": [right.0]})).unwrap();
            s.execute("object.move", &json!({"dx": 1000, "dy": 0})).unwrap();
            let ids = ids_of(&s.execute(command, &params).unwrap()[key]);
            assert_eq!(ids.len(), 3, "{command}: {ids:?}");
            let copy = ids.iter().copied().find(|i| connector_of(&s, *i).is_some()).expect("a copy is a connector");
            let c = connector_of(&s, copy).unwrap();
            let ends = [c.start, c.end].map(|b| b.map(|b| b.object));
            assert!(ends[0] != ends[1] && ends.iter().all(|e| e.is_some_and(|e| ids.contains(&e))), "{command}: {ends:?} in {ids:?}");
        }
    }

    /// A connector duplicated with only one of its boxes stays bound to the copied box and lets
    /// go of the box left behind.
    #[test]
    fn duplicating_a_connector_with_one_box_drops_the_binding_to_the_other() {
        let mut s = Session::new();
        let (left, right, wire) = joined_boxes(&mut s);
        s.execute("select.set", &json!({"ids": [left.0, wire.0]})).unwrap();
        let ids = ids_of(&s.execute("edit.duplicate", &json!({"dx": 0, "dy": 150})).unwrap()["ids"]);
        let copy = ids.iter().copied().find(|i| connector_of(&s, *i).is_some()).expect("the copy is still a connector");
        let c = connector_of(&s, copy).unwrap();
        assert!(c.start.is_some_and(|b| ids.contains(&b.object)), "the start is bound to the copied box: {c:?}");
        assert!(c.end.is_none_or(|b| b.object != right), "the copy is not bound to the box left behind: {c:?}");
    }

    /// A box listed twice is copied twice; the connector copied with both boxes is still bound to
    /// their first copies.
    #[test]
    fn copying_a_box_listed_twice_keeps_the_copied_connector_bound() {
        let mut s = Session::new();
        let (left, right, wire) = joined_boxes(&mut s);
        let ids = [left.0, right.0, wire.0, left.0];
        let copies = ids_of(&s.execute("object.transform", &json!({"ids": ids, "matrix": [1, 0, 0, 1, 0, 150], "copy": true})).unwrap()["ids"]);
        assert_eq!(copies.len(), 4, "{copies:?}");
        let c = connector_of(&s, copies[2]).expect("the third copy is the connector");
        assert_eq!((c.start.map(|b| b.object), c.end.map(|b| b.object)), (Some(copies[0]), Some(copies[1])));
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

    /// Shapes moved until the two ends of a connector meet leave it a connector, attached at both ends, and it is
    /// drawn between them again when they move apart.
    #[test]
    fn a_connector_whose_ends_meet_stays_attached_and_is_drawn_again_when_they_part() {
        for route in ["straight", "curved", "elbow", "rounded"] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
            let left = session.execute("shape.rectangle", &json!({"x": 100, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
            let right = session.execute("shape.rectangle", &json!({"x": 400, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
            let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": route});
            let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
            let get = |session: &mut Session| session.execute("connector.get", &json!({"id": id})).unwrap();
            let apart = get(&mut session);
            // The right box's left side comes to lie on the left box's right side, and goes back.
            session.execute("object.move", &json!({"ids": [right], "dx": -240.0, "dy": 0.0})).unwrap();
            let met = get(&mut session);
            assert_eq!(met["points"][0], met["points"][1], "{route}: the ends meet");
            assert_eq!((&met["start"], &met["end"]), (&apart["start"], &apart["end"]), "{route}: both ends stay attached");
            // While they meet, the connector still takes another route and radius: no end is being moved.
            session.execute("connector.set", &json!({"id": id, "route": "rounded", "radius": 5})).unwrap();
            let changed = get(&mut session);
            assert_eq!((&changed["route"], &changed["radius"]), (&json!("rounded"), &json!(5.0)), "{route}");
            session.execute("connector.set", &json!({"id": id, "route": route, "radius": null})).unwrap();
            assert!(
                session.execute("connector.set", &json!({"id": id, "end": met["points"][0]})).is_err(),
                "{route}: an end is not moved onto the other"
            );
            session.execute("object.move", &json!({"ids": [right], "dx": 240.0, "dy": 0.0})).unwrap();
            let back = get(&mut session);
            assert_eq!(back["points"], apart["points"], "{route}: drawn between the shapes again");
            assert_eq!((&back["start"], &back["end"]), (&apart["start"], &apart["end"]), "{route}");
        }
    }

    /// Shapes closer than the leads out of their sides are joined across the gap, not around the far sides.
    #[test]
    fn an_automatic_connector_joins_the_facing_sides_of_shapes_that_are_close() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let left = session.execute("shape.rectangle", &json!({"x": 100, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
        let right = session.execute("shape.rectangle", &json!({"x": 170, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
        for route in ["straight", "elbow", "rounded"] {
            let ends = json!({"start": {"object": left, "port": "auto"}, "end": {"object": right, "port": "auto"}, "route": route});
            let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
            let points = session.execute("connector.get", &json!({"id": id})).unwrap()["points"].clone();
            assert_eq!(points, json!([[160.0, 330.0], [170.0, 330.0]]), "{route}: from the right side to the left side");
        }
    }

    /// Reverse Path Direction swaps a connector's ends and leaves it drawn where it was, its label too; undo
    /// brings the direction back.
    #[test]
    fn a_reversed_connector_keeps_its_route_through_its_waypoints_and_its_label() {
        for route in ["straight", "elbow"] {
            let mut session = Session::new();
            let (left, right) = two_boxes(&mut session);
            let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": route});
            let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
            session.execute("connector.set", &json!({"id": id, "waypoints": [[200, 60], [200, 200], [300, 200]]})).unwrap();
            let get = |session: &mut Session| session.execute("connector.get", &json!({"id": id})).unwrap();
            let label =
                NodeId(session.execute("connector.label", &json!({"id": id, "at": [210, 120], "text": "yes"})).unwrap()["id"].as_u64().unwrap());
            let center = |session: &Session| session.active().unwrap().doc.node(label).unwrap().geometric_bounds().unwrap().center();
            let outline = |session: &Session| {
                let path = session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().path_data().unwrap().to_bezpath();
                let mut points: Vec<(i64, i64)> =
                    path.elements().iter().filter_map(|el| el.end_point()).map(|p| (p.x.round() as i64, p.y.round() as i64)).collect();
                points.sort_unstable();
                points
            };
            let (was, drawn, labelled) = (get(&mut session), outline(&session), center(&session));
            session.execute("select.set", &json!({"ids": [id]})).unwrap();
            session.execute("path.reverse", &json!({})).unwrap();
            let now = get(&mut session);
            assert_eq!((&now["start"], &now["end"]), (&was["end"], &was["start"]), "{route}: the ends are swapped");
            assert_eq!(now["points"], json!([was["points"][1], was["points"][0]]), "{route}");
            assert_eq!(outline(&session), drawn, "{route}: the same line");
            assert!(center(&session).distance(labelled) < 1e-6, "{route}: the label stays");
            session.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(get(&mut session), was, "{route}: undo");
        }
    }

    /// `connector.set` with the values a connector has records no undo step; with another value it records one.
    #[test]
    fn setting_what_a_connector_already_has_records_no_undo_step() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": "rounded"});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        session.execute("connector.set", &json!({"id": id, "radius": 12, "waypoints": [[200, 60], [200, 200]]})).unwrap();
        let steps = |session: &Session| session.active().unwrap().history.undo.len();
        let before = steps(&session);
        session.execute("connector.set", &json!({"id": id, "route": "rounded", "radius": 12, "waypoints": [[200, 60], [200, 200]]})).unwrap();
        session.execute("connector.set", &json!({"id": id, "end": {"object": right, "port": "left"}})).unwrap();
        assert_eq!(steps(&session), before, "nothing changed");
        session.execute("connector.set", &json!({"id": id, "radius": 4})).unwrap();
        assert!(steps(&session) > before, "a change is a step");
    }

    /// An end of a level elbow moved with `reroute` goes around a shape in its way, as a new connector does.
    #[test]
    fn a_level_elbow_whose_end_moves_goes_around_the_shape_in_its_way() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
        let left = session.execute("shape.rectangle", &json!({"x": 100, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
        let right = session.execute("shape.rectangle", &json!({"x": 600, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
        // Between the two, on the line that joins them.
        session.execute("shape.rectangle", &json!({"x": 340, "y": 290, "width": 80, "height": 80})).unwrap();
        let ends = json!({"start": {"object": left, "port": "right"}, "end": [300, 330], "route": "elbow"});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        assert_eq!(session.execute("connector.get", &json!({"id": id})).unwrap()["waypoints"], json!([]), "a level elbow keeps no corners");
        let between = craft_geom::Rect::new(340.0, 290.0, 420.0, 370.0);
        let crosses = |session: &Session| {
            corners(session, &id)
                .windows(2)
                .map(|leg| craft_geom::Rect::from_points(leg[0], leg[1]))
                .any(|leg| leg.x0 < between.x1 && leg.x1 > between.x0 && leg.y0 < between.y1 && leg.y1 > between.y0)
        };
        let to_right = json!({"object": right, "port": "left"});
        session.execute("connector.set", &json!({"id": id, "end": to_right, "reroute": true})).unwrap();
        assert!(!crosses(&session), "around the shape: {:?}", corners(&session, &id));
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("connector.set", &json!({"id": id, "end": to_right})).unwrap();
        assert!(crosses(&session), "without `reroute` the plain elbow crosses it: {:?}", corners(&session, &id));
    }

    /// A locked connector takes no label.
    #[test]
    fn a_locked_connector_is_given_no_label() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let ends = json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}});
        let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
        let wire = NodeId(id.as_u64().unwrap());
        let count = |session: &Session| {
            let mut labels = 0;
            session.active().unwrap().doc.walk(|node| labels += usize::from(node.extras().connector_label.is_some()));
            labels
        };
        session.execute("select.set", &json!({"ids": [id]})).unwrap();
        session.execute("object.lock", &json!({})).unwrap();
        assert!(!session.active().unwrap().doc.is_editable(wire));
        assert!(session.execute("connector.label", &json!({"id": id, "text": "no"})).is_err());
        assert_eq!(count(&session), 0);
    }

    /// An end on a shape's outline stays where it is when an edit changes how the outline's segments are counted
    /// and leaves that part of the outline where it was.
    #[test]
    fn an_end_on_an_outline_keeps_its_place_when_the_segments_of_the_shape_change() {
        let edits: [(&str, &[(&str, Value)]); 4] = [
            ("rounded corners", &[("object.setLiveShape", json!({"radius": 6}))]),
            ("an added anchor", &[("path.insertAnchor", json!({"segment": 0, "t": 0.5}))]),
            ("a deleted anchor", &[("path.insertAnchor", json!({"segment": 0, "t": 0.5})), ("path.removeAnchor", json!({"anchor": 1}))]),
            ("a reversed path", &[("path.reverse", json!({}))]),
        ];
        for (name, commands) in edits {
            let mut session = Session::new();
            let (left, _) = two_boxes(&mut session);
            let start_of = |session: &mut Session, id: &Value| {
                let at = session.execute("connector.get", &json!({"id": id})).unwrap()["points"][0].clone();
                Point::new(at[0].as_f64().unwrap(), at[1].as_f64().unwrap())
            };
            // The segment that is the right side of the box, which is 60 wide from 80.
            let wire = (0..4)
                .find_map(|segment| {
                    let start = json!({"object": left, "port": {"outline": {"segment": segment, "t": 0.3}}});
                    let id = session.execute("connector.create", &json!({"start": start, "end": [300, 40]})).unwrap()["id"].clone();
                    if (start_of(&mut session, &id).x - 140.0).abs() < 1e-6 {
                        return Some(id);
                    }
                    session.execute("edit.undo", &json!({})).unwrap();
                    None
                })
                .unwrap();
            let was = start_of(&mut session, &wire);
            for (command, params) in commands {
                session.execute("select.set", &json!({"ids": [left]})).unwrap();
                let mut params = params.clone();
                if *command != "path.reverse" && *command != "object.setLiveShape" {
                    params["id"] = left.clone();
                }
                session.execute(command, &params).unwrap();
            }
            let now = start_of(&mut session, &wire);
            assert!(now.distance(was) < 1e-6, "{name}: {was:?} is now {now:?}");
            let bound = session.execute("connector.get", &json!({"id": wire})).unwrap()["start"]["object"].clone();
            assert_eq!(bound, left, "{name}: the end stays attached");
        }
    }

    /// A label whose type gets larger, or another line, stays centered on its place on the line: only a label whose
    /// text was moved takes a new place.
    #[test]
    fn a_label_stays_on_the_line_when_its_type_size_or_its_lines_change() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let id = session.execute("connector.create", &json!({"start": [20, 40], "end": [220, 40]})).unwrap()["id"].clone();
        let label = session.execute("connector.label", &json!({"id": id, "text": "yes"})).unwrap()["id"].clone();
        let text = NodeId(label.as_u64().unwrap());
        let placed = |session: &Session| {
            let node = session.active().unwrap().doc.node(text).unwrap();
            (node.geometric_bounds().unwrap(), node.extras().connector_label.unwrap())
        };
        let (was, place) = placed(&session);
        assert!((was.center().y - 40.0).abs() < 1e-6, "{was:?}");

        session.execute("text.setStyle", &json!({"ids": [label], "size": 48})).unwrap();
        let (larger, now) = placed(&session);
        assert!(larger.height() > was.height(), "the type is larger: {larger:?}");
        assert!(larger.center().distance(was.center()) < 1e-6, "still centered on the line: {larger:?}");
        assert_eq!((now.at, now.offset), (place.at, place.offset), "its place on the route is the one it had");

        session.execute("text.setText", &json!({"id": label, "text": "yes\nor no"})).unwrap();
        let (taller, now) = placed(&session);
        assert!(taller.height() > larger.height(), "{taller:?}");
        assert!(taller.center().distance(was.center()) < 1e-6, "still centered on the line: {taller:?}");
        assert_eq!((now.at, now.offset), (place.at, place.offset));
    }

    /// An elbow with free ends that was turned a quarter keeps the legs it is drawn with when its radius or its
    /// kind of elbow changes, also when it keeps a waypoint that is not one of its corners.
    #[test]
    fn a_turned_elbow_keeps_its_legs_when_its_radius_changes() {
        use vectorcraft_doc::connector::drawn_corners;
        for waypoints in [json!(null), json!([[120, 200]])] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
            let id = session.execute("connector.create", &json!({"start": [200, 300], "end": [400, 420], "route": "rounded"})).unwrap()["id"].clone();
            if !waypoints.is_null() {
                session.execute("connector.set", &json!({"id": id, "waypoints": waypoints})).unwrap();
            }
            let wire = NodeId(id.as_u64().unwrap());
            let corners = |session: &Session| {
                let doc = &session.active().unwrap().doc;
                drawn_corners(&doc.node(wire).unwrap().path_data().unwrap().to_bezpath()).unwrap()
            };
            let upright = corners(&session);
            session.execute("object.rotate", &json!({"ids": [id], "angle": 90})).unwrap();
            let turned = corners(&session);
            assert_eq!(turned.len(), upright.len());
            // The first leg was level or upright, and is now the other.
            let level = |corners: &[Point]| (corners[0].y - corners[1].y).abs() < 1e-6;
            assert_ne!(level(&turned), level(&upright), "{waypoints}: the elbow is turned: {turned:?}");
            // The route it has, set again, changes nothing.
            let steps = |session: &Session| session.active().unwrap().history.undo.len();
            let before = steps(&session);
            session.execute("connector.set", &json!({"id": id, "route": "rounded"})).unwrap();
            assert_eq!((steps(&session), corners(&session)), (before, turned.clone()), "{waypoints}");

            for change in [json!({"radius": 20}), json!({"radius": 3}), json!({"route": "elbow"}), json!({"route": "rounded", "radius": null})] {
                let mut params = change.clone();
                params["id"] = id.clone();
                session.execute("connector.set", &params).unwrap();
                let now = corners(&session);
                assert!(
                    now.len() == turned.len() && now.iter().zip(&turned).all(|(now, was)| now.distance(*was) < 1e-6),
                    "{waypoints} {change}: {turned:?} became {now:?}"
                );
            }
            // An end moved a little further along its leg is found again from the legs it is drawn with, as the
            // handles show them: the corner beside the end that stayed is where it was.
            let [.., before, last] = turned[..] else { panic!("{turned:?}") };
            let further = last + (last - before) / (last - before).hypot() * 10.0;
            session.execute("connector.set", &json!({"id": id, "end": [further.x, further.y], "reroute": true})).unwrap();
            let now = corners(&session);
            assert!(now[1].distance(turned[1]) < 1e-6, "{waypoints}: {turned:?} became {now:?}");
        }
    }

    /// Reverse Path Direction swaps the ends of a connector between automatic ports and moves neither, also where two
    /// pairs of sides cost the same.
    #[test]
    fn a_reversed_connector_between_automatic_ports_keeps_its_ends_when_two_pairs_of_sides_tie() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let a = session.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
        let b = session.execute("shape.rectangle", &json!({"x": 180, "y": 180, "width": 60, "height": 60})).unwrap()["id"].clone();
        for (start, end) in [(&a, &b), (&b, &a)] {
            let ends = json!({"start": {"object": start, "port": "auto"}, "end": {"object": end, "port": "auto"}, "route": "elbow"});
            let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
            let was = session.execute("connector.get", &json!({"id": id})).unwrap();
            session.execute("select.set", &json!({"ids": [id]})).unwrap();
            session.execute("path.reverse", &json!({})).unwrap();
            let now = session.execute("connector.get", &json!({"id": id})).unwrap();
            assert_eq!((&now["points"][0], &now["points"][1]), (&was["points"][1], &was["points"][0]));
        }
    }

    /// An elbow that runs straight through its waypoint has no corner, and keeps the waypoint when it is reversed.
    #[test]
    fn a_reversed_elbow_without_corners_keeps_its_waypoints() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let id = session.execute("connector.create", &json!({"start": [100, 100], "end": [300, 100], "route": "elbow"})).unwrap()["id"].clone();
        session.execute("connector.set", &json!({"id": id, "waypoints": [[180, 100]]})).unwrap();
        let was = session.execute("connector.get", &json!({"id": id})).unwrap();
        session.execute("select.set", &json!({"ids": [id]})).unwrap();
        session.execute("path.reverse", &json!({})).unwrap();
        let now = session.execute("connector.get", &json!({"id": id})).unwrap();
        assert_eq!((&now["points"][0], &now["points"][1]), (&was["points"][1], &was["points"][0]), "the ends are swapped");
        assert_eq!(now["waypoints"], was["waypoints"]);
    }

    /// A command that takes a connector takes its label: a symbol made of a connector alone has the label in its
    /// art, a group holds it, and it is hidden and shown with its connector.
    #[test]
    fn a_label_goes_into_a_symbol_and_a_group_and_is_hidden_with_its_connector() {
        let labeled = |session: &mut Session| {
            let ends = json!({"start": [20, 40], "end": [220, 40]});
            let id = session.execute("connector.create", &ends).unwrap()["id"].clone();
            let label = session.execute("connector.label", &json!({"id": id, "text": "yes"})).unwrap()["id"].clone();
            session.execute("select.set", &json!({"ids": [id]})).unwrap();
            (NodeId(id.as_u64().unwrap()), NodeId(label.as_u64().unwrap()))
        };
        // The labels in `art`, each with the connector it labels, and whether that connector is in the art too.
        let labels_in = |art: &Node| {
            let (mut labels, mut wires) = (Vec::new(), Vec::new());
            art.walk(&mut |node| {
                labels.extend(node.extras().connector_label.map(|label| label.connector));
                wires.extend(node.extras().connector.map(|_| node.id));
            });
            labels.iter().filter(|wire| wires.contains(wire)).count()
        };
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();

        let (wire, label) = labeled(&mut session);
        session.execute("object.hide", &json!({})).unwrap();
        let doc = &session.active().unwrap().doc;
        assert!(!doc.node(wire).unwrap().visible && !doc.node(label).unwrap().visible, "the label is hidden with its connector");
        session.execute("object.showAll", &json!({})).unwrap();
        let doc = &session.active().unwrap().doc;
        assert!(doc.node(wire).unwrap().visible && doc.node(label).unwrap().visible);

        session.execute("select.set", &json!({"ids": [wire.0]})).unwrap();
        session.execute("object.lock", &json!({})).unwrap();
        let doc = &session.active().unwrap().doc;
        assert!(doc.node(wire).unwrap().locked && doc.node(label).unwrap().locked, "the label is locked with its connector");
        session.execute("object.unlockAll", &json!({})).unwrap();

        session.execute("select.set", &json!({"ids": [wire.0]})).unwrap();
        let group = NodeId(session.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let doc = &session.active().unwrap().doc;
        assert_eq!(doc.parent_of(label), Some(group), "the label is in the group with its connector");
        assert_eq!(labels_in(doc.node(group).unwrap()), 1);

        for command in ["symbol.new", "symbol.duplicateLinked"] {
            let (_, label) = labeled(&mut session);
            let name = session.execute(command, &json!({})).unwrap()["name"].as_str().unwrap().to_string();
            let doc = &session.active().unwrap().doc;
            assert!(doc.node(label).is_none(), "{command}: the label is not left on the canvas");
            assert_eq!(labels_in(&doc.symbol(&name).unwrap().art), 1, "{command}: the symbol has the label of its connector");
        }
    }

    /// A session with a labeled connector, selected: the connector and its label.
    fn labeled_connector(session: &mut Session) -> (NodeId, NodeId) {
        let id = session.execute("connector.create", &json!({"start": [20, 40], "end": [220, 40]})).unwrap()["id"].clone();
        let label = session.execute("connector.label", &json!({"id": id, "text": "yes"})).unwrap()["id"].clone();
        session.execute("select.set", &json!({"ids": [id]})).unwrap();
        (NodeId(id.as_u64().unwrap()), NodeId(label.as_u64().unwrap()))
    }

    /// The label of a selected connector is not locked or hidden with the art that is not selected, or with the art
    /// above the selection, and a copy of a connector that takes the place of another object has a label too.
    #[test]
    fn a_label_counts_as_selected_with_its_connector_and_is_copied_in_place_of_another_object() {
        for command in ["object.lock.unselected", "object.hide.unselected", "object.lock.above", "object.hide.above"] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let (wire, label) = labeled_connector(&mut session);
            let over = session.execute("shape.rectangle", &json!({"x": 100, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            session.execute("select.set", &json!({"ids": [wire.0]})).unwrap();
            session.execute(command, &json!({})).unwrap();
            let doc = &session.active().unwrap().doc;
            let changed = |id: NodeId| doc.node(id).is_some_and(|node| node.locked || !node.visible);
            assert!(changed(NodeId(over)), "{command}: the shape over the connector is locked or hidden");
            assert!(!changed(wire) && !changed(label), "{command}: the connector and its label stay as they are");
        }

        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let shape = session.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 80, "height": 60})).unwrap()["id"].clone();
        let (wire, _) = labeled_connector(&mut session);
        session.execute("select.set", &json!({"ids": [shape, wire.0]})).unwrap();
        let made = session.execute("addon.arrange.replace", &json!({})).unwrap()["ids"].as_array().unwrap().len();
        assert_eq!(made, 1, "one copy, in place of the shape");
        let (mut wires, mut labeled) = (Vec::new(), Vec::new());
        session.active().unwrap().doc.walk(|node| {
            wires.extend(node.extras().connector.map(|_| node.id));
            labeled.extend(node.extras().connector_label.map(|label| label.connector));
        });
        assert!(wires.len() > 1, "the connector and its copy");
        assert!(wires.iter().all(|wire| labeled.contains(wire)), "each has a label: {wires:?} {labeled:?}");

        // A labeled connector that is replaced with a copy of another takes its own label with it.
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let (lower, old) = labeled_connector(&mut session);
        let upper = session.execute("connector.create", &json!({"start": [20, 240], "end": [220, 300]})).unwrap()["id"].clone();
        session.execute("connector.label", &json!({"id": upper, "text": "no"})).unwrap();
        session.execute("select.set", &json!({"ids": [lower.0, upper]})).unwrap();
        session.execute("addon.arrange.replace", &json!({})).unwrap();
        let doc = &session.active().unwrap().doc;
        let (mut wires, mut type_objects) = (0, 0);
        doc.walk(|node| {
            wires += usize::from(node.extras().connector.is_some());
            type_objects += usize::from(matches!(node.kind, vectorcraft_doc::NodeKind::Text(_)));
        });
        assert!(doc.node(lower).is_none() && doc.node(old).is_none(), "the replaced connector and its label are gone");
        assert_eq!(type_objects, wires, "each connector has one label and no other type is left");
    }

    /// Lock and Hide of the art that is not selected take a path of a compound path as the object it is when a
    /// labeled connector is selected with it: the other path of the compound path is locked or hidden.
    #[test]
    fn a_path_of_a_compound_path_stays_selected_alone_beside_a_labeled_connector() {
        for (command, labeled) in [("object.lock.unselected", true), ("object.lock.unselected", false)] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let [first, second] = [300, 400]
                .map(|x| session.execute("shape.rectangle", &json!({"x": x, "y": 200, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap());
            session.execute("select.set", &json!({"ids": [first, second]})).unwrap();
            session.execute("object.compoundPath.make", &json!({})).unwrap();
            let wire = session.execute("connector.create", &json!({"start": [20, 40], "end": [220, 40]})).unwrap()["id"].clone();
            if labeled {
                session.execute("connector.label", &json!({"id": wire, "text": "yes"})).unwrap();
            }
            session.execute("select.set", &json!({"ids": [first, wire]})).unwrap();
            session.execute(command, &json!({})).unwrap();
            let doc = &session.active().unwrap().doc;
            assert!(!doc.node(NodeId(first)).unwrap().locked, "labeled {labeled}: the selected path stays");
            assert!(doc.node(NodeId(second)).unwrap().locked, "labeled {labeled}: the other path of the compound path is locked");
        }
    }

    /// The steps of a blend between a connector's label and other type are type like any other: the connector
    /// keeps the one label it has when the blend is expanded.
    #[test]
    fn the_steps_of_a_blend_with_a_label_are_no_labels() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let (wire, label) = labeled_connector(&mut session);
        let other = session.execute("text.create", &json!({"x": 100, "y": 300, "text": "no", "size": 12})).unwrap()["id"].clone();
        session.execute("select.set", &json!({"ids": [label.0, other]})).unwrap();
        session.execute("object.blend.make", &json!({"steps": 3})).unwrap();
        session.execute("object.blend.expand", &json!({})).unwrap();
        let (mut labels, mut type_objects) = (0, 0);
        session.active().unwrap().doc.walk(|node| {
            labels += usize::from(node.extras().connector_label.is_some_and(|label| label.connector == wire));
            type_objects += usize::from(matches!(node.kind, vectorcraft_doc::NodeKind::Text(_)));
        });
        assert!(type_objects > 2, "the blend is expanded to its steps: {type_objects}");
        assert!(labels <= 1, "the steps are not labels of the connector: {labels}");
    }

    /// Outline Stroke and Expand put other art in the place of a connector: its label stays, as ordinary type.
    /// Rasterize has the label in the image.
    #[test]
    fn a_label_stays_as_type_when_other_art_replaces_its_connector_and_is_in_its_image() {
        for (command, params) in [("object.path.outlineStroke", json!({})), ("object.expand", json!({"fill": false, "stroke": true}))] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let (wire, label) = labeled_connector(&mut session);
            session.execute(command, &params).unwrap();
            let doc = &session.active().unwrap().doc;
            assert!(doc.node(wire).is_none_or(|node| node.extras().connector.is_none()), "{command}: the connector is other art now");
            let label = doc.node(label).unwrap_or_else(|| panic!("{command}: the label is kept"));
            assert!(
                matches!(label.kind, vectorcraft_doc::NodeKind::Text(_)) && label.extras().connector_label.is_none(),
                "{command}: the label is ordinary type"
            );
        }

        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let (wire, label) = labeled_connector(&mut session);
        let alone = session.active().unwrap().doc.node(wire).unwrap().visual_bounds();
        let image = session.execute("object.rasterize", &json!({"ppi": 72})).unwrap()["id"].as_u64().unwrap();
        let doc = &session.active().unwrap().doc;
        assert!(doc.node(wire).is_none() && doc.node(label).is_none(), "the image replaces both");
        let (image, alone) = (doc.node(NodeId(image)).unwrap().visual_bounds().unwrap(), alone.unwrap());
        assert!(image.height() > alone.height() + 1.0, "the image is as tall as the label, not as the line: {image:?}, {alone:?}");
    }

    /// A gradient placed on the stroke of the followed connector lies on the new connector as it lies on that one.
    #[test]
    fn a_gradient_placed_on_the_followed_connector_moves_to_the_new_one() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let first = session.execute("connector.create", &json!({"start": [20, 40], "end": [220, 60]})).unwrap()["id"].as_u64().unwrap();
        session.execute("paint.setGradientGeom", &json!({"ids": [first], "stroke": true, "start": [20, 40], "end": [220, 60]})).unwrap();
        let geom = |session: &Session, id: u64| {
            let node = session.active().unwrap().doc.node(NodeId(id)).unwrap();
            let Paint::Gradient(gradient) = &node.appearance.stroke().unwrap().paint else { panic!("no gradient on the stroke") };
            gradient.geom.expect("a placed gradient")
        };
        let by = 300.0;
        let next = session.execute("connector.create", &json!({"start": [20, 40.0 + by], "end": [220, 60.0 + by], "like": first})).unwrap();
        let (was, now) = (geom(&session, first), geom(&session, next["id"].as_u64().unwrap()));
        assert!(now.start.y.min(now.end.y) > was.start.y.max(was.end.y), "the gradient is on the new connector: {was:?}, {now:?}");
        let moved = session.execute("connector.create", &json!({"start": [20, 40], "end": [220, 60], "like": first})).unwrap();
        let same = geom(&session, moved["id"].as_u64().unwrap());
        assert!(same.start.distance(was.start) < 1e-6 && same.end.distance(was.end) < 1e-6, "a connector at the same place has it at the same place");
    }

    /// A selected connector is exported with its label, and collected for export and made a pattern tile with it.
    #[test]
    fn a_label_is_exported_collected_and_made_a_pattern_with_its_connector() {
        let texts = |art: &[Arc<Node>]| {
            let mut count = 0;
            art.iter().for_each(|node| node.walk(&mut |n| count += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)))));
            count
        };
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let (wire, label) = labeled_connector(&mut session);
        let st = session.active().unwrap();
        let alone = st.doc.node(wire).unwrap().visual_bounds().unwrap();
        let (exported, bounds) = crate::cmd::fileio::selection_doc(st, "document.exportSelection", "svg").unwrap();
        assert_eq!(texts(&exported.layers), 1, "the exported selection has the label");
        assert!(bounds.height() > alone.height() + 1.0, "and room for it: {bounds:?}, {alone:?}");
        let only = crate::cmd::fileio::export_source(st, &json!({"selectedOnly": true})).unwrap();
        assert_eq!(texts(&only.layers), 1, "`selectedOnly` has the label");

        let assets = session.execute("assets.add", &json!({})).unwrap();
        assert_eq!(assets["added"], 1);
        let doc = &session.active().unwrap().doc;
        assert_eq!(doc.assets[0].nodes, vec![wire, label], "one asset of the connector and its label");

        let name = session.execute("object.pattern.make", &json!({"edit": false})).unwrap()["name"].as_str().unwrap().to_string();
        let doc = &session.active().unwrap().doc;
        assert_eq!(texts(&doc.patterns.iter().find(|pattern| pattern.name == name).unwrap().art), 1, "the tile has the label");

        // Art that replaces a pattern's, and the art a brush is made of, have the label too.
        let square = session.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 40, "height": 40})).unwrap()["id"].clone();
        let plain = session.execute("object.pattern.make", &json!({"ids": [square], "edit": false})).unwrap()["name"].as_str().unwrap().to_string();
        session.execute("select.set", &json!({"ids": [wire.0]})).unwrap();
        session.execute("object.pattern.replaceArt", &json!({"name": plain})).unwrap();
        let doc = &session.active().unwrap().doc;
        assert_eq!(texts(&doc.patterns.iter().find(|pattern| pattern.name == plain).unwrap().art), 1, "the replaced tile has the label");
        let art = crate::cmd::brushsym::selection_art(&mut session, &json!({}), "brush.new").unwrap().unwrap();
        assert_eq!(texts(&[Arc::new(art)]), 1, "the art of a brush has the label");
    }

    /// Export for Screens with a file for each selected object has the label in the file of its connector and
    /// writes none for the label then. A label selected without its connector still gets its file.
    #[test]
    fn a_label_selected_with_its_connector_gets_no_file_of_its_own() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let (wire, label) = labeled_connector(&mut session);
        let mut files = |ids: &[NodeId]| {
            session.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
            let written = session.execute("document.exportForScreens", &json!({"selection": "each", "formats": [{"format": "svg"}]})).unwrap();
            written["files"].as_array().unwrap().len()
        };
        let (one, both, alone) = (files(&[wire]), files(&[wire, label]), files(&[label]));
        assert!(one > 0);
        assert_eq!(both, one, "the label adds no file to its connector's");
        assert_eq!(alone, one, "alone, the label has its file");
    }

    /// Make Clipping Mask and Make Opacity Mask take the label of a connector with it, and the topmost selected
    /// object is still the mask.
    #[test]
    fn a_label_is_clipped_and_masked_with_its_connector() {
        for command in ["object.clippingMask.make", "transparency.makeOpacityMask"] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let (wire, label) = labeled_connector(&mut session);
            let top = session.execute("shape.ellipse", &json!({"x": 20, "y": 0, "width": 200, "height": 80})).unwrap()["id"].as_u64().unwrap();
            session.execute("select.set", &json!({"ids": [wire.0, top]})).unwrap();
            session.execute(command, &json!({})).unwrap();
            let doc = &session.active().unwrap().doc;
            let holder = doc.parent_of(wire).and_then(|id| doc.node(id)).unwrap();
            assert_eq!(doc.parent_of(label), Some(holder.id), "{command}: the label is where its connector is");
            assert!(doc.node(label).unwrap().extras().connector_label.is_some(), "{command}: and still its label");
            if command.starts_with("object") {
                assert_eq!(holder.clipping_path().map(|path| path.id), Some(NodeId(top)), "the ellipse is the clipping path");
            } else {
                assert!(holder.extras().mask.is_some() && doc.node(NodeId(top)).is_none(), "the ellipse is the group's mask");
            }
        }
    }

    /// Dashes set in the Stroke panel with nothing selected are the next connector's, and it still has no arrowhead
    /// unless one is asked for.
    #[test]
    fn a_stroke_set_with_nothing_selected_gives_the_next_connector_its_dashes() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let stroke = |session: &mut Session, y: i32| {
            let id = session.execute("connector.create", &json!({"start": [20, y], "end": [200, y]})).unwrap()["id"].as_u64().unwrap();
            session.active().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke().unwrap().clone()
        };
        let plain = stroke(&mut session, 20);
        assert!(plain.dash.is_none());
        session.execute("select.none", &json!({})).unwrap();
        session.execute("stroke.set", &json!({"dash": [6, 3], "endArrow": serde_json::to_value(Arrowhead::Triangle).unwrap()})).unwrap();
        let dashed = stroke(&mut session, 60);
        assert!(dashed.dash.is_some(), "the dashes set after deselecting");
        assert!(dashed.end_arrow.is_none(), "no arrowhead without `arrow`");
        assert_eq!((&dashed.paint, dashed.width), (&plain.paint, plain.width), "the paint and weight as before");

        // With New Art Has Basic Appearance off, the stroke of new art can come from art whose stroke is hidden: the
        // first connector of a document, which has no other to follow, still shows its line.
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        session.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        let rect = session.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        session.execute("select.set", &json!({"ids": [rect]})).unwrap();
        let items = &session.active().unwrap().doc.node(NodeId(rect)).unwrap().appearance.items;
        let row = items.iter().position(|item| matches!(item, vectorcraft_doc::AppearanceItem::Stroke(_))).unwrap();
        session.execute("appearance.setItem", &json!({"index": row, "visible": false})).unwrap();
        session.execute("select.set", &json!({"ids": [rect]})).unwrap();
        session.execute("select.none", &json!({})).unwrap();
        assert!(!session.new_art_stroke().visible, "new art would take the hidden stroke");
        assert!(stroke(&mut session, 100).visible, "the connector's stroke is shown");
    }

    /// A layer listed with a labeled connector from another layer stays in the list when the label is added: Collect
    /// in New Layer moves the layer too, and Make Opacity Mask masks a layer's art with the label of a connector in
    /// it that lies in another layer.
    #[test]
    fn a_layer_is_kept_when_the_label_of_a_connector_is_added() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let (wire, label) = labeled_connector(&mut session);
        let other = session.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
        session.execute("shape.rectangle", &json!({"x": 100, "y": 200, "width": 40, "height": 40})).unwrap();
        let made = session.execute("layer.collectInNew", &json!({"ids": [other, wire.0]})).unwrap()["id"].as_u64().unwrap();
        let doc = &session.active().unwrap().doc;
        for (id, what) in [(NodeId(other), "the layer"), (wire, "the connector"), (label, "the label")] {
            assert_eq!(doc.parent_of(id), Some(NodeId(made)), "{what} is in the new layer");
        }

        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let (wire, label) = labeled_connector(&mut session);
        let first = session.active().unwrap().doc.parent_of(wire).unwrap();
        let other = session.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
        session.execute("layer.move", &json!({"ids": [label.0], "target": other})).unwrap();
        assert_ne!(session.active().unwrap().doc.parent_of(label), Some(first), "the label is in the other layer");
        session.execute("transparency.makeOpacityMask", &json!({"ids": [first.0]})).unwrap();
        let doc = &session.active().unwrap().doc;
        let holder = doc.parent_of(wire).and_then(|id| doc.node(id)).unwrap();
        assert!(holder.extras().mask.is_some(), "the layer's art is masked");
        assert_eq!(doc.parent_of(label), Some(holder.id), "with the label");
    }

    /// Duplicating a connector's row, Step and Repeat and Make Repeater take its label along though only the
    /// connector is named, and a closed shape is still the boundary of the Repeater when the label lies above it.
    #[test]
    fn a_label_is_copied_with_a_row_and_repeated_in_a_grid_and_a_repeater() {
        let labels = |doc: &Document| {
            let mut linked = Vec::new();
            doc.walk(|node| linked.extend(node.extras().connector_label.map(|label| label.connector)));
            linked
        };
        for command in ["layer.duplicate", "object.stepAndRepeat", "object.repeater.make"] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let boundary =
                session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 400, "height": 300})).unwrap()["id"].as_u64().unwrap();
            let (wire, label) = labeled_connector(&mut session);
            let params = match command {
                "layer.duplicate" => json!({"ids": [wire.0]}),
                "object.stepAndRepeat" => json!({"rows": 1, "columns": 2}),
                _ => json!({"ids": [wire.0, boundary]}),
            };
            let made = session.execute(command, &params).unwrap();
            let doc = &session.active().unwrap().doc;
            if command == "object.repeater.make" {
                let mut held = Vec::new();
                doc.node(NodeId(made["id"].as_u64().unwrap())).unwrap().walk(&mut |inner| held.push(inner.id));
                assert!(held.contains(&wire) && held.contains(&label), "the Repeater holds the connector and its label: {held:?}");
                assert_eq!(held.last(), Some(&NodeId(boundary)), "the rectangle is the boundary, the last of its sources: {held:?}");
                continue;
            }
            let linked = labels(doc);
            assert_eq!(linked.len(), 2, "{command}: each connector has its label: {linked:?}");
            assert!(
                linked[0] != linked[1] && linked.iter().all(|id| doc.node(*id).is_some_and(|node| node.extras().connector.is_some())),
                "{command}"
            );
            if command == "layer.duplicate" {
                assert_eq!(made["ids"].as_array().map(Vec::len), Some(1), "only the copy of the row asked for is returned");
                assert_eq!(session.active().unwrap().highlighted_rows().len(), 1, "and highlighted");
            }
        }
    }

    /// A Cut with Direct Selection that also splits another path removes the label with its connector, though the
    /// second piece of that path is a new object.
    #[test]
    fn a_cut_that_splits_another_path_takes_the_label_with_its_connector() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let (wire, label) = labeled_connector(&mut session);
        let other = session.execute("path.create", &json!({"d": "M 20 200 L 100 200 L 180 200 L 260 200"})).unwrap()["id"].as_u64().unwrap();
        let before = session.active().unwrap().doc.clone();
        session.execute("select.set", &json!({"ids": [wire.0]})).unwrap();
        session.execute("select.segments", &json!({"id": other, "segments": [[0, 1]], "mode": "add"})).unwrap();
        session.execute("edit.cut", &json!({})).unwrap();
        let doc = &session.active().unwrap().doc;
        let mut new = 0;
        doc.walk(|node| new += usize::from(before.node(node.id).is_none()));
        assert!(new > 0, "the other path is in two pieces, one of them new");
        assert!(doc.node(wire).is_none(), "the connector is cut");
        assert!(doc.node(label).is_none(), "and its label with it");
    }

    /// Delete takes the label with the connector too, when the same selection splits another path.
    #[test]
    fn a_delete_that_splits_another_path_takes_the_label_with_its_connector() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let (wire, label) = labeled_connector(&mut session);
        let other = session.execute("path.create", &json!({"d": "M 20 200 L 100 200 L 180 200 L 260 200"})).unwrap()["id"].as_u64().unwrap();
        let before = session.active().unwrap().doc.clone();
        session.execute("select.set", &json!({"ids": [wire.0]})).unwrap();
        session.execute("select.segments", &json!({"id": other, "segments": [[0, 1]], "mode": "add"})).unwrap();
        session.execute("edit.clear", &json!({})).unwrap();
        let doc = &session.active().unwrap().doc;
        let mut new = 0;
        doc.walk(|node| new += usize::from(before.node(node.id).is_none()));
        assert!(new > 0, "the other path is in two pieces, one of them new");
        assert!(doc.node(wire).is_none(), "the connector is deleted");
        assert!(doc.node(label).is_none(), "and its label with it");
        session.execute("edit.undo", &json!({})).unwrap();
        let doc = &session.active().unwrap().doc;
        assert!(doc.node(wire).is_some() && doc.node(label).is_some(), "one undo step brings both back");
    }

    /// A rounded elbow copied without one of its shapes keeps the corners it is drawn with when only its radius or
    /// its kind of elbow changes.
    #[test]
    fn a_copied_elbow_keeps_its_corners_when_its_radius_changes() {
        use vectorcraft_doc::connector::drawn_corners;
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let upper = session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
        let lower = session.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 60, "height": 60})).unwrap()["id"].clone();
        let ends = json!({"start": {"object": upper, "port": "bottom"}, "end": {"object": lower, "port": "top"}, "route": "rounded"});
        let wire = session.execute("connector.create", &ends).unwrap()["id"].clone();
        session.execute("select.set", &json!({"ids": [wire, upper]})).unwrap();
        session.execute("edit.duplicate", &json!({})).unwrap();
        let state = session.active().unwrap();
        let copy = *state.selection.objects.iter().find(|id| state.doc.node(**id).is_some_and(|node| node.extras().connector.is_some())).unwrap();
        let corners = |session: &Session| {
            let node = session.active().unwrap().doc.node(copy).unwrap();
            (drawn_corners(&node.path_data().unwrap().to_bezpath()).unwrap(), node.extras().connector.unwrap())
        };
        let (drawn, copied) = corners(&session);
        assert!(copied.keep_copied_route && copied.start.is_some() && copied.end.is_none(), "{copied:?}");
        for change in [json!({"id": copy.0, "radius": 20}), json!({"id": copy.0, "route": "elbow"})] {
            session.execute("connector.set", &change).unwrap();
            let (now, connector) = corners(&session);
            assert_eq!(now.len(), drawn.len(), "{change}: as many corners as before: {now:?}");
            assert!(now.iter().zip(&drawn).all(|(p, q)| p.distance(*q) < 1e-6), "{change}: where they were: {now:?}");
            assert!(connector.keep_copied_route, "{change}: and the copy still keeps its line");
        }
        assert_eq!(corners(&session).1.route, Route::Elbow);
    }

    /// A repeat and an envelope take the label of a connector with it, and the topmost selected object is still the
    /// shape of an envelope made with it.
    #[test]
    fn a_label_is_repeated_and_bent_with_its_connector() {
        for (command, params) in [
            ("object.repeat.radial", json!({})),
            ("object.envelope.makeWithWarp", json!({"style": "arch", "bend": 20})),
            ("object.envelope.makeWithTopObject", json!({})),
        ] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let (wire, label) = labeled_connector(&mut session);
            if command.ends_with("TopObject") {
                let top = session.execute("shape.ellipse", &json!({"x": 20, "y": 0, "width": 200, "height": 80})).unwrap()["id"].as_u64().unwrap();
                session.execute("select.set", &json!({"ids": [wire.0, top]})).unwrap();
            }
            let made = session.execute(command, &params).unwrap()["id"].as_u64().unwrap();
            let doc = &session.active().unwrap().doc;
            let mut held = Vec::new();
            doc.node(NodeId(made)).unwrap().walk(&mut |inner| held.push(inner.id));
            assert!(held.contains(&wire) && held.contains(&label), "{command}: the new object holds the connector and its label: {held:?}");
        }
    }

    /// The label lies directly above its connector after the connector is brought up past other art or sent to
    /// another layer.
    #[test]
    fn a_label_stays_directly_above_its_connector_when_the_connector_is_arranged() {
        for command in ["object.arrange.bringToFront", "object.arrange.bringForward", "object.arrange.sendToCurrentLayer", "layer.collectInNew"] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let (wire, label) = labeled_connector(&mut session);
            let above = session.execute("shape.rectangle", &json!({"x": 100, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            if command.ends_with("CurrentLayer") {
                session.execute("layer.new", &json!({"top": true})).unwrap();
            }
            session.execute("select.set", &json!({"ids": [wire.0]})).unwrap();
            session.execute(command, &json!({})).unwrap();
            let doc = &session.active().unwrap().doc;
            let place = |id: NodeId| doc.index_path(id).unwrap();
            let (mut next, at) = (place(wire), place(label));
            *next.last_mut().unwrap() += 1;
            assert_eq!(at, next, "{command}: the label is the object above its connector");
            if command.starts_with("object") {
                assert!(place(wire) > place(NodeId(above)), "{command}: the connector is above the rectangle");
            }
        }
    }

    /// `arrow` alone adds the arrowhead and leaves its size and alignment as the stroke has them; `largeArrow` is
    /// what enlarges it and puts its tip on the end.
    #[test]
    fn an_arrowhead_keeps_the_strokes_scale_and_alignment_unless_a_large_one_is_asked_for() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let mut stroke = |extra: Value| {
            let mut params = json!({"start": [20, 20], "end": [200, 20]});
            params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let id = session.execute("connector.create", &params).unwrap()["id"].as_u64().unwrap();
            session.active().unwrap().doc.node(NodeId(id)).unwrap().appearance.stroke().unwrap().clone()
        };
        let (plain, arrow, large) = (stroke(json!({})), stroke(json!({"arrow": true})), stroke(json!({"arrow": true, "largeArrow": true})));
        assert!(plain.end_arrow.is_none() && arrow.end_arrow.is_some() && large.end_arrow.is_some());
        assert_eq!((arrow.arrow_scale, arrow.arrow_align), (plain.arrow_scale, plain.arrow_align), "`arrow` changes neither");
        assert!(large.arrow_scale.0 > arrow.arrow_scale.0 && large.arrow_scale.1 > arrow.arrow_scale.1);
        assert_ne!(large.arrow_align, arrow.arrow_align);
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
        let label = NodeId(session.execute("connector.label", &json!({"id": outgoing})).unwrap()["id"].as_u64().unwrap());
        // How far the label is from its place on its connector's route.
        let off_route = |session: &Session| {
            let doc = &session.doc().unwrap().doc;
            let node = doc.node(label).unwrap();
            let link = node.extras().connector_label.unwrap();
            node.geometric_bounds().unwrap().center().distance(link.center(doc.node(link.connector).unwrap().path_data().unwrap()))
        };
        let before_edit = ROUTE_DISCOVERY_PASSES.get();
        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        assert_eq!(ROUTE_DISCOVERY_PASSES.get() - before_edit, 3);
        check(&mut session, 157.5);
        assert!(off_route(&session) < 1e-6, "the label goes with the route the rebuilt fill moved: {}", off_route(&session));
        session.execute("edit.undo", &json!({})).unwrap();
        check(&mut session, 152.5);
        session.execute("edit.redo", &json!({})).unwrap();
        check(&mut session, 157.5);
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

    /// The symbol being edited takes its art from the editing layer, where its connectors are routed, so
    /// the routes in its stored art are left alone. Without the editing layer they follow.
    #[test]
    fn the_symbol_being_edited_keeps_the_routes_in_its_stored_art() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 80, "y": 20, "width": 40, "height": 40})).unwrap();
        let dot = s.execute("symbol.new", &json!({"name": "Dot"})).unwrap()["id"].clone();
        let wire = s.execute("connector.create", &json!({"start": [20, 40], "end": {"object": dot, "port": "right"}})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Badge", "ids": [dot, wire]})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let mut plain = before.clone();
        let narrow = Arc::make_mut(&mut plain).symbols.iter_mut().find(|symbol| symbol.name == "Dot").unwrap();
        Arc::make_mut(&mut narrow.art).transform(Affine::scale_non_uniform(0.5, 1.0), false);
        let mut edited = plain.clone();
        let layer = edited.layers[0].id;
        Arc::make_mut(&mut edited).symbol_edit = Some(vectorcraft_doc::SymbolEdit {
            symbol: "Badge".into(),
            layer,
            instance: None,
            xf: Affine::IDENTITY,
            group: true,
            changed: false,
            back_isolation: None,
            back_layer: None,
        });
        // Whether the stored routes changed, and whether Badge still has the art it had.
        let refreshed = |mut doc: Arc<Document>| {
            let changed = refresh_stored(&before, &mut doc, &mut WrapRefreshBudget::new()).unwrap();
            let badge = |d: &Document| d.symbols.iter().find(|symbol| symbol.name == "Badge").unwrap().art.clone();
            (changed, Arc::ptr_eq(&badge(&doc), &badge(&before)))
        };
        assert_eq!(refreshed(edited), (false, true));
        assert_eq!(refreshed(plain), (true, false));
    }

    /// The replacement in a variant can show another variant, whose art is worked out after that of the first.
    /// The connector in the first goes to the port of the new art.
    #[test]
    fn a_connector_in_a_variant_follows_a_variant_worked_out_after_it() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{NodeKind, Symbol, SymbolSwap, SymbolVariant};
        let square = |id: u64, half: f64| {
            let path = shapes::rectangle(Rect::new(-half, -half, half, half));
            Arc::new(Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        };
        let instance = |symbol: &str| Arc::new(Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }));
        // A nested symbol with a connector from its right port.
        let wired = |nested: &str| {
            let route = Route::Straight.path(Point::new(50.0, 0.0), Point::new(90.0, 0.0), Vec2::ZERO, Vec2::ZERO);
            let mut wire = Node::path(NodeId(2), route, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
            let start = Some(Binding { object: NodeId(1), port: Port::Right });
            wire.extras_mut().connector = Some(Connector { route: Route::Straight, start, end: None, keep_copied_route: false, radius: None });
            Arc::new(Node::group(NodeId(3), vec![instance(nested), Arc::new(wire)]))
        };
        // A nested symbol over a square that is twice `half` wide.
        let framed = |nested: &str, half: f64| Arc::new(Node::group(NodeId(3), vec![square(2, half), instance(nested)]));
        let symbol = |name: &str, art: Arc<Node>, dynamic: bool| Symbol { name: name.into(), art, dynamic };
        let mut before = Document::new(20.0, 20.0);
        before.symbols.extend([
            symbol("Dot", square(1, 50.0), false),
            symbol("Spot", square(1, 10.0), false),
            symbol("Star", square(1, 10.0), false),
            symbol("Holder", instance("Second changed"), false),
            symbol("First", wired("Dot"), true),
            symbol("First changed", wired("Holder"), true),
            symbol("Second", framed("Spot", 50.0), true),
            symbol("Second changed", framed("Star", 50.0), true),
        ]);
        for (name, of, path, replacement) in [("First changed", "First", 0, "Holder"), ("Second changed", "Second", 1, "Star")] {
            let swaps = vec![SymbolSwap { path: vec![path], symbol: replacement.into(), scale: [1.0; 2] }];
            before.set_symbol_variant(name, Some(&SymbolVariant { of: of.into(), swaps }));
        }
        let mut doc = Arc::new(before.clone());
        Arc::make_mut(&mut doc).symbols.iter_mut().find(|symbol| symbol.name == "Second").unwrap().art = framed("Spot", 25.0);
        let mut wrap = WrapRefreshBudget::new();
        crate::cmd::refresh_symbol_variants(&before, &mut doc, &mut wrap).unwrap();
        refresh_stored(&before, &mut doc, &mut wrap).unwrap();
        let start = |name: &str| {
            let art = &doc.symbols.iter().find(|symbol| symbol.name == name).unwrap().art;
            ends(art.children().unwrap()[1].path_data().unwrap()).unwrap()[0].x.round()
        };
        assert_eq!([start("First"), start("First changed")], [50.0, 25.0]);
    }
}
