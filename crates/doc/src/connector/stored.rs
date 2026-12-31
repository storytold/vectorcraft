//! The routes of connectors in stored art: the art of symbols, graph designs, pattern tiles, brushes and opacity
//! masks, whose objects are not on the layers.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use craft_geom::{Affine, PathData, Point, Vec2};

use super::{Binding, Connector, PLACED_ROUNDING, PortFrame};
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

/// The connectors in one piece of stored art and the objects that they can be attached to.
pub struct Targets<'a, 's, 'd> {
    pub space: Space<'s, 'd>,
    /// The connectors with an attached end.
    wires: Vec<(&'a Node, Connector)>,
    objects: HashMap<NodeId, &'a Node>,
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
    /// The port frames measured so far, at the size the art is drawn at.
    frames: RefCell<HashMap<NodeId, Option<PortFrame>>>,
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
        let mut objects = HashMap::new();
        let mut guided = Guided::default();
        if !wires.is_empty() {
            for &root in roots {
                add_targets(root, &mut objects);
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
        Self { space, wires, objects, guided, circular, moving, held, holding, frames: RefCell::default() }
    }

    /// The new paths of the connectors that [`Self::moved_route`] routes again, by id. One placed along a
    /// connector in the result is left out: it is routed from the place it gets there.
    pub fn moved_routes(&self) -> HashMap<NodeId, PathData> {
        let mut routes: HashMap<_, _> =
            self.wires.iter().filter_map(|(node, connector)| Some((node.id, self.moved_route(node.id, *connector, node.path_data()?)?))).collect();
        let follows = |id: &NodeId| self.guided.0.get(id).is_some_and(|guides| guides.iter().any(|guide| routes.contains_key(guide)));
        let deferred: Vec<_> = routes.keys().copied().filter(follows).collect();
        for id in deferred {
            routes.remove(&id);
        }
        routes
    }

    /// The route of the connector `id` with the path `path` when a port that it is attached to on one of the
    /// moving objects is not at its end, or any port when the connector itself moves along a guide. An end
    /// without a target here, or on a held one, stays where it is.
    pub fn moved_route(&self, id: NodeId, connector: Connector, path: &PathData) -> Option<PathData> {
        if self.circular.contains(&id) {
            return None;
        }
        let actual = self.space.actual;
        let [a, b] = ends(path)?.map(|end| actual * end);
        let placed = self.moving.contains(&id);
        let port = |binding: Option<Binding>, at: Point| {
            let binding = binding?;
            let follows = self.moving.contains(&binding.object);
            let stays = self.held.contains(&binding.object) && (!follows || self.holding.contains(&id));
            let (port, dir) = self.port(binding)?;
            Some(((if stays { at } else { port }, dir), placed || follows))
        };
        let (start, end) = (port(connector.start, a), port(connector.end, b));
        let away =
            |found: Option<((Point, Vec2), bool)>, at: Point| found.is_some_and(|((port, _), moves)| moves && port.distance(at) >= PLACED_ROUNDING);
        if !away(start, a) && !away(end, b) {
            return None;
        }
        let (a, a_dir) = start.map_or((a, Vec2::ZERO), |(port, _)| port);
        let (b, b_dir) = end.map_or((b, Vec2::ZERO), |(port, _)| port);
        let mut path = connector.route.path(a, b, a_dir, b_dir);
        if actual != Affine::IDENTITY {
            path.transform(actual.inverse());
        }
        Some(path)
    }

    /// The port of `binding` and the direction away from the object, at the size the art is drawn at.
    fn port(&self, binding: Binding) -> Option<(Point, Vec2)> {
        let known = self.frames.borrow().get(&binding.object).copied();
        let frame = known.unwrap_or_else(|| {
            let frame = self.objects.get(&binding.object).and_then(|target| {
                let mut target = Cow::Borrowed(*target);
                if self.space.actual != Affine::IDENTITY {
                    target.to_mut().transform(self.space.actual, false);
                }
                PortFrame::of(&target, self.space.boxes)
            });
            self.frames.borrow_mut().insert(binding.object, frame);
            frame
        });
        frame?.resolve(binding.port)
    }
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
