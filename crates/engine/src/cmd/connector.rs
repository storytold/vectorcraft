use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::connector::{Binding, Connector, PLACED_ROUNDING, Route};
use vectorcraft_doc::dependencies::dependency_order;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::dimension::DimensionSource;
use vectorcraft_doc::objects_on_path::{Member, is_objects_on_path, place};
use vectorcraft_doc::swatches::walk_with_masks_once;
use vectorcraft_doc::{Appearance, Arrowhead, ChangedMasks, Document, Node, NodeId, NodeKind, Selection, SymbolBoxes};

use super::gradient::{item_paint_bounds, new_art_paint_on};
use super::newart::lies_as;
use super::repeater::{WrappedMasks, refresh_stored_inline_wrap};
use super::textwrap::WrapRefreshBudget;
use super::{CommandSpec, Result, Session, bad, cmd, has_doc, switch_or};

const CREATE: &str = "connector.create";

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
            "{start: [x, y] | {object, port}, end: [x, y] | {object, port}, route?: straight|curved|elbow, arrow?: bool, select?: bool = true (false keeps the prior selection)} draws a connector between free points or ports (top, right, bottom, left, center) on editable shapes and symbols. The path follows the bound objects until an endpoint is moved directly or its object is removed → {id}",
            has_doc,
            create
        ),
        cmd!(
            query "connector.get",
            "Smart Connector Info",
            [],
            None,
            "{id} reports a connector's route, endpoints and attached ports → {id, route, start, end, points}",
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

fn endpoint(doc: &Document, scope: Option<NodeId>, p: &Value, key: &str) -> Result<(Option<Binding>, Point, Vec2)> {
    let value = p.get(key).ok_or_else(|| bad(CREATE, format!("Missing `{key}` endpoint")))?;
    if let Some(coords) = value.as_array() {
        let [x, y] = coords.as_slice() else { return Err(bad(CREATE, "A free endpoint takes two coordinates")) };
        let point = x.as_f64().zip(y.as_f64()).map(|(x, y)| Point::new(x, y)).filter(|p| p.is_finite());
        return point.map(|point| (None, point, Vec2::ZERO)).ok_or_else(|| bad(CREATE, "Endpoint coordinates must be finite numbers"));
    }
    let bind: Binding = serde_json::from_value(value.clone()).map_err(|e| bad(CREATE, format!("Invalid `{key}` endpoint: {e}")))?;
    if !doc.is_editable(bind.object) || vectorcraft_doc::hit::shaper_hides_object(doc, bind.object, scope) {
        return Err(bad(CREATE, "An endpoint needs an editable shape or symbol"));
    }
    let (point, direction) = bind.resolve(doc, &doc.symbol_boxes()).ok_or_else(|| bad(CREATE, "The selected artwork has no connector ports"))?;
    Ok((Some(bind), point, direction))
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let (start, a, a_dir) = endpoint(&st.doc, st.isolation, p, "start")?;
    let (end, b, b_dir) = endpoint(&st.doc, st.isolation, p, "end")?;
    if a == b {
        return Err(bad(CREATE, "The endpoints must be at different positions"));
    }
    let route = match p.get("route") {
        Some(route) => serde_json::from_value(route.clone()).map_err(|_| bad(CREATE, "Route must be straight, curved or elbow"))?,
        None => Route::Straight,
    };
    let parent = st.target_parent_for_path()?;
    let stroke = if s.paint.stroke.is_none() { Paint::solid(Color::BLACK) } else { s.paint.stroke.clone() };
    let mut look = super::newart::NewArt::plain_stroke(&s.paint, stroke, s.paint.stroke_width.max(1.0));
    if switch_or(p, "arrow", false, CREATE)?
        && let Some(stroke) = look.appearance.stroke_mut()
    {
        stroke.end_arrow = Some(Arrowhead::Triangle);
    }
    let id = s.edit("Smart Connector", |doc, selection| {
        let id = doc.alloc_id();
        let mut node = Node::path(id, route.path(a, b, a_dir, b_dir), Appearance::default());
        look.place(&mut node);
        node.extras_mut().connector = Some(Connector { route, start, end, keep_copied_route: false });
        doc.insert(parent, usize::MAX, node)?;
        selection.set([id]);
        Ok(id)
    })?;
    Ok(json!({"id": id}))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    const GET: &str = "connector.get";
    let id = p.get("id").and_then(Value::as_u64).map(NodeId).ok_or_else(|| bad(GET, "Missing connector id"))?;
    let node = s.doc()?.doc.node(id).ok_or_else(|| bad(GET, "Unknown connector"))?;
    let c = node.extras().connector.ok_or_else(|| bad(GET, "The object is not a smart connector"))?;
    let points = node.path_data().and_then(ends).ok_or_else(|| bad(GET, "The connector has no endpoints"))?.map(|p| [p.x, p.y]);
    Ok(json!({"id":id,"route":c.route,"start":c.start,"end":c.end,"points":points}))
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
        let Some(mut connector) = self.connector else { return Some(RouteChange { connector: None, path: None }) };
        let path = node.path_data()?;
        let [a, b] = ends(path)?;
        let start = connector.start.and_then(|b| b.resolve_existing(doc, boxes));
        let end = connector.end.and_then(|b| b.resolve_existing(doc, boxes));
        connector.start = connector.start.filter(|_| start.is_some());
        connector.end = connector.end.filter(|_| end.is_some());
        let (new_a, a_dir) = start.unwrap_or((a, Vec2::ZERO));
        let (new_b, b_dir) = end.unwrap_or((b, Vec2::ZERO));
        let stays = |port: Point, end: Point| port.distance(end) < PLACED_ROUNDING;
        connector.keep_copied_route &= (start.is_some() || end.is_some()) && stays(new_a, a) && stays(new_b, b);
        let route = || connector.route.path(new_a, new_b, a_dir, b_dir);
        // A copy attached at both ends whose path is the route between its ports has no other path to keep.
        let routed = connector.keep_copied_route && !cyclic && start.is_some() && end.is_some() && same_path(path, &route());
        // Old files and a newly attached object can form a cycle. Keep the explicit endpoints
        // and stored links until an edit breaks the cycle. A repeated reroute can drift forever.
        let path = (!cyclic && !connector.keep_copied_route && (start.is_some() || end.is_some())).then(route).filter(|next| next != path);
        connector.keep_copied_route &= !routed;
        (node.extras().connector != Some(connector) || path.is_some()).then_some(RouteChange { connector: Some(connector), path })
    }
}

