//! The routes of connectors in stored art: the art of symbols, graph designs, pattern tiles, brushes and opacity
//! masks, whose objects are not on the layers.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use craft_geom::{Affine, PathData, Point, Vec2};

use super::{Attachment, Binding, Connector, PLACED_ROUNDING, PortFrame};
use crate::dependencies::dependency_order;
use crate::objects_on_path::guide_of;
use crate::{Node, NodeId, NodeKind, SymbolBoxes};

/// How stored art is measured and drawn.
#[derive(Clone, Copy)]
pub struct Space<'s, 'd> {
    pub boxes: &'s SymbolBoxes<'d>,
    /// Scales the art to the size it is drawn at. Routes are made at that size.
    pub actual: Affine,
}

/// An object at the size its art is drawn at, with its port frame.
type Measured<'a> = (Cow<'a, Node>, PortFrame);

/// The objects in one piece of stored art that connectors can be attached to.
struct Objects<'a, 's, 'd> {
    space: Space<'s, 'd>,
    by_id: HashMap<NodeId, &'a Node>,
    /// The objects measured so far, at the size the art is drawn at, each with its port frame.
    frames: RefCell<HashMap<NodeId, Option<Measured<'a>>>>,
}

impl<'a, 's, 'd> Objects<'a, 's, 'd> {
    fn new(roots: &[&'a Node], space: Space<'s, 'd>) -> Self {
        let mut by_id = HashMap::new();
        for &root in roots {
            add_targets(root, &mut by_id);
        }
        Self { space, by_id, frames: RefCell::default() }
    }

    /// The port of each end of a connector and the direction away from the object, at the size the art is drawn
    /// at, as [`super::attach`] finds them on the layers: an automatic end takes the side that suits the other
    /// end, and an outline end its place on the outline. `ends` has each end's binding and the point it is at now.
    fn ports(&self, ends: [(Option<Binding>, Point); 2]) -> [Option<(Point, Vec2)>; 2] {
        for (binding, _) in ends {
            let Some(binding) = binding else { continue };
            if self.frames.borrow().contains_key(&binding.object) {
                continue;
            }
            let measured = self.by_id.get(&binding.object).and_then(|target| {
                let mut target = Cow::Borrowed(*target);
                if self.space.actual != Affine::IDENTITY {
                    target.to_mut().transform(self.space.actual, false);
                }
                let frame = PortFrame::of(&target, self.space.boxes)?;
                Some((target, frame))
            });
            self.frames.borrow_mut().insert(binding.object, measured);
        }
        let frames = self.frames.borrow();
        let [first, second] = ends.map(|(binding, _)| {
            let Some(binding) = binding else { return Vec::new() };
            let Some(Some((target, frame))) = frames.get(&binding.object) else { return Vec::new() };
            frame.choices(target, binding.port)
        });
        super::cheapest([&first, &second], [ends[0].1, ends[1].1]).map(|end| end.map(|end| (end.at, end.direction)))
    }
}

/// Stored art before objects in it were placed along new routes.
pub struct Before<'a, 's, 'd> {
    objects: Objects<'a, 's, 'd>,
    /// The connectors that still need a new route ([`MovedRoutes::late`]).
    late: &'a HashSet<NodeId>,
}

