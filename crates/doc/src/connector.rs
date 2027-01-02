//! A connector is a path with optional bindings to ports on other objects.

use std::collections::{HashMap, HashSet};

use craft_geom::{Affine, BezPath, Homography, PathData, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

use crate::{Document, LiveShape, Node, NodeId, NodeKind, SymbolBoxes};

mod stored;

pub use stored::{Before, MovedRoutes, Space, Targets, ends, same_path};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Port {
    Top,
    Right,
    Bottom,
    Left,
    Center,
}

impl Port {
    pub const ALL: [Self; 5] = [Self::Top, Self::Right, Self::Bottom, Self::Left, Self::Center];

    fn direction(self) -> Vec2 {
        match self {
            Self::Top => Vec2::new(0.0, -1.0),
            Self::Right => Vec2::new(1.0, 0.0),
            Self::Bottom => Vec2::new(0.0, 1.0),
            Self::Left => Vec2::new(-1.0, 0.0),
            Self::Center => Vec2::ZERO,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub object: NodeId,
    pub port: Port,
}

impl Binding {
    /// Return the position and outward direction in document coordinates. A port travels with
    /// the shape's local side when the shape or symbol is turned or reflected.
    pub fn resolve(self, doc: &Document, symbols: &SymbolBoxes) -> Option<(Point, Vec2)> {
        PortFrame::new(doc, doc.node(self.object)?, symbols, false)?.resolve(self.port)
    }

    /// Follow an existing link to envelope source art even outside Edit Contents.
    pub fn resolve_existing(self, doc: &Document, symbols: &SymbolBoxes) -> Option<(Point, Vec2)> {
        PortFrame::new(doc, doc.node(self.object)?, symbols, true)?.resolve(self.port)
    }

    /// The position and outward direction of the port on `target`, the bound object in art that is not on
    /// the layers, in the coordinates of that art.
    pub fn resolve_on(self, target: &Node, symbols: &SymbolBoxes) -> Option<(Point, Vec2)> {
        PortFrame::of(target, symbols)?.resolve(self.port)
    }

    /// Resolve the ports on one object, measuring its frame once.
    pub fn on_object(doc: &Document, node: &Node, symbols: &SymbolBoxes) -> impl Iterator<Item = (Self, Point, Vec2)> {
        let object = node.id;
        let frame = PortFrame::new(doc, node, symbols, false);
        Port::ALL.into_iter().filter_map(move |port| {
            let (point, direction) = frame?.resolve(port)?;
            Some((Self { object, port }, point, direction))
        })
    }
}

#[derive(Clone, Copy)]
struct PortFrame {
    geometry: PortGeometry,
    xf: Affine,
    drawn_center: Option<Point>,
    projection: Option<Homography>,
}

#[derive(Clone, Copy)]
enum PortGeometry {
    Bounds(Rect),
    /// Offsets expressed as fractions of the current segment, measured from its midpoint.
    FlattenedSegment {
        center: Point,
        segment: Vec2,
        side_fractions: Vec2,
    },
    /// A segment saved without its pre-flattening local size.
    LegacySegment(Point, Point),
}

impl PortFrame {
    fn new(doc: &Document, node: &Node, symbols: &SymbolBoxes, existing: bool) -> Option<Self> {
        let frame = Self::of(node, symbols)?;
        // Hidden envelope sources are unavailable for new links. Compound and imported
        // clipping masks may have no path-level clipping flag.
        if doc.ancestry(node.id).is_some_and(|chain| {
            chain.windows(2).any(|pair| {
                doc.node(pair[0]).is_some_and(|parent| {
                    !existing && matches!(parent.kind, NodeKind::Envelope { editing: false, .. })
                        || parent.clipping_path().is_some_and(|mask| mask.id == pair[1])
                })
            })
        }) {
            return None;
        }
        Some(frame)
    }

    /// The frame of `node` by itself, wherever it is.
    fn of(node: &Node, symbols: &SymbolBoxes) -> Option<Self> {
        if node.extras().connector.is_some()
            || node.is_ruler_guide()
            || matches!(node.kind, NodeKind::Path { guide: true, .. } | NodeKind::Path { clipping: true, .. })
        {
            return None;
        }
        let live = node.live_shape();
        let (geometry, xf) = match (&node.kind, live) {
            (_, Some(LiveShape::Rectangle { w, h, xf, .. } | LiveShape::Ellipse { w, h, xf, .. })) => {
                (PortGeometry::Bounds(Rect::new(0.0, 0.0, *w, *h)), *xf)
            }
            (_, Some(shape @ (LiveShape::Polygon { xf, .. } | LiveShape::Star { xf, .. }))) => {
                let inverse = xf.inverse();
                let path = if inverse.as_coeffs().into_iter().all(f64::is_finite) {
                    node.path_data()?.transformed(inverse)
                } else {
                    // A flattened shape has no inverse. Regenerate its local path and place the ports with the same transform.
                    let mut local = shape.clone();
                    let (LiveShape::Polygon { xf, .. } | LiveShape::Star { xf, .. }) = &mut local else { return None };
                    *xf = Affine::IDENTITY;
                    local.to_path()
                };
                (PortGeometry::Bounds(path.bounds()?), *xf)
            }
            (NodeKind::SymbolInstance { symbol, xf }, _) => {
                let (bounds, axes) = symbols.placed_box(node, symbol, *xf)?;
                (PortGeometry::Bounds(bounds), axes)
            }
            (NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }, _) => path_port_frame(node, symbols)?,
            _ => return None,
        };
        Some(Self { geometry, xf, drawn_center: live.and_then(LiveShape::center), projection: node.projection() })
    }

    fn resolve(self, port: Port) -> Option<(Point, Vec2)> {
        let Self { geometry, xf, drawn_center, projection } = self;
        let direction = port.direction();
        let flat_direction = transform_direction(xf, direction);
        let position = match geometry {
            PortGeometry::Bounds(bounds) if port == Port::Center => drawn_center.unwrap_or(xf * bounds.center()),
            PortGeometry::Bounds(bounds) => {
                xf * (bounds.center() + Vec2::new(bounds.width() * direction.x / 2.0, bounds.height() * direction.y / 2.0))
            }
            PortGeometry::FlattenedSegment { center, segment, side_fractions } => center + segment * side_fractions.dot(direction),
            // Older frames do not have enough information to recover the original offsets.
            PortGeometry::LegacySegment(a, b) => {
                let along = (b - a).dot(flat_direction);
                if along > 0.0 {
                    b
                } else if along < 0.0 {
                    a
                } else {
                    a.midpoint(b)
                }
            }
        };
        let (position, direction) = match projection {
            Some(h) => {
                let projected = h.apply(position)?;
                let tangent = h.affine_at(position).map_or(Vec2::ZERO, |local| transform_direction(local, flat_direction));
                (projected, tangent)
            }
            None => (position, flat_direction),
        };
        let len = direction.hypot();
        position.is_finite().then_some((position, if len.is_finite() && len > 0.0 { direction / len } else { Vec2::ZERO }))
    }
}

fn path_port_frame(node: &Node, symbols: &SymbolBoxes) -> Option<(PortGeometry, Affine)> {
    let xf = node.extras().port_frame.unwrap_or_else(|| node.box_port_frame());
    if !xf.is_finite() {
        return None;
    }
    let inverse = xf.inverse();
    let local_delta = node.extras().port_segment_delta;
    if local_delta.is_none() && inverse.is_finite() {
        let bounds = if xf == Affine::IDENTITY { node.geometric_bounds_with(symbols)? } else { node.bounds_in(symbols, inverse, false)? };
        return Some((PortGeometry::Bounds(bounds), xf));
    }
    // Expand can remove the live-shape marker while keeping the same segment and port frame.
    let (a, b) = straight_segment(node)?;
    let geometry = local_delta.and_then(|delta| flattened_segment(a, b, xf, delta)).unwrap_or(PortGeometry::LegacySegment(a, b));
    Some((geometry, xf))
}

fn flattened_segment(a: Point, b: Point, xf: Affine, local_delta: Vec2) -> Option<PortGeometry> {
    let transformed = transform_direction(xf, local_delta);
    let length = transformed.hypot();
    if length == 0.0 || !length.is_finite() {
        return None;
    }
    let axis = transformed / length;
    let x = transform_direction(xf, Vec2::new(local_delta.x.abs() / 2.0, 0.0)).dot(axis) / length;
    let y = transform_direction(xf, Vec2::new(0.0, local_delta.y.abs() / 2.0)).dot(axis) / length;
    // The saved delta runs from the first anchor to the last. Its order changes only
    // when the subpath is reversed, so geometric edits cannot swap the port endpoints.
    let segment = b - a;
    let side_fractions = Vec2::new(x, y);
    side_fractions.is_finite().then_some(PortGeometry::FlattenedSegment { center: a.midpoint(b), segment, side_fractions })
}

fn straight_segment(node: &Node) -> Option<(Point, Point)> {
    let [part] = node.path_data()?.subpaths.as_slice() else { return None };
    if part.closed || part.anchors.len() < 2 {
        return None;
    }
    let (a, b) = (part.anchors.first()?.p, part.anchors.last()?.p);
    let length = (b - a).hypot();
    if !a.is_finite() || !b.is_finite() || !length.is_finite() || length == 0.0 || !(0..part.segment_count()).all(|i| part.segment_is_line(i)) {
        return None;
    }
    if part.anchors.len() > 2 {
        let axis = (b - a) / length;
        // Interpolation and affine transforms can round a collinear point off the line.
        let scale = length.max(a.x.abs()).max(a.y.abs()).max(b.x.abs()).max(b.y.abs());
        let tolerance = 16.0 * f64::EPSILON * scale;
        let mut along = 0.0;
        for anchor in part.anchors.iter().skip(1).take(part.anchors.len() - 2) {
            let offset = anchor.p - a;
            let next = offset.dot(axis);
            if !(offset.is_finite() && offset.cross(axis).abs() <= tolerance && next >= along - tolerance && next <= length + tolerance) {
                return None;
            }
            along = next.max(along);
        }
    }
    Some((a, b))
}

/// Measure the local dimensions before a rank-deficient transform makes them unrecoverable.
pub(crate) fn port_segment_delta(node: &Node, frame: Affine) -> Option<Vec2> {
    let (a, b) = straight_segment(node)?;
    let delta = transform_direction(frame.inverse(), b - a);
    delta.is_finite().then_some(delta)
}

fn transform_direction(xf: Affine, v: Vec2) -> Vec2 {
    let [xx, yx, xy, yy, _, _] = xf.as_coeffs();
    Vec2::new(xx * v.x + xy * v.y, yx * v.x + yy * v.y)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Route {
    #[default]
    Straight,
    Curved,
    Elbow,
}

impl Route {
    pub fn path(self, a: Point, b: Point, a_dir: Vec2, b_dir: Vec2) -> PathData {
        let mut path = BezPath::new();
        path.move_to(a);
        match self {
            Self::Straight => path.line_to(b),
            Self::Curved => {
                let extent = a.distance(b) / 3.0;
                let side = if b.x > a.x || (b.x == a.x && b.y >= a.y) { Vec2::new(1.0, 0.0) } else { Vec2::new(-1.0, 0.0) };
                let a_dir = if a_dir == Vec2::ZERO { side } else { a_dir };
                let b_dir = if b_dir == Vec2::ZERO { -side } else { b_dir };
                path.curve_to(a + a_dir * extent, b + b_dir * extent, b);
            }
            Self::Elbow => {
                let a_vertical = a_dir.y.abs() > a_dir.x.abs();
                let b_vertical = b_dir.y.abs() > b_dir.x.abs();
                if a_vertical && b_vertical {
                    let y = (a.y + b.y) / 2.0;
                    path.line_to(Point::new(a.x, y));
                    path.line_to(Point::new(b.x, y));
                } else if a_vertical {
                    path.line_to(Point::new(a.x, b.y));
                } else if b_vertical {
                    path.line_to(Point::new(b.x, a.y));
                } else {
                    let x = (a.x + b.x) / 2.0;
                    path.line_to(Point::new(x, a.y));
                    path.line_to(Point::new(x, b.y));
                }
                path.line_to(b);
            }
        }
        PathData::from_bezpath(&path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Connector {
    pub route: Route,
    pub start: Option<Binding>,
    pub end: Option<Binding>,
    /// A copy that lost one link, or came from a placed file or a symbol instance, keeps its path
    /// until a port moves away from its end or an endpoint is edited. An edit clears it for a copy
    /// attached at both ends whose path is the route between its ports.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_copied_route: bool,
}

impl Node {
    /// Sets [`Connector::keep_copied_route`] for the attached connectors in this art, a copy that is
    /// placed by a transform: a turned elbow route keeps its slant.
    pub fn keep_connector_routes(&mut self) {
        if let Some(connector) = self.extras_if_any().and_then(|extras| extras.connector.as_mut()) {
            connector.keep_copied_route = connector.start.is_some() || connector.end.is_some();
        }
        for child in self.children_mut().into_iter().flatten() {
            std::sync::Arc::make_mut(child).keep_connector_routes();
        }
    }

    /// Detaches the connectors in this art from the objects `gone`. One that stays attached at its other end keeps
    /// its path ([`Connector::keep_copied_route`]).
    pub fn detach_connectors_from(&mut self, gone: &HashSet<NodeId>) {
        let bound = |end: Option<Binding>| end.is_some_and(|b| gone.contains(&b.object));
        if self.extras_if_any().and_then(|extras| extras.connector).is_some_and(|c| bound(c.start) || bound(c.end))
            && let Some(connector) = &mut self.extras_mut().connector
        {
            connector.start = connector.start.filter(|b| !gone.contains(&b.object));
            connector.end = connector.end.filter(|b| !gone.contains(&b.object));
            connector.keep_copied_route = connector.start.is_some() || connector.end.is_some();
        }
        for child in self.children_mut().into_iter().flatten() {
            std::sync::Arc::make_mut(child).detach_connectors_from(gone);
        }
    }

    /// Moves the ends of the paths that `moves` lists, each with the handle beside it, by those offsets: the start
    /// and the end. Two equal offsets move the whole path. Placed gradients go with the bounds of the path, and one
    /// that is fitted to them stays fitted.
    fn move_path_ends(&mut self, moves: &HashMap<NodeId, [Vec2; 2]>) {
        if let Some(&[start, end]) = moves.get(&self.id) {
            let before = if self.appearance.has_positioned_gradient() { self.geometric_bounds() } else { None };
            if let Some(part) = self.path_data_mut().and_then(|path| path.subpaths.first_mut()) {
                let last = part.anchors.len().saturating_sub(1);
                for (i, a) in part.anchors.iter_mut().enumerate() {
                    let by = if i == last { end } else { start };
                    (a.p, a.h_in, a.h_out) = (a.p + by, a.h_in + by, a.h_out + by);
                }
            }
            if let Some(from) = before
                && let Some(to) = self.geometric_bounds()
            {
                self.appearance.refit_gradients(from, to);
            }
        }
        for child in self.children_mut().into_iter().flatten() {
            std::sync::Arc::make_mut(child).move_path_ends(moves);
        }
    }
}

/// The transform that places a copy rounds its ports and its path apart by less than this, in points.
pub const PLACED_ROUNDING: f64 = 1e-6;

impl Document {
    /// Checks each connector end in `art` against its target in `art` or, if absent there, in the
    /// document. For a group target in `art`, attaches the end to the first descendant in paint order,
    /// clipping paths left out, whose port of the same kind is within [`PLACED_ROUNDING`]. Detaches ends
    /// with no matching port.
    /// The connectors keep their paths. `art` is outside the document, and this skips opacity masks.
    pub fn release_moved_connector_ends(&self, art: &mut Node) {
        let mut wires = vec![];
        art.walk(&mut |n| {
            if let Some(connector) = n.extras().connector
                && (connector.start.is_some() || connector.end.is_some())
            {
                wires.push((n, connector));
            }
        });
        if wires.is_empty() {
            return;
        }
        let mut held: HashMap<_, _> = wires
            .iter()
            .flat_map(|(_, connector)| [connector.start, connector.end].into_iter().flatten())
            .map(|binding| (binding.object, None))
            .collect();
        art.walk(&mut |n| {
            if let Some(target) = held.get_mut(&n.id) {
                *target = Some(n);
            }
        });
        let boxes = self.symbol_boxes();
        let group_ports: HashMap<_, _> = held.values().flatten().filter_map(|target| group_port_frames(target, &boxes)).collect();
        let at = |binding: Binding, end: Option<Point>| {
            let end = end?;
            let matches = |frame: PortFrame| frame.resolve(binding.port).is_some_and(|(port, _)| port.distance(end) < PLACED_ROUNDING);
            if let Some(frames) = group_ports.get(&binding.object) {
                return frames.iter().find_map(|&(object, frame)| matches(frame).then_some(Binding { object, ..binding }));
            }
            let target = held.get(&binding.object).copied().flatten().or_else(|| self.node(binding.object))?;
            matches(PortFrame::of(target, &boxes)?).then_some(binding)
        };
        let mut kept = HashMap::new();
        for (n, mut connector) in wires {
            let part = n.path_data().and_then(|path| path.subpaths.first());
            connector.start = connector.start.and_then(|b| at(b, part.and_then(|p| p.anchors.first()).map(|a| a.p)));
            connector.end = connector.end.and_then(|b| at(b, part.and_then(|p| p.anchors.last()).map(|a| a.p)));
            connector.keep_copied_route = connector.start.is_some() || connector.end.is_some();
            kept.insert(n.id, connector);
        }
        put_connectors(art, &kept);
    }

    /// Moves the ends of the connectors in `art` that keep a copied path to the ports that they are attached to,
    /// after the objects with those ports moved a little, as a snap to the pixel grid moves them. An end that is not
    /// attached goes with the other one. A path with more than two anchors whose ends would move apart stays, for the
    /// next edit to route it again. `art` is outside the document, and this skips opacity masks.
    pub fn move_copied_routes_to_ports(&self, art: &mut Node) {
        let mut wires = vec![];
        art.walk(&mut |n| {
            if let Some(connector) = n.extras().connector.filter(|connector| connector.keep_copied_route)
                && let Some(path) = n.path_data()
                && let Some(ends) = ends(path)
            {
                wires.push((n.id, connector, ends, path.subpaths[0].anchors.len()));
            }
        });
        if wires.is_empty() {
            return;
        }
        let bindings = wires.iter().flat_map(|(_, connector, ..)| [connector.start, connector.end].into_iter().flatten());
        let mut held: HashMap<_, _> = bindings.map(|binding| (binding.object, None)).collect();
        art.walk(&mut |n| {
            if let Some(target) = held.get_mut(&n.id) {
                *target = Some(n);
            }
        });
        let boxes = self.symbol_boxes();
        let offset = |binding: Option<Binding>, end: Point| {
            let binding = binding?;
            let target = held.get(&binding.object).copied().flatten().or_else(|| self.node(binding.object))?;
            Some(binding.resolve_on(target, &boxes)?.0 - end)
        };
        let mut moves = HashMap::new();
        for (id, connector, [a, b], anchors) in wires {
            let (start, end) = (offset(connector.start, a), offset(connector.end, b));
            let Some((start, end)) = start.or(end).zip(end.or(start)) else { continue };
            let apart = (start - end).hypot() >= PLACED_ROUNDING;
            if start.hypot().max(end.hypot()) >= PLACED_ROUNDING && (anchors == 2 || !apart) {
                moves.insert(id, [start, end]);
            }
        }
        if !moves.is_empty() {
            art.move_path_ends(&moves);
        }
    }
}

/// Measures the port frames of a group's descendants in paint order, without those of clipping paths.
fn group_port_frames(group: &Node, boxes: &SymbolBoxes) -> Option<(NodeId, Vec<(NodeId, PortFrame)>)> {
    if !matches!(group.kind, NodeKind::Group { .. }) {
        return None;
    }
    let mut frames = vec![];
    add_port_frames_inside(group, boxes, &mut frames);
    Some((group.id, frames))
}

/// Adds the port frames of the descendants of `n` to `frames`. A clipping path, with all in it, has no
/// ports to attach to, also when it is a compound path or has no mark of its own ([`PortFrame::new`]).
fn add_port_frames_inside(n: &Node, boxes: &SymbolBoxes, frames: &mut Vec<(NodeId, PortFrame)>) {
    let clip = n.clipping_path_index();
    for (i, child) in n.children().into_iter().flatten().enumerate() {
        if Some(i) != clip {
            frames.extend(PortFrame::of(child, boxes).map(|frame| (child.id, frame)));
            add_port_frames_inside(child, boxes, frames);
        }
    }
}

/// Gives the objects of `n` the connectors that `kept` has for their ids.
fn put_connectors(n: &mut Node, kept: &HashMap<NodeId, Connector>) {
    if let Some(connector) = kept.get(&n.id) {
        n.extras_mut().connector = Some(*connector);
    }
    for child in n.children_mut().into_iter().flatten() {
        put_connectors(std::sync::Arc::make_mut(child), kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, Node};

    #[test]
    fn revision_projected_symbol_ports_and_invalid_projection() {
        use crate::{PerspectiveAttachment, Symbol};
        use craft_geom::Homography;
        use std::sync::Arc;
        let mut doc = Document::new(500.0, 500.0);
        let art = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::default_art());
        doc.symbols.push(Symbol { name: "S".into(), dynamic: false, art: Arc::new(art) });
        let xf = Affine::translate((80.0, 90.0)) * Affine::rotate(0.3);
        let mut node = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
        let h = Homography([[1.0, 0.2, 30.0], [0.1, 1.0, 20.0], [0.002, 0.001, 1.0]]);
        node.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection: Some(h.to_array()), ..PerspectiveAttachment::default() }));
        let id = doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let binding = Binding { object: id, port: Port::Right };
        let flat = xf * Point::new(40.0, 10.0);
        let (at, dir) = binding.resolve(&doc, &doc.symbol_boxes()).unwrap();
        assert!(at.distance(h.apply(flat).unwrap()) < 1e-8);
        let expected = h.apply(xf * Point::new(41.0, 10.0)).unwrap() - at;
        assert!((dir - expected / expected.hypot()).hypot() < 1e-8);
        doc.node_mut(id).unwrap().extras_mut().perspective.as_mut().unwrap().editing = true;
        assert!(binding.resolve(&doc, &doc.symbol_boxes()).unwrap().0.distance(flat) < 1e-8);
        let mut extras = doc.node_mut(id).unwrap().extras_mut();
        let attachment = extras.perspective.as_mut().unwrap();
        attachment.editing = false;
        attachment.projection = Some(Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, -flat.x]]).to_array());
        drop(extras);
        assert!(binding.resolve(&doc, &doc.symbol_boxes()).is_none());
    }

    #[test]
    fn projected_port_direction_stays_finite_at_the_horizon() {
        let frame = PortFrame {
            geometry: PortGeometry::Bounds(Rect::new(0.0, 0.0, 40.0, 20.0)),
            xf: Affine::IDENTITY,
            drawn_center: None,
            projection: Some(Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 40.5]])),
        };
        let (at, dir) = frame.resolve(Port::Right).expect("the port is in front of the horizon");
        assert_eq!(at, Point::new(80.0, 20.0));
        let expected = Vec2::new(40.5, 10.0);
        assert!((dir - expected / expected.hypot()).hypot() < 1e-9);
        assert_eq!(frame.resolve(Port::Center).unwrap().1, Vec2::ZERO);
        let beyond = PortFrame { geometry: PortGeometry::Bounds(Rect::new(0.0, 0.0, 41.0, 20.0)), ..frame };
        assert!(beyond.resolve(Port::Right).is_none());
        let steep = PortFrame {
            geometry: PortGeometry::Bounds(Rect::new(0.0, 0.0, 1e-10, 1.0)),
            projection: Some(Homography([[1e302, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1e-8]])),
            ..frame
        };
        let (at, dir) = steep.resolve(Port::Right).expect("a finite point survives an unrepresentable tangent");
        assert!(at.is_finite());
        assert_eq!(dir, Vec2::ZERO);
    }

    #[test]
    fn live_line_ports_follow_a_reflection() {
        let mut doc = Document::new(500.0, 500.0);
        let a = Point::new(100.0, 40.0);
        let b = Point::new(140.0, 40.0);
        let object = insert_live(&mut doc, LiveShape::Line { a, b });
        let left = Binding { object, port: Port::Left };
        assert_eq!(left.resolve(&doc, &doc.symbol_boxes()), Some((a, Vec2::new(-1.0, 0.0))));
        doc.node_mut(object).unwrap().transform(Affine::translate((240.0, 0.0)) * Affine::scale_non_uniform(-1.0, 1.0), false);
        let symbols = doc.symbol_boxes();
        assert_eq!(left.resolve(&doc, &symbols), Some((b, Vec2::new(1.0, 0.0))));
        assert_eq!(Binding { object, port: Port::Right }.resolve(&doc, &symbols), Some((a, Vec2::new(-1.0, 0.0))));
    }

    #[test]
    fn live_line_ports_survive_axis_flattening() {
        let mut doc = Document::new(500.0, 500.0);
        let object = insert_live(&mut doc, LiveShape::Line { a: Point::new(100.0, 20.0), b: Point::new(140.0, 20.0) });
        let right = Binding { object, port: Port::Right };
        let flatten = Affine::new([2.0, 0.0, 0.0, 0.0, 0.0, 40.0]);
        doc.node_mut(object).unwrap().transform(flatten, false);
        let symbols = doc.symbol_boxes();
        let expected = Some((Point::new(280.0, 40.0), Vec2::new(1.0, 0.0)));
        assert_eq!(right.resolve_existing(&doc, &symbols), expected);
        assert_eq!(right.resolve(&doc, &symbols), expected);
        let top = Binding { object, port: Port::Top };
        assert_eq!(top.resolve(&doc, &symbols), Some((Point::new(240.0, 40.0), Vec2::ZERO)));

        doc.node_mut(object).unwrap().transform(Affine::scale_non_uniform(0.0, 1.0), false);
        assert!(right.resolve_existing(&doc, &doc.symbol_boxes()).is_none());
    }

    #[test]
    fn revision_live_corners_keep_reflected_port_frame() {
        let mut doc = Document::new(500.0, 500.0);
        let mut n = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::default_art());
        let reflect = Affine::scale_non_uniform(-1.0, 1.0);
        n.transform(reflect, false);
        let base = n.path_data().unwrap().clone();
        if let NodeKind::Path { live, .. } = &mut n.kind {
            *live = Some(Box::new(LiveShape::Path { base, radii: vec![], kinds: vec![], radii_relative: false }));
        }
        let turn = Affine::rotate(std::f64::consts::FRAC_PI_2);
        n.transform(turn, false);
        let id = doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
        let (at, dir) = Binding { object: id, port: Port::Right }.resolve(&doc, &doc.symbol_boxes()).unwrap();
        assert!(at.distance(turn * reflect * Point::new(40.0, 10.0)) < 1e-8);
        assert!((dir - Vec2::new(0.0, -1.0)).hypot() < 1e-8);
    }

    #[test]
    fn revision_art_copy_remaps_internal_and_drops_external_bindings() {
        use std::sync::Arc;
        let mut doc = Document::new(500.0, 500.0);
        let target = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::default_art());
        let mut wire =
            Node::path(doc.alloc_id(), Route::Straight.path(Point::ZERO, Point::new(40.0, 10.0), Vec2::ZERO, Vec2::ZERO), Appearance::default_art());
        wire.extras_mut().connector = Some(Connector {
            route: Route::Straight,
            start: Some(Binding { object: NodeId(999999), port: Port::Top }),
            end: Some(Binding { object: target.id, port: Port::Right }),
            keep_copied_route: false,
        });
        let group = Node::group(doc.alloc_id(), vec![Arc::new(target), Arc::new(wire)]);
        assert!(doc.reid(&group).children().unwrap()[1].extras().connector.is_none());
        let copy = doc.reid_with_connectors(&group);
        let ch = copy.children().unwrap();
        let c = ch[1].extras().connector.unwrap();
        assert!(c.start.is_none());
        assert_eq!(c.end.unwrap().object, ch[0].id);
        assert_ne!(ch[0].id, group.children().unwrap()[0].id);
        assert!(doc.connectors);
    }

    #[test]
    fn a_copy_attached_at_both_ends_keeps_its_drawn_route_only_when_the_source_does() {
        use std::sync::Arc;
        for kept in [false, true] {
            let mut doc = Document::new(500.0, 500.0);
            let shape = |x: f64| craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 20.0));
            let a = Node::path(doc.alloc_id(), shape(0.0), Appearance::default_art());
            let b = Node::path(doc.alloc_id(), shape(100.0), Appearance::default_art());
            let line = Route::Straight.path(Point::new(40.0, 10.0), Point::new(100.0, 10.0), Vec2::ZERO, Vec2::ZERO);
            let mut wire = Node::path(doc.alloc_id(), line, Appearance::default_art());
            wire.extras_mut().connector = Some(Connector {
                route: Route::Straight,
                start: Some(Binding { object: a.id, port: Port::Right }),
                end: Some(Binding { object: b.id, port: Port::Left }),
                keep_copied_route: kept,
            });
            let copies = doc.reid_connector_parts(&[Arc::new(a), Arc::new(b), Arc::new(wire)]);
            let copied = copies[2].extras().connector.unwrap();
            assert_eq!([copied.start, copied.end].map(|end| end.map(|end| end.object)), [Some(copies[0].id), Some(copies[1].id)]);
            assert_eq!(copied.keep_copied_route, kept);
        }
    }

    /// Two rectangles joined by a straight connector, starting at horizontal position `x`.
    fn joined(doc: &mut Document, x: f64) -> Vec<std::sync::Arc<Node>> {
        let square = |x: f64| craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 20.0));
        let a = Node::path(doc.alloc_id(), square(x), Appearance::default_art());
        let b = Node::path(doc.alloc_id(), square(x + 100.0), Appearance::default_art());
        let line = Route::Straight.path(Point::new(x + 40.0, 10.0), Point::new(x + 100.0, 10.0), Vec2::ZERO, Vec2::ZERO);
        let mut wire = Node::path(doc.alloc_id(), line, Appearance::default_art());
        wire.extras_mut().connector = Some(Connector {
            route: Route::Straight,
            start: Some(Binding { object: a.id, port: Port::Right }),
            end: Some(Binding { object: b.id, port: Port::Left }),
            keep_copied_route: false,
        });
        [a, b, wire].into_iter().map(std::sync::Arc::new).collect()
    }

    /// `parts` are the art of [`joined`], its connector attached to both squares.
    fn assert_joined(parts: &[std::sync::Arc<Node>]) {
        let connector = parts[2].extras().connector.unwrap();
        assert_eq!([connector.start, connector.end].map(|end| end.map(|end| end.object)), [Some(parts[0].id), Some(parts[1].id)]);
    }

    /// The same art twice, in a group each and next to each other: after the second copy got IDs of its
    /// own, and in a drawn copy of it all, each connector goes with its own squares.
    #[test]
    fn repeated_art_keeps_each_connector_with_its_own_copy() {
        use std::sync::Arc;
        for grouped in [false, true] {
            let mut doc = Document::new(500.0, 500.0);
            let first = joined(&mut doc, 0.0);
            let mut second = first.clone();
            second.iter_mut().for_each(|n| Arc::make_mut(n).transform(Affine::translate((200.0, 0.0)), false));
            let children =
                if grouped { [first, second].map(|art| Arc::new(Node::group(doc.alloc_id(), art))).to_vec() } else { [first, second].concat() };
            let mut art = Node::group(doc.alloc_id(), children);
            let copies = |art: &Node| -> Vec<Arc<Node>> {
                let children = art.children().unwrap();
                if grouped { children.iter().flat_map(|group| group.children().unwrap().clone()).collect() } else { children.clone() }
            };

            let drawn = copies(&doc.reid_drawn(art.clone()));
            assert_eq!(drawn.len(), 6);
            assert_ne!(drawn[0].id, drawn[3].id);
            assert_ne!(drawn[1].id, drawn[4].id);
            drawn.chunks(3).for_each(assert_joined);

            doc.with_connectors_kept(&mut art, |doc, art| {
                let children = art.children_mut().unwrap();
                let repeated = if grouped { Arc::make_mut(&mut children[1]).children_mut().unwrap().as_mut_slice() } else { &mut children[3..] };
                repeated.iter_mut().for_each(|n| Arc::make_mut(n).id = doc.alloc_id());
            });
            let kept = copies(&art);
            assert_ne!(kept[0].id, kept[3].id);
            kept.chunks(3).for_each(assert_joined);
        }
    }

    /// The curve that a copied connector keeps goes with its ports when these move a little: the whole curve when they
    /// move alike or only one end is attached, and otherwise each end with its handle. The gradient that is fitted to
    /// its stroke is fitted to the stroke of the moved curve.
    #[test]
    fn a_kept_route_follows_its_ports() {
        use std::sync::Arc;
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, Paint};

        const WEIGHT: f64 = 2.0;
        let fit = |wire: &Node| {
            let bounds = wire.geometric_bounds().unwrap().inflate(WEIGHT / 2.0, WEIGHT / 2.0);
            GradientGeom { aspect: 0.5, ..GradientGeom::fit(GradientKind::Radial, bounds, 0.0) }
        };
        let (left, right) = (Vec2::new(0.25, -0.5), Vec2::new(-0.25, 0.5));
        let cases = [
            ("neither port moves", [Vec2::ZERO; 2], true, [Vec2::ZERO; 2]),
            ("both move alike", [left, left], true, [left, left]),
            ("each moves its own way", [left, right], true, [left, right]),
            ("the end is loose", [left, right], false, [left, left]),
        ];
        for (what, moved, attached, want) in cases {
            let mut doc = Document::new(500.0, 500.0);
            let mut parts = joined(&mut doc, 0.0);
            let wire = Arc::make_mut(&mut parts[2]);
            let anchors = &mut wire.path_data_mut().unwrap().subpaths[0].anchors;
            (anchors[0].h_out, anchors[1].h_in) = (Point::new(70.0, 40.0), Point::new(80.0, -20.0));
            let mut expected = anchors.clone();
            let mut glow = GradientPaint::new(Gradient { kind: GradientKind::Radial, ..Gradient::default() });
            glow.geom = Some(fit(wire));
            wire.appearance = Appearance::basic(Paint::None, Paint::Gradient(Box::new(glow)), WEIGHT).into();
            for (a, by) in expected.iter_mut().zip(want) {
                (a.p, a.h_in, a.h_out) = (a.p + by, a.h_in + by, a.h_out + by);
            }
            {
                let mut extras = wire.extras_mut();
                let connector = extras.connector.as_mut().unwrap();
                connector.keep_copied_route = true;
                connector.end = connector.end.filter(|_| attached);
            }
            for (part, by) in parts.iter_mut().zip(moved) {
                Arc::make_mut(part).transform(Affine::translate(by), false);
            }
            let mut art = Node::group(doc.alloc_id(), parts);
            doc.move_copied_routes_to_ports(&mut art);
            let wire = &art.children().unwrap()[2];
            let points = wire.path_data().unwrap().subpaths[0].anchors.clone();
            let near = |a: Point, b: Point| a.distance(b) < 1e-9;
            let alike = points.iter().zip(&expected).all(|(a, b)| near(a.p, b.p) && near(a.h_in, b.h_in) && near(a.h_out, b.h_out));
            assert!(alike && points.len() == expected.len(), "{what}: {points:?}, not {expected:?}");
            let Paint::Gradient(glow) = wire.appearance.stroke_paint() else { panic!("{what}: a gradient stroke") };
            let (lies, fitted) = (glow.geom.expect("a placed gradient"), fit(wire));
            let same = near(lies.start, fitted.start) && near(lies.end, fitted.end) && (lies.aspect - fitted.aspect).abs() < 1e-9;
            assert!(same, "{what}: {lies:?}, not {fitted:?}");
        }
    }

    /// A drawn copy keeps the end whose port is there and detaches the one whose object the art moved.
    #[test]
    fn a_drawn_copy_detaches_an_end_away_from_its_port() {
        let mut doc = Document::new(500.0, 500.0);
        let mut art = joined(&mut doc, 0.0);
        std::sync::Arc::make_mut(&mut art[1]).transform(Affine::translate((0.0, 30.0)), false);
        let copy = doc.reid_drawn_with_connectors(Node::group(NodeId(0), art), NodeId(777));
        assert_eq!(copy.id, NodeId(777));
        let copies = copy.children().unwrap();
        let connector = copies[2].extras().connector.unwrap();
        assert_eq!(connector.start.map(|end| end.object), Some(copies[0].id));
        assert_eq!((connector.end, connector.keep_copied_route), (None, true));
    }

    #[test]
    fn a_group_target_uses_the_first_matching_port_in_paint_order() {
        use std::sync::Arc;

        let mut doc = Document::new(500.0, 500.0);
        let mut parts = joined(&mut doc, 0.0);
        let target = parts[0].id;
        let children = [2.0, 0.5, 0.0].map(|offset| {
            let mut child = doc.reid(&parts[0]);
            child.transform(Affine::translate((offset * PLACED_ROUNDING, 0.0)), false);
            Arc::new(child)
        });
        let first_match = children[1].id;
        parts[0] = Arc::new(Node::group(target, children.into()));
        let wire = Arc::make_mut(&mut parts[2]);
        let mut connector = wire.extras().connector.unwrap();
        connector.end = Some(Binding { object: target, port: Port::Left });
        wire.extras_mut().connector = Some(connector);
        let mut art = Node::group(doc.alloc_id(), parts);

        doc.release_moved_connector_ends(&mut art);

        let connector = art.children().unwrap()[2].extras().connector.unwrap();
        assert_eq!(connector.start, Some(Binding { object: first_match, port: Port::Right }));
        assert_eq!((connector.end, connector.keep_copied_route), (None, true));
    }

    /// An end goes to the painted member of a clip group, not to the compound clipping path below it with
    /// the same port, so the document still finds the port. The target is the clip group or a group around it.
    #[test]
    fn a_group_target_does_not_use_the_port_of_a_clipping_path() {
        use std::sync::Arc;

        for nested in [false, true] {
            let mut doc = Document::new(500.0, 500.0);
            let mut parts = joined(&mut doc, 0.0);
            let target = parts[0].id;
            let outline = Arc::new(doc.reid(&parts[0]));
            let mask = Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![outline], rule: Default::default() });
            let painted = Arc::new(doc.reid(&parts[0]));
            let member = painted.id;
            let clip = |id| Node::new(id, NodeKind::Group { children: vec![Arc::new(mask), painted], clip: true });
            let group = if nested { Node::group(target, vec![Arc::new(clip(doc.alloc_id()))]) } else { clip(target) };
            parts[0] = Arc::new(group);
            let wire = parts[2].id;
            let mut art = Node::group(doc.alloc_id(), parts);

            doc.release_moved_connector_ends(&mut art);

            let layer = doc.default_layer().unwrap();
            doc.insert(Some(layer), 0, art).unwrap();
            let start = doc.node(wire).unwrap().extras().connector.unwrap().start;
            assert_eq!(start, Some(Binding { object: member, port: Port::Right }), "nested: {nested}");
            let (port, _) = start.unwrap().resolve_existing(&doc, &doc.symbol_boxes()).unwrap();
            assert!(port.distance(Point::new(40.0, 10.0)) < PLACED_ROUNDING, "nested: {nested}, {port:?}");
        }
    }

    /// Placed copies of art lose their IDs, and the connector in each goes with its own squares. So does
    /// the connector of brush art that a stroke in the copy was made into.
    #[test]
    fn placed_copies_without_ids_keep_each_connector_with_its_own_copy() {
        let mut doc = Document::new(500.0, 500.0);
        let mut parts = joined(&mut doc, 0.0);
        parts.push(std::sync::Arc::new(Node::path(doc.alloc_id(), PathData::default(), Appearance::default_art())));
        let mut placed = vec![];
        for x in [0.0, 200.0] {
            placed.extend(parts[..3].iter().map(|part| crate::pattern::placed_copy(part, Affine::translate((x, 0.0)), false)));
            let brushed = joined(&mut doc, x);
            placed.push(Node::group(NodeId(0), brushed));
        }
        let copies: Vec<_> = doc.reid_placed_parts(&parts, placed).into_iter().map(std::sync::Arc::new).collect();
        assert_eq!(copies.len(), 8);
        assert_ne!(copies[0].id, copies[4].id);
        for copy in copies.chunks(4) {
            assert_joined(&copy[..3]);
            assert_joined(copy[3].children().unwrap());
        }
    }

    fn insert_live(doc: &mut Document, shape: LiveShape) -> NodeId {
        let id = doc.alloc_id();
        let mut node = Node::path(id, shape.to_path(), Appearance::default_art());
        if let NodeKind::Path { live, .. } = &mut node.kind {
            *live = Some(Box::new(shape));
        }
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap()
    }

    #[test]
    fn triangle_bottom_port_is_on_the_base_and_center_stays_at_the_drawn_center() {
        let mut doc = Document::new(300.0, 300.0);
        let object = insert_live(
            &mut doc,
            LiveShape::Polygon { radius: 40.0, sides: 3, xf: Affine::translate((100.0, 100.0)), radii: vec![], kinds: vec![], radii_relative: false },
        );
        let symbols = doc.symbol_boxes();
        let (point, direction) = Binding { object, port: Port::Bottom }.resolve(&doc, &symbols).unwrap();
        assert!(point.distance(Point::new(100.0, 120.0)) < 1e-9, "triangle base is at y=120: {point:?}");
        assert_eq!(direction, Vec2::new(0.0, 1.0));
        assert_eq!(Binding { object, port: Port::Center }.resolve(&doc, &symbols), Some((Point::new(100.0, 100.0), Vec2::ZERO)));
    }

    /// A rounded shape that placed art stretches or shears becomes a plain path. Its ports stay on the sides that
    /// it had, moved with the art.
    #[test]
    fn the_ports_of_a_stretched_live_shape_stay_on_its_sides() {
        let place = Affine::translate((30.0, 20.0)) * Affine::rotate(0.4);
        let (radii_relative, kinds) = (false, Default::default());
        for (what, shape) in [
            ("a rectangle", LiveShape::Rectangle { w: 100.0, h: 60.0, radii: [10.0; 4], kinds, radii_relative, xf: Affine::IDENTITY }),
            ("a turned rectangle", LiveShape::Rectangle { w: 100.0, h: 60.0, radii: [10.0; 4], kinds, radii_relative, xf: place }),
            ("a square corner", LiveShape::Rectangle { w: 100.0, h: 60.0, radii: [0.0; 4], kinds, radii_relative, xf: Affine::IDENTITY }),
            ("a star", LiveShape::Star { r1: 40.0, r2: 20.0, points: 5, xf: place, radii: vec![3.0; 10], kinds: vec![], radii_relative }),
        ] {
            for a in [Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]), Affine::scale_non_uniform(3.0, 1.0), Affine::translate((5.0, 6.0))] {
                let mut doc = Document::new(500.0, 500.0);
                let object = insert_live(&mut doc, shape.clone());
                let ports = |doc: &Document| {
                    [Port::Top, Port::Right, Port::Bottom, Port::Left]
                        .map(|port| Binding { object, port }.resolve(doc, &doc.symbol_boxes()).expect("the shape has ports").0)
                };
                let before = ports(&doc);
                doc.node_mut(object).unwrap().transform(a, crate::Scaling { stretch_corners: true, ..Default::default() });
                let off: Vec<f64> = ports(&doc).iter().zip(before).map(|(now, was)| now.distance(a * was)).collect();
                assert!(off[0] < 1e-6 && off[1] < 1e-6 && off[2] < 1e-6 && off[3] < 1e-6, "{what} moved by {a:?}: {off:?}");
            }
        }
    }

    #[test]
    fn star_bottom_port_follows_its_local_bounds_when_rotated() {
        let mut doc = Document::new(300.0, 300.0);
        let xf = Affine::translate((120.0, 120.0)) * Affine::rotate(0.7);
        let object =
            insert_live(&mut doc, LiveShape::Star { r1: 40.0, r2: 20.0, points: 5, xf, radii: vec![], kinds: vec![], radii_relative: false });
        let (point, _) = Binding { object, port: Port::Bottom }.resolve(&doc, &doc.symbol_boxes()).unwrap();
        let local_bottom = 40.0 * 36.0_f64.to_radians().cos();
        assert!(point.distance(xf * Point::new(0.0, local_bottom)) < 1e-9, "port follows the star's local bottom: {point:?}");
    }

    fn sliced_panel(doc: &mut Document) {
        use std::sync::Arc;
        let mut rect = |r| Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(r), Appearance::default_art());
        let shown = rect(Rect::new(0.0, 0.0, 80.0, 40.0));
        let mut frame = rect(Rect::new(0.0, 0.0, 100.0, 40.0));
        frame.visible = false;
        let art = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(frame)]);
        doc.symbols.push(crate::Symbol { name: "Sliced".into(), dynamic: false, art: Arc::new(art) });
        doc.set_symbol_nine_slice("Sliced", Some(crate::SymbolNineSlice::default()));
    }

    #[test]
    fn symbol_side_port_lies_where_the_9_slice_guides_place_the_art() {
        let mut doc = Document::new(500.0, 500.0);
        sliced_panel(&mut doc);
        let place = Affine::translate((80.0, 90.0)) * Affine::rotate(0.3);
        let xf = place * Affine::scale_non_uniform(2.0, 1.0);
        let node = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sliced".into(), xf });
        let object = doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        // The right cell keeps its 25 pt, so the shown art ends at x 180 and not at 160.
        let (at, _) = Binding { object, port: Port::Right }.resolve(&doc, &doc.symbol_boxes()).unwrap();
        assert!(at.distance(place * Point::new(180.0, 20.0)) < 1e-8, "{at:?}");
    }

    #[test]
    fn flattening_a_holder_of_sliced_art_keeps_corners_and_ports_on_the_remaining_axis() {
        use std::sync::Arc;
        let mut doc = Document::new(500.0, 500.0);
        sliced_panel(&mut doc);
        let panel = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sliced".into(), xf: Affine::IDENTITY });
        let art = Node::group(doc.alloc_id(), vec![Arc::new(panel)]);
        doc.symbols.push(crate::Symbol { name: "Holder".into(), dynamic: false, art: Arc::new(art) });
        for xf in [Affine::scale_non_uniform(0.0, 1.0), Affine::scale_non_uniform(1.0, 0.0)] {
            let node = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Holder".into(), xf });
            let object = doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
            let symbols = doc.symbol_boxes();
            let corners = doc.node(object).unwrap().drawn_corners(&symbols).unwrap();
            let on_axis = |p: Point| p.is_finite() && xf * p == p;
            assert!(corners.into_iter().all(on_axis) && corners[0] != corners[2], "{xf:?}: {corners:?}");
            for port in [Port::Right, Port::Bottom] {
                let (point, direction) = Binding { object, port }.resolve(&doc, &symbols).unwrap();
                assert!(on_axis(point) && on_axis(Point::new(direction.x, direction.y)), "{xf:?}, {port:?}: {point:?}, {direction:?}");
            }
        }
    }

    #[test]
    fn plain_path_side_port_turns_with_its_box() {
        for is_compound in [false, true] {
            let mut doc = Document::new(300.0, 300.0);
            let path = craft_geom::shapes::rectangle(Rect::new(40.0, 60.0, 160.0, 100.0));
            let path = Node::path(doc.alloc_id(), path, Appearance::default_art());
            let mut node = if is_compound {
                let children = vec![std::sync::Arc::new(path)];
                Node::new(doc.alloc_id(), NodeKind::Compound { children, rule: craft_geom::FillRule::NonZero })
            } else {
                path
            };
            let turn = Affine::rotate_about(0.6, Point::new(100.0, 80.0));
            node.transform(turn, false);
            let object = doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
            let (point, direction) = Binding { object, port: Port::Right }.resolve(&doc, &doc.symbol_boxes()).unwrap();
            assert!(point.distance(turn * Point::new(160.0, 80.0)) < 1e-9, "the side port turns around the object's center: {point:?}");
            assert!((direction - Vec2::new(0.6_f64.cos(), 0.6_f64.sin())).hypot() < 1e-9, "the direction follows the local right side");
            doc.node_mut(object).unwrap().extras_mut().port_frame = None;
            let legacy = Binding { object, port: Port::Right }.resolve(&doc, &doc.symbol_boxes()).unwrap();
            assert!(legacy.0.distance(point) < 1e-9, "older files retain their rotated box frame");
            assert!((legacy.1 - direction).hypot() < 1e-9);
        }
    }
    #[test]
    fn review_ports_reject_live_guides_and_clipping_paths() {
        for live in [false, true] {
            for flag in [0, 1, 2] {
                let mut doc = Document::new(300.0, 300.0);
                let id = insert_live(
                    &mut doc,
                    LiveShape::Rectangle {
                        w: 40.0,
                        h: 20.0,
                        xf: Affine::IDENTITY,
                        radii: [0.0; 4],
                        kinds: Default::default(),
                        radii_relative: false,
                    },
                );
                if let NodeKind::Path { live: shape, guide, clipping, .. } = &mut doc.node_mut(id).unwrap().kind {
                    if !live {
                        *shape = None;
                    }
                    *guide = flag == 1;
                    *clipping = flag == 2;
                }
                assert_eq!(Binding { object: id, port: Port::Right }.resolve(&doc, &doc.symbol_boxes()).is_some(), flag == 0);
            }
        }
    }

    #[test]
    fn review_plain_ports_preserve_reflected_local_sides_and_roundtrip() {
        for compound in [false, true] {
            for scale in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (2.0, 0.5)] {
                let mut doc = Document::new(500.0, 500.0);
                let path = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(80.0, 60.0, 120.0, 100.0)), Appearance::default_art());
                let mut node = if compound {
                    Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![std::sync::Arc::new(path)], rule: craft_geom::FillRule::NonZero })
                } else {
                    path
                };
                let xf = Affine::translate((220.0, 180.0))
                    * Affine::rotate(0.4)
                    * Affine::new([scale.0, 0.0, 0.3, scale.1, 0.0, 0.0])
                    * Affine::translate((-100.0, -80.0));
                node.transform(xf, false);
                let id = doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
                let saved = serde_json::to_value(&doc).unwrap();
                let doc: Document = serde_json::from_value(saved).unwrap();
                for (port, point) in [(Port::Right, Point::new(120.0, 80.0)), (Port::Top, Point::new(100.0, 60.0))] {
                    let (actual, direction) = Binding { object: id, port }.resolve(&doc, &doc.symbol_boxes()).unwrap();
                    assert!(actual.distance(xf * point) < 1e-8, "{compound} {scale:?} {port:?}: {actual:?}");
                    let expected = xf * (point + port.direction()) - xf * point;
                    assert!((direction - expected / expected.hypot()).hypot() < 1e-8);
                }
            }
        }
    }

    #[test]
    fn review_curved_route_reverses_control_points_for_vertical_ends() {
        for b in [Point::new(10.0, 90.0), Point::new(40.0, 90.0), Point::new(-40.0, 90.0)] {
            let a = Point::new(10.0, 10.0);
            let forward = Route::Curved.path(a, b, Vec2::ZERO, Vec2::ZERO);
            let reverse = Route::Curved.path(b, a, Vec2::ZERO, Vec2::ZERO);
            let f = &forward.subpaths[0].anchors;
            let r = &reverse.subpaths[0].anchors;
            assert_eq!(f[0].h_out, r[1].h_in);
            assert_eq!(f[1].h_in, r[0].h_out);
        }
    }

    #[test]
    fn collapsed_plain_port_frame_is_rejected_without_nonfinite_coordinates() {
        let mut doc = Document::new(300.0, 300.0);
        let mut node = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(40.0, 60.0, 160.0, 100.0)), Appearance::default_art());
        node.transform(Affine::scale_non_uniform(-1.0, 1.0), false);
        node.transform(Affine::scale_non_uniform(0.0, 1.0), false);
        let id = doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        assert!(Binding { object: id, port: Port::Right }.resolve(&doc, &doc.symbol_boxes()).is_none());
    }

    #[test]
    fn clipping_container_masks_have_no_ports_even_without_path_flags() {
        use std::sync::Arc;
        for compound in [false, true] {
            let mut doc = Document::new(300.0, 300.0);
            let path = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(40.0, 60.0, 160.0, 100.0)), Appearance::default_art());
            let member_id = path.id;
            let mask = if compound {
                Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(path)], rule: craft_geom::FillRule::NonZero })
            } else {
                path
            };
            let mask_id = mask.id;
            let art = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(40.0, 60.0, 160.0, 100.0)), Appearance::default_art());
            let art_id = art.id;
            let group = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
            let group_id = doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            let binding = Binding { object: mask_id, port: Port::Right };
            assert!(binding.resolve(&doc, &doc.symbol_boxes()).is_some());
            doc.node_mut(group_id).unwrap().set_clips(true);
            assert!(binding.resolve(&doc, &doc.symbol_boxes()).is_none());
            assert!(
                Binding { object: member_id, port: Port::Right }.resolve(&doc, &doc.symbol_boxes()).is_none(),
                "mask members are excluded in isolation too"
            );
            assert!(Binding { object: art_id, port: Port::Right }.resolve(&doc, &doc.symbol_boxes()).is_some());
        }
    }
}