struct RouteChange {
    connector: Option<Connector>,
    path: Option<PathData>,
}

impl RouteChange {
    fn apply(self, doc: &mut Document, id: NodeId, selection: &mut Selection) {
        let Some(node) = doc.node_mut(id) else { return };
        node.extras_mut().connector = self.connector;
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
/// pattern tiles (with the tile that pattern editing's Cancel puts back) and the stored brushes. Area type
/// in that art flows around the new routes, and the variants of symbols follow. Returns whether a route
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

/// The number of connectors in the art `doc` holds, each opacity mask counted once. A pass of
/// [`refresh_stored`] settles at least one connector of a chain in which each is attached to the art that the
/// one before it is in.
fn stored_connectors(doc: &Document) -> usize {
    let brushes = vectorcraft_brush::library(doc);
    let mut masks = HashSet::new();
    let mut count = 0;
    for art in doc.art_roots().map(|n| &**n).chain(brushes.iter().flat_map(vectorcraft_brush::Brush::art)) {
        walk_with_masks_once(art, &mut masks, &mut |n| count += usize::from(n.extras().connector.is_some()));
    }
    count
}

/// `doc` with the connectors in its stored art on their ports as measured now, or `None` when they are
/// there. The symbol being edited takes its art from the editing layer, and a variant from its base symbol,
/// so both are left as they are.
fn with_stored_routes(doc: &Document, wrap: &mut WrapRefreshBudget) -> Result<Option<Document>> {
    let mut next = doc.clone();
    let boxes = doc.symbol_boxes();
    let mut masks = ChangedMasks::default();
    let mut derived: HashSet<String> = doc.symbol_variants().into_iter().map(|(name, _)| name).collect();
    derived.extend(doc.symbol_edit.as_ref().map(|edit| edit.symbol.clone()));
    let mut changed = false;
    for symbol in next.symbols.iter_mut().filter(|symbol| !derived.contains(&symbol.name)) {
        // Symbols of other sizes route the connectors of a mask in other ways, so they share no masks.
        let space = Space { boxes: &boxes, actual: actual_size(doc, &symbol.name) };
        if let Some(routed) = rerouted_tree(&symbol.art, space, &mut ChangedMasks::default()) {
            // test-lint: allow lost-symbol-size type that shows the symbol follows its new size in the same edit
            symbol.art = routed;
            changed = true;
        }
    }
    let space = Space { boxes: &boxes, actual: Affine::IDENTITY };
    for design in &mut next.graph_designs {
        if let Some(routed) = rerouted_tree(&design.art, space, &mut masks) {
            design.art = routed;
            changed = true;
        }
    }
    for tile in next.patterns.iter_mut().chain(next.pattern_edit.iter_mut().filter_map(|edit| edit.original.as_mut())) {
        if let Some(routed) = rerouted(&tile.art, space, &mut masks) {
            tile.art = routed;
            changed = true;
        }
    }
    // [`refresh`] routes the connectors on the layers.
    if let Some(layers) = with_routes(&next.layers, &HashMap::new(), space, Some(&mut masks)) {
        next.layers = layers;
        changed = true;
    }
    changed |= reroute_in_brushes(&mut next, space, &mut masks, wrap)?;
    Ok(changed.then_some(next))
}

/// How stored art is measured and drawn.
#[derive(Clone, Copy)]
struct Space<'a, 'd> {
    boxes: &'a SymbolBoxes<'d>,
    /// Scales the art to the size it is drawn at. Routes are made at that size.
    actual: Affine,
}

/// The scale from the stored art of symbol `name`, which fills a square, to the symbol's natural size.
fn actual_size(doc: &Document, name: &str) -> Affine {
    let (w, h) = super::brushsym::natural_size(doc, name);
    let side = 2.0 * vectorcraft_doc::SYMBOL_HALF;
    let scale = Affine::scale_non_uniform(w / side, h / side);
    if scale.is_finite() && scale.inverse().is_finite() { scale } else { Affine::IDENTITY }
}

/// [`with_stored_routes`] for the art of the brushes that `next` stores. An entry that does not parse, or
/// that has no connector to route, stays as it was read.
fn reroute_in_brushes(next: &mut Document, space: Space, masks: &mut ChangedMasks, wrap: &mut WrapRefreshBudget) -> Result<bool> {
    if !next.unknown.get(vectorcraft_brush::DOC_KEY).is_some_and(names_connector) {
        return Ok(false);
    }
    let Some(stored) = next.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut) else { return Ok(false) };
    let mut wrapped = WrappedMasks::default();
    let mut changed = false;
    for raw in stored.iter_mut().filter(|raw| names_connector(raw)) {
        let Ok(mut brush) = vectorcraft_brush::Brush::from_json(raw.clone()) else { continue };
        let base = json!(brush);
        let mut routed_any = false;
        for art in brush.art_mut() {
            let old = Arc::new(art.clone());
            if let Some(routed) = rerouted_tree(&old, space, masks) {
                *art = Arc::unwrap_or_clone(wrapped.resolved(&old, &routed, wrap)?);
                routed_any = true;
            }
        }
        if routed_any {
            *raw = super::swatch::merge_stored(raw.take(), &base, json!(brush));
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
fn rerouted_tree(art: &Arc<Node>, space: Space, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    rerouted(std::slice::from_ref(art), space, masks)?.pop()
}

/// The stored art `roots`, whose connectors are attached to objects in it, with the routes that
/// [`moved_route`] finds there and in its opacity masks. `None` when it finds none. `masks` is for all the
/// art of one pass at one size, whose objects go on sharing their opacity masks.
fn rerouted(roots: &[Arc<Node>], space: Space, masks: &mut ChangedMasks) -> Option<Vec<Arc<Node>>> {
    let mut found = moved_routes(roots, space, None);
    let mut next = with_routes(roots, &found.routes, space, Some(masks))?;
    let mut was = roots.to_vec();
    // An object that was placed along a new route can turn about its port, which changes the routes there. When
    // one of those is a guide too, the objects on it are placed again.
    for _ in 0..found.wires {
        if !found.guides {
            break;
        }
        let turned = moved_routes(&next, space, Some(&Before { objects: objects_in(&was), late: found.late }));
        let Some(routed) = with_routes(&next, &turned.routes, space, None) else { break };
        was = std::mem::replace(&mut next, routed);
        found = turned;
    }
    Some(next)
}

/// The routes that [`moved_routes`] finds in stored art.
struct MovedRoutes {
    /// The new paths of connectors, by id.
    routes: HashMap<NodeId, PathData>,
    /// Connectors to route again because of a turn that are on a guide with a new route. They are routed after they
    /// are placed on it.
    late: HashSet<NodeId>,
    /// Whether objects are placed along one of the `routes`.
    guides: bool,
    /// The number of attached connectors in the art.
    wires: usize,
}

/// Stored art before objects in it were placed along new routes.
struct Before<'a> {
    objects: HashMap<NodeId, &'a Node>,
    /// The connectors that still need a new route ([`MovedRoutes::late`]).
    late: HashSet<NodeId>,
}

/// The objects of `roots` that a connector can be attached to, by id.
fn objects_in(roots: &[Arc<Node>]) -> HashMap<NodeId, &Node> {
    let mut objects = HashMap::new();
    for root in roots {
        add_targets(root, &mut objects);
    }
    objects
}

/// The routes that [`moved_route`] finds in the stored art `roots`, those in its opacity masks left out.
fn moved_routes(roots: &[Arc<Node>], space: Space, before: Option<&Before>) -> MovedRoutes {
    let mut wires = vec![];
    for root in roots {
        root.walk(&mut |node| {
            if let Some(connector) = node.extras().connector
                && (connector.start.is_some() || connector.end.is_some())
            {
                wires.push((node, connector));
            }
        });
    }
    let mut objects = HashMap::new();
    let mut guided = Guided::default();
    if !wires.is_empty() {
        objects = objects_in(roots);
        for root in roots {
            guided.add(root, &mut vec![]);
        }
    }
    let circular = guided.circular(&wires, &objects);
    let (mut moving, held) = moving_targets(&objects);
    moving.extend(guided.0.iter().filter(|(_, guides)| guides.iter().any(|guide| !circular.contains(guide))).map(|(id, _)| *id));
    let mut holding = HashSet::new();
    for target in held.iter().filter_map(|id| objects.get(id)) {
        target.walk(&mut |n| holding.extend(n.extras().connector.is_some().then_some(n.id)));
    }
    let targets = Targets { objects, moving, held, holding };
    let mut routes: HashMap<_, _> = wires
        .iter()
        .filter(|(node, _)| !circular.contains(&node.id))
        .filter_map(|(node, connector)| Some((node.id, moved_route(node, *connector, &targets, space, before)?)))
        .collect();
    // Place members using their current paths. Route them from their new positions afterward.
    let deferred: Vec<_> =
        routes.keys().copied().filter(|id| guided.0.get(id).is_some_and(|guides| guides.iter().any(|guide| routes.contains_key(guide)))).collect();
    let mut late = HashSet::new();
    for id in deferred {
        if routes.remove(&id).is_some_and(|(_, turned)| turned) {
            late.insert(id);
        }
    }
    let routes: HashMap<_, _> = routes.into_iter().map(|(id, (route, _))| (id, route)).collect();
    let guides = guided.0.values().flatten().any(|guide| routes.contains_key(guide));
    MovedRoutes { routes, late, guides, wires: wires.len() }
}

/// The objects in stored art that connectors can be attached to.
struct Targets<'a> {
    objects: HashMap<NodeId, &'a Node>,
    /// Those whose ports can move when a symbol changes.
    moving: HashSet<NodeId>,
    /// The compound paths that [`moving_targets`] leaves out. A connector end on one stays where it is, except that
    /// of a connector outside them on one that moves along a guide.
    held: HashSet<NodeId>,
    /// The connectors in the compound paths `held`.
    holding: HashSet<NodeId>,
}

/// The objects placed along connectors: each object in an Objects on Path group whose path is an attached
/// connector, by id, with the connectors of the groups around it.
#[derive(Default)]
struct Guided(HashMap<NodeId, Vec<NodeId>>);

impl Guided {
    /// Adds the objects of `node`, which is placed along the connectors `guides`.
    fn add(&mut self, node: &Node, guides: &mut Vec<NodeId>) {
        if !guides.is_empty() {
            self.0.entry(node.id).or_insert_with(|| guides.clone());
        }
        let children = || node.children().into_iter().flatten();
        let guide = guide_of(node).filter(|&guide| {
            children().any(|c| c.id == guide && c.extras().connector.is_some_and(|connector| connector.start.is_some() || connector.end.is_some()))
        });
        for child in children() {
            match guide.filter(|&guide| guide != child.id) {
                Some(guide) => {
                    guides.push(guide);
                    self.add(child, guides);
                    guides.pop();
                }
                None => self.add(child, guides),
            }
        }
    }

    /// The guides, and the connectors placed along them, that are attached to an object that follows them,
    /// directly or by way of other connectors in `wires`. Their routes would never settle.
    fn circular(&self, wires: &[(&Node, Connector)], objects: &HashMap<NodeId, &Node>) -> HashSet<NodeId> {
        if self.0.is_empty() {
            return HashSet::new();
        }
        let guides: HashSet<NodeId> = self.0.values().flatten().copied().collect();
        let index: HashMap<NodeId, usize> = wires.iter().enumerate().map(|(i, (node, _))| (node.id, i)).collect();
        // The connectors whose routes move the object that each connector is attached to.
        let before: Vec<Vec<usize>> = wires
            .iter()
            .map(|(_, connector)| {
                let mut found = vec![];
                for binding in [connector.start, connector.end].into_iter().flatten() {
                    found.extend(index.get(&binding.object));
                    found.extend(self.0.get(&binding.object).into_iter().flatten().filter_map(|guide| index.get(guide)));
                    if let Some(target) = objects.get(&binding.object)
                        && matches!(target.kind, NodeKind::Compound { .. })
                    {
                        target.walk(&mut |n| found.extend(index.get(&n.id)));
                    }
                }
                found
            })
            .collect();
        let (_, cyclic) = dependency_order(&before);
        wires
            .iter()
            .zip(cyclic)
            .filter(|((node, _), cyclic)| *cyclic && (guides.contains(&node.id) || self.0.contains_key(&node.id)))
            .map(|((node, _), _)| node.id)
            .collect()
    }
}

/// The path of `node` when it is an Objects on Path group.
fn guide_of(node: &Node) -> Option<NodeId> {
    node.extras().objects_on_path.as_deref().filter(|_| is_objects_on_path(node)).map(|on_path| on_path.path)
}

/// Puts the objects of the Objects on Path group `group` back on its path, which has a new route since `old`.
/// They are placed at the size the art is drawn at, with the distances along the path that they had there, and
/// only those that move there change.
fn place_along(old: &Node, group: &mut Node, space: Space) {
    if space.actual == Affine::IDENTITY {
        place(group, space.boxes);
        return;
    }
    let mut drawn = group.clone();
    drawn.transform(space.actual, false);
    // Start and Space are distances along the path, which an uneven scale changes by the route they are on.
    let mut old = old.clone();
    old.transform(space.actual, false);
    drawn.extras_mut().objects_on_path = old.extras().objects_on_path.clone();
    // The frame of each object before it is placed. One that the record does not list joins it in its frame
    // as drawn.
    let mut was: HashMap<NodeId, Affine> = drawn.children().into_iter().flatten().map(|c| (c.id, Member::new(c).frame)).collect();
    was.extend(drawn.extras().objects_on_path.iter().flat_map(|on_path| &on_path.members).map(|m| (m.id, m.frame)));
    place(&mut drawn, space.boxes);
    let Some(mut placed) = drawn.extras().objects_on_path.as_deref().cloned() else { return };
    let inverse = space.actual.inverse();
    let moves: HashMap<NodeId, Affine> = placed
        .members
        .iter()
        .filter_map(|m| Some((m.id, m.frame, *was.get(&m.id)?)))
        .filter(|(_, now, was)| now != was)
        .map(|(id, now, was)| (id, inverse * now * was.inverse() * space.actual))
        .collect();
    for child in group.children_mut().into_iter().flatten() {
        if let Some(by) = moves.get(&child.id) {
            Arc::make_mut(child).transform(*by, false);
        }
    }
    placed.transform(inverse, route_in(&drawn, placed.path).zip(route_in(group, placed.path)));
    group.extras_mut().objects_on_path = Some(Box::new(placed));
}

/// The path of the child `guide` of `group`.
fn route_in(group: &Node, guide: NodeId) -> Option<&PathData> {
    group.children()?.iter().find(|c| c.id == guide)?.path_data()
}

/// The objects of `node` that a connector can be attached to, by id. Clipping paths have no ports.
fn add_targets<'a>(node: &'a Node, targets: &mut HashMap<NodeId, &'a Node>) {
    targets.entry(node.id).or_insert(node);
    let clip = node.clipping_path_index();
    for (i, child) in node.children().into_iter().flatten().enumerate() {
        if Some(i) != clip {
            add_targets(child, targets);
        }
    }
}

/// The objects of `targets` whose ports can move when a symbol changes: the instances, and the compound paths
/// with a connector in them. Compound paths whose connectors are attached to one another in a circle are left
/// out, because their routes would never settle, and so are those with a connector to such a circle. The second
/// set holds the ones left out.
fn moving_targets(targets: &HashMap<NodeId, &Node>) -> (HashSet<NodeId>, HashSet<NodeId>) {
    let mut moving = HashSet::new();
    // How many connector ends in a compound path are on compound paths that are not settled yet, and the
    // paths whose connectors are on one, once for each end.
    let mut waits: HashMap<NodeId, usize> = HashMap::new();
    let mut waiting: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    // The settled compound paths, each with whether a connector is in it.
    let mut settled = vec![];
    for (&id, target) in targets {
        match target.kind {
            NodeKind::SymbolInstance { .. } => {
                moving.insert(id);
            }
            NodeKind::Compound { .. } => {
                let (mut wired, mut on_compounds) = (false, 0);
                target.walk(&mut |n| {
                    let Some(connector) = n.extras().connector else { return };
                    wired = true;
                    for binding in [connector.start, connector.end].into_iter().flatten() {
                        if targets.get(&binding.object).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })) {
                            on_compounds += 1;
                            waiting.entry(binding.object).or_default().push(id);
                        }
                    }
                });
                if on_compounds == 0 {
                    settled.push((id, wired));
                } else {
                    waits.insert(id, on_compounds);
                }
            }
            _ => {}
        }
    }
    while let Some((id, wired)) = settled.pop() {
        if wired {
            moving.insert(id);
        }
        for next in waiting.remove(&id).into_iter().flatten() {
            let Some(left) = waits.get_mut(&next) else { continue };
            *left -= 1;
            if *left == 0 {
                settled.push((next, true));
            }
        }
    }
    let held = waits.into_iter().filter(|&(_, left)| left > 0).map(|(id, _)| id).collect();
    (moving, held)
}