impl<'a, 's, 'd> Before<'a, 's, 'd> {
    /// The stored art `roots` that the routes `found` were found in.
    pub fn new(roots: &[&'a Node], space: Space<'s, 'd>, found: &'a MovedRoutes) -> Self {
        Self { objects: Objects::new(roots, space), late: &found.late }
    }
}

/// The routes that [`Targets::moved_routes`] finds in stored art.
#[derive(Default)]
pub struct MovedRoutes {
    /// The new paths of connectors, by id.
    pub routes: HashMap<NodeId, PathData>,
    /// The waypoints of those that went along with both ends of their connector, to store with its new path.
    pub waypoints: HashMap<NodeId, Vec<Point>>,
    /// Connectors to route again because of a turn that are on a guide with a new route. They are routed after they
    /// are placed on it.
    late: HashSet<NodeId>,
    /// Whether objects are placed along one of the `routes`.
    pub guides: bool,
    /// The number of attached connectors in the art.
    pub wires: usize,
}

/// An end of a connector in stored art that is attached to an object there.
struct RouteEnd {
    port: Point,
    /// The direction in which the route leaves the port.
    dir: Vec2,
    /// Whether the port can move and is away from the end, checked only without the art before.
    away: bool,
    /// Whether the port was turned.
    turned: bool,
}

/// The connectors in one piece of stored art and the objects that they can be attached to.
pub struct Targets<'a, 's, 'd> {
    pub space: Space<'s, 'd>,
    /// The connectors with an attached end.
    wires: Vec<(&'a Node, Connector)>,
    objects: Objects<'a, 's, 'd>,
    guided: Guided,
    /// The connectors that [`Guided::circular`] finds. They keep their paths.
    circular: HashSet<NodeId>,
    /// The objects whose ports can move when a symbol changes.
    moving: HashSet<NodeId>,
    /// The compound paths that [`moving_targets`] leaves out. A connector end on one stays where it is, except that
    /// of a connector outside them on one that moves along a guide.
    held: HashSet<NodeId>,
    /// The connectors in the compound paths `held`.
    holding: HashSet<NodeId>,
}

impl<'a, 's, 'd> Targets<'a, 's, 'd> {
    /// The connectors and objects in the stored art `roots`, its opacity masks left out.
    pub fn new(roots: &[&'a Node], space: Space<'s, 'd>) -> Self {
        let mut wires = vec![];
        for &root in roots {
            root.walk(&mut |node| {
                if let Some(connector) = node.extras().connector
                    && (connector.start.is_some() || connector.end.is_some())
                {
                    wires.push((node, connector));
                }
            });
        }
        let mut guided = Guided::default();
        let attached: &[&'a Node] = if wires.is_empty() { &[] } else { roots };
        for &root in attached {
            guided.add(root, &mut vec![]);
        }
        let objects = Objects::new(attached, space);
        let circular = guided.circular(&wires, &objects.by_id);
        let (mut moving, held) = moving_targets(&objects.by_id);
        moving.extend(guided.0.iter().filter(|(_, guides)| guides.iter().any(|guide| !circular.contains(guide))).map(|(id, _)| *id));
        let mut holding = HashSet::new();
        for target in held.iter().filter_map(|id| objects.by_id.get(id)) {
            target.walk(&mut |n| holding.extend(n.extras().connector.is_some().then_some(n.id)));
        }
        Self { space, wires, objects, guided, circular, moving, held, holding }
    }

    /// The new paths of the connectors that [`Self::moved_route`] routes again, or with `before` of those that
    /// were turned since then. One placed along a connector in the result is left out: it is routed from the
    /// place it gets there.
    pub fn moved_routes(&self, before: Option<&Before>) -> MovedRoutes {
        let mut found: HashMap<_, _> =
            self.wires.iter().filter_map(|(node, connector)| Some((node.id, self.route(node.id, *connector, node.path_data()?, before)?))).collect();
        let follows = |id: &NodeId| self.guided.0.get(id).is_some_and(|guides| guides.iter().any(|guide| found.contains_key(guide)));
        let deferred: Vec<_> = found.keys().copied().filter(follows).collect();
        let mut late = HashSet::new();
        for id in deferred {
            if found.remove(&id).is_some_and(|(_, turned, _)| turned) {
                late.insert(id);
            }
        }
        let mut waypoints = HashMap::new();
        let routes: HashMap<_, _> = found
            .into_iter()
            .map(|(id, (route, _, moved))| {
                waypoints.extend(moved.map(|moved| (id, moved)));
                (id, route)
            })
            .collect();
        let guides = self.guided.0.values().flatten().any(|guide| routes.contains_key(guide));
        MovedRoutes { routes, waypoints, late, guides, wires: self.wires.len() }
    }

    /// The route of the connector `id` with the path `path` when a port that it is attached to on one of the
    /// moving objects is not at its end, or any port when the connector itself moves along a guide. An end
    /// without a target here, or on a held one, stays where it is.
    pub fn moved_route(&self, id: NodeId, connector: Connector, path: &PathData) -> Option<PathData> {
        self.route(id, connector, path, None).map(|(route, ..)| route)
    }

    /// [`Self::moved_route`], or with `before` the route of a connector when it or a port that can move was turned
    /// since then, unless [`Connector::keep_copied_route`] is set, as on the layers. Positions wait for the next
    /// pass without `before`, which measures the symbol boxes again. Returns the route, whether a turn
    /// prompted it, and the waypoints to store with it where they moved: they go along when both ends move
    /// alike, as on the layers.
    ///
    /// A path that differs from its route is no reason by itself: opacity masks and tiles that were turned as a
    /// whole hold connectors that are drawn turned without that mark.
    fn route(&self, id: NodeId, connector: Connector, path: &PathData, before: Option<&Before>) -> Option<(PathData, bool, Option<Vec<Point>>)> {
        if self.circular.contains(&id) || (connector.keep_copied_route && before.is_some()) {
            return None;
        }
        let actual = self.space.actual;
        let at = ends(path)?.map(|end| actual * end);
        let attached = self.attached(id, connector, at, before);
        let any = |is: fn(&RouteEnd) -> bool| attached.iter().flatten().any(is);
        let away = any(|end| end.away);
        let turned = any(|end| end.turned) || (any(|_| true) && before.is_some_and(|before| self.was_turned(id, path, before)));
        if !away && !turned {
            return None;
        }
        let mut waypoints = self.waypoints(id);
        let by = |i: usize| attached[i].as_ref().map_or(Vec2::ZERO, |end| end.port - at[i]);
        let shift = by(0);
        let moved = away && !waypoints.is_empty() && shift != Vec2::ZERO && shift.is_finite() && (by(1) - shift).hypot() < 1e-6;
        if moved {
            waypoints.iter_mut().for_each(|waypoint| *waypoint += shift);
        }
        let mut route = between(connector, at, &attached, &waypoints);
        if !away && same_path(&route, &path.transformed(actual)) {
            return None;
        }
        if actual != Affine::IDENTITY {
            route.transform(actual.inverse());
        }
        let back = actual.inverse();
        Some((route, turned, moved.then(|| waypoints.into_iter().map(|waypoint| back * waypoint).collect())))
    }

    /// [`Self::moved_route`], or the route of a connector that is placed along another one, or attached to an
    /// object that is, between its ports as they are turned now.
    pub fn placed_route(&self, id: NodeId, connector: Connector, path: &PathData) -> Option<PathData> {
        if let Some(route) = self.moved_route(id, connector, path) {
            return Some(route);
        }
        let mut objects = [connector.start, connector.end].into_iter().flatten().map(|binding| binding.object).chain([id]);
        if self.circular.contains(&id) || !objects.any(|id| self.guided.0.contains_key(&id)) {
            return None;
        }
        let actual = self.space.actual;
        let at = ends(path)?.map(|end| actual * end);
        Some(between(connector, at, &self.attached(id, connector, at, None), &self.waypoints(id)).transformed(actual.inverse()))
    }

    /// The waypoints the connector `id` keeps, where they are drawn.
    fn waypoints(&self, id: NodeId) -> Vec<Point> {
        let kept = self.objects.by_id.get(&id).map(|node| node.extras().connector_waypoints.as_slice()).unwrap_or_default();
        kept.iter().map(|waypoint| self.space.actual * *waypoint).collect()
    }

    /// The attached ends of the connector `id`, whose path has its ends at `at`.
    fn attached(&self, id: NodeId, connector: Connector, at: [Point; 2], before: Option<&Before>) -> [Option<RouteEnd>; 2] {
        let ends = [(connector.start, at[0]), (connector.end, at[1])];
        let now = self.objects.ports(ends);
        let was = before.map(|before| before.objects.ports(ends));
        [0, 1].map(|i| self.end(id, ends[i].0?, at[i], now[i], was.map(|was| was[i])))
    }

    /// The end of the connector `id` at `at`, which is attached by `binding`: its port is `now`, and was `was`
    /// before, when there is a before (`None` when there is none).
    fn end(&self, id: NodeId, binding: Binding, at: Point, now: Option<(Point, Vec2)>, was: Option<Option<(Point, Vec2)>>) -> Option<RouteEnd> {
        let follows = self.moving.contains(&binding.object);
        let stays = self.held.contains(&binding.object) && (!follows || self.holding.contains(&id));
        let moves = follows || self.moving.contains(&id);
        let (port, dir) = now?;
        let before = was.is_some();
        let was = was.flatten().filter(|_| follows && !stays);
        Some(RouteEnd {
            port: if stays { at } else { port },
            dir,
            away: !before && moves && !stays && port.distance(at) >= PLACED_ROUNDING,
            turned: was.is_some_and(|(_, was)| dir != was),
        })
    }

    /// Whether the connector `id`, now with the path `path`, was turned since `before`, or still needs a route
    /// because of an earlier turn.
    fn was_turned(&self, id: NodeId, path: &PathData, before: &Before) -> bool {
        if before.late.contains(&id) {
            return true;
        }
        let old = before.objects.by_id.get(&id).filter(|_| self.moving.contains(&id)).and_then(|old| old.path_data());
        // A move without a turn keeps the shape of the path.
        old.is_some_and(|old| {
            let by = ends(old).zip(ends(path)).map_or(Vec2::ZERO, |([was, _], [now, _])| now - was);
            !same_path(&old.transformed(Affine::translate(by)), path)
        })
    }
}

/// The route of `connector` between the ports of its ends `attached`, or `at` for an end that has none, through
/// the `waypoints` it keeps and with its own corner radius.
fn between(connector: Connector, at: [Point; 2], attached: &[Option<RouteEnd>; 2], waypoints: &[Point]) -> PathData {
    let [start, end] = attached;
    let (a, a_dir) = start.as_ref().map_or((at[0], Vec2::ZERO), |end| (end.port, end.dir));
    let (b, b_dir) = end.as_ref().map_or((at[1], Vec2::ZERO), |end| (end.port, end.dir));
    let (from, to) = (Attachment { at: a, direction: a_dir }, Attachment { at: b, direction: b_dir });
    connector.route.path_through(from, to, waypoints, connector.radius)
}

/// Whether the connector paths `a` and `b` have the same points and handles, but for [`PLACED_ROUNDING`].
pub fn same_path(a: &PathData, b: &PathData) -> bool {
    let near = |p: Point, q: Point| p.distance(q) < PLACED_ROUNDING;
    let ([a], [b]) = (a.subpaths.as_slice(), b.subpaths.as_slice()) else { return false };
    a.anchors.len() == b.anchors.len()
        && a.anchors.iter().zip(&b.anchors).all(|(a, b)| near(a.p, b.p) && near(a.h_in, b.h_in) && near(a.h_out, b.h_out))
}

/// The ends of the open path `path`, which has one subpath.
pub fn ends(path: &PathData) -> Option<[Point; 2]> {
    let [part] = path.subpaths.as_slice() else { return None };
    if part.closed || part.anchors.len() < 2 {
        return None;
    }
    Some([part.anchors.first()?.p, part.anchors.last()?.p])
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
        // The objects that each connector is attached to and, after the connectors, the connectors whose routes
        // move each of those objects. Connectors that share an object share its entry.
        let mut before: Vec<Vec<usize>> = vec![vec![]; wires.len()];
        let mut places: HashMap<NodeId, usize> = HashMap::new();
        for (i, (_, connector)) in wires.iter().enumerate() {
            for id in [connector.start, connector.end].into_iter().flatten().map(|binding| binding.object) {
                let place = *places.entry(id).or_insert_with(|| {
                    let mut found: Vec<usize> = index.get(&id).copied().into_iter().collect();
                    found.extend(self.0.get(&id).into_iter().flatten().filter_map(|guide| index.get(guide)));
                    if let Some(target) = objects.get(&id)
                        && matches!(target.kind, NodeKind::Compound { .. })
                    {
                        target.walk(&mut |n| found.extend(index.get(&n.id)));
                    }
                    before.push(found);
                    before.len() - 1
                });
                if let Some(edges) = before.get_mut(i) {
                    edges.push(place);
                }
            }
        }
        let (_, cyclic) = dependency_order(&before);
        wires
            .iter()
            .zip(cyclic)
            .filter(|((node, _), cyclic)| *cyclic && (guides.contains(&node.id) || self.0.contains_key(&node.id)))
            .map(|((node, _), _)| node.id)
            .collect()
    }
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