/// The route of the connector `node` in stored art. Without `before`, it has a new one when a port that can move
/// is away from its end, or any port when the connector itself moves along a guide. With `before`, it has a new
/// one when such a port or the connector itself was turned since then, unless [`Connector::keep_copied_route`] is
/// set, as on the layers ([`PreparedRoute::change`]). Positions wait for the next pass of [`refresh_stored`],
/// which measures the symbol boxes again.
///
/// A path that differs from its route is no reason by itself: opacity masks and tiles that were turned as a whole
/// hold connectors that are drawn turned without that mark. Ends without a target or on a held target
/// ([`Targets::held`]) stay in place. Returns the route and whether a turn prompted it.
fn moved_route(node: &Node, connector: Connector, targets: &Targets, space: Space, before: Option<&Before>) -> Option<(PathData, bool)> {
    if connector.keep_copied_route && before.is_some() {
        return None;
    }
    let path = node.path_data()?;
    let [a, b] = ends(path)?.map(|end| space.actual * end);
    let placed = targets.moving.contains(&node.id);
    let turned_itself = before.is_some_and(|before| {
        let old = before.objects.get(&node.id).filter(|_| placed).and_then(|old| old.path_data());
        // A move without a turn keeps the shape of the path.
        let turned = |old: &PathData| {
            let by = ends(old).zip(ends(path)).map_or(Vec2::ZERO, |([was, _], [now, _])| now - was);
            !same_path(&old.transformed(Affine::translate(by)), path)
        };
        before.late.contains(&node.id) || old.is_some_and(turned)
    });
    let resolved = |binding: Binding, objects: &HashMap<NodeId, &Node>| {
        let mut target = Cow::Borrowed(*objects.get(&binding.object)?);
        if space.actual != Affine::IDENTITY {
            target.to_mut().transform(space.actual, false);
        }
        binding.resolve_on(&target, space.boxes)
    };
    let attached = |binding: Option<Binding>, at: Point| {
        let binding = binding?;
        let follows = targets.moving.contains(&binding.object);
        let stays = targets.held.contains(&binding.object) && (!follows || targets.holding.contains(&node.id));
        let (port, dir) = resolved(binding, &targets.objects)?;
        let was = before.filter(|_| follows && !stays).and_then(|before| resolved(binding, &before.objects));
        Some(RouteEnd {
            port: if stays { at } else { port },
            dir,
            away: before.is_none() && (placed || follows) && !stays && port.distance(at) >= PLACED_ROUNDING,
            turned: turned_itself || was.is_some_and(|(_, was)| dir != was),
        })
    };
    let (start, end) = (attached(connector.start, a), attached(connector.end, b));
    let any = |is: fn(&RouteEnd) -> bool| [&start, &end].into_iter().flatten().any(is);
    let (away, turned) = (any(|end| end.away), any(|end| end.turned));
    if !away && !turned {
        return None;
    }
    let (a, a_dir) = start.map_or((a, Vec2::ZERO), |end| (end.port, end.dir));
    let (b, b_dir) = end.map_or((b, Vec2::ZERO), |end| (end.port, end.dir));
    let mut route = connector.route.path(a, b, a_dir, b_dir);
    if !away && same_path(&route, &path.transformed(space.actual)) {
        return None;
    }
    if space.actual != Affine::IDENTITY {
        route.transform(space.actual.inverse());
    }
    Some((route, turned))
}

/// An end of a connector in stored art that is attached to an object there.
struct RouteEnd {
    port: Point,
    /// The direction in which the route leaves the port.
    dir: Vec2,
    /// Whether the port can move and is away from the end, checked only without `before`.
    away: bool,
    /// Whether the port, or the connector itself, was turned.
    turned: bool,
}

/// `nodes` with the paths `routes` for the connectors of those ids, and with the connectors in their opacity
/// masks routed again ([`rerouted`]), or left as they are without `masks`. The objects of an Objects on Path
/// group whose path is one of those connectors follow it. `None` when nothing changes.
fn with_routes(
    nodes: &[Arc<Node>],
    routes: &HashMap<NodeId, PathData>,
    space: Space,
    mut masks: Option<&mut ChangedMasks>,
) -> Option<Vec<Arc<Node>>> {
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
            set_route(copy, route.clone());
        }
        if let Some(mask) = node.extras().mask.as_deref()
            && let Some(masks) = masks.as_deref_mut()
            && let Some(art) = masks.changed(&mask.art, |art, masks| rerouted_tree(art, space, masks))
            && let Some(mask) = copy.get_or_insert_with(|| (**node).clone()).extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
        if let Some(children) = node.children()
            && let Some(children) = with_routes(children, routes, space, masks.as_deref_mut())
            && let Some(own) = copy.get_or_insert_with(|| (**node).clone()).children_mut()
        {
            *own = children;
        }
        if let Some(copy) = copy.as_mut()
            && guide_of(copy).is_some_and(|guide| routes.contains_key(&guide))
        {
            place_along(node, copy, space);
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

/// Whether the connector paths `a` and `b` have the same points and handles, but for [`PLACED_ROUNDING`].
fn same_path(a: &PathData, b: &PathData) -> bool {
    let near = |p: Point, q: Point| p.distance(q) < PLACED_ROUNDING;
    let ([a], [b]) = (a.subpaths.as_slice(), b.subpaths.as_slice()) else { return false };
    a.anchors.len() == b.anchors.len()
        && a.anchors.iter().zip(&b.anchors).all(|(a, b)| near(a.p, b.p) && near(a.h_in, b.h_in) && near(a.h_out, b.h_out))
}

fn last_anchor(path: &PathData) -> Option<usize> {
    path.subpaths.first()?.anchors.len().checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;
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
            RouteChange { connector: None, path: Some(new) }.apply(&mut doc, id, &mut selection);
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
}
