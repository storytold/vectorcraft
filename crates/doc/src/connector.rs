//! A connector is a path with optional bindings to ports on other objects.

use craft_geom::{Affine, BezPath, Homography, PathData, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

use crate::{Document, LiveShape, Node, NodeId, NodeKind, SymbolBoxes};

mod orthogonal;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Port {
    Top,
    Right,
    Bottom,
    Left,
    Center,
    /// The whole object. The connector uses the side that faces its other end and changes side
    /// when either end moves.
    Auto,
}

impl Port {
    /// The fixed ports.
    pub const ALL: [Self; 5] = [Self::Top, Self::Right, Self::Bottom, Self::Left, Self::Center];
    /// The ports an [`Port::Auto`] binding chooses from.
    pub const SIDES: [Self; 4] = [Self::Right, Self::Bottom, Self::Left, Self::Top];

    fn direction(self) -> Vec2 {
        match self {
            Self::Top => Vec2::new(0.0, -1.0),
            Self::Right => Vec2::new(1.0, 0.0),
            Self::Bottom => Vec2::new(0.0, 1.0),
            Self::Left => Vec2::new(-1.0, 0.0),
            Self::Center | Self::Auto => Vec2::ZERO,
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
    /// the shape's local side when the shape or symbol is turned or reflected. An automatic port
    /// reports the object's center here; [`attach`] picks its side from the connector's other end.
    pub fn resolve(self, doc: &Document, symbols: &SymbolBoxes) -> Option<(Point, Vec2)> {
        PortFrame::new(doc, doc.node(self.object)?, symbols, false)?.resolve(self.port)
    }

    /// Follow an existing link to envelope source art even outside Edit Contents.
    pub fn resolve_existing(self, doc: &Document, symbols: &SymbolBoxes) -> Option<(Point, Vec2)> {
        PortFrame::new(doc, doc.node(self.object)?, symbols, true)?.resolve(self.port)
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
        if node.extras().connector.is_some()
            || node.is_ruler_guide()
            || matches!(node.kind, NodeKind::Path { guide: true, .. } | NodeKind::Path { clipping: true, .. })
        {
            return None;
        }
        // Hidden envelope sources are unavailable for new links. Compound and imported
        // clipping masks may have no path-level clipping flag.
        if doc.ancestry(node.id).is_some_and(|chain| {
            chain.windows(2).any(|pair| {
                doc.node(pair[0]).is_some_and(|parent| {
                    !existing && matches!(parent.kind, NodeKind::Envelope { editing: false, .. })
                        || parent.clips() && parent.children().and_then(|children| children.first()).is_some_and(|mask| mask.id == pair[1])
                })
            })
        }) {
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
            (NodeKind::SymbolInstance { symbol, xf }, _) => (PortGeometry::Bounds(symbols.art(symbol)?.geometric), *xf),
            (NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }, _) => path_port_frame(node, symbols)?,
            _ => return None,
        };
        Some(Self { geometry, xf, drawn_center: live.and_then(LiveShape::center), projection: node.projection() })
    }

    /// The object's extent in document coordinates, which a right-angle route passes around.
    fn obstacle(self) -> Option<Rect> {
        let corners = match self.geometry {
            PortGeometry::Bounds(r) => {
                [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)].map(|p| self.xf * p)
            }
            PortGeometry::FlattenedSegment { center, segment, .. } => {
                let (a, b) = (center - segment / 2.0, center + segment / 2.0);
                [a, b, a, b]
            }
            PortGeometry::LegacySegment(a, b) => [a, b, a, b],
        };
        let mut bounds: Option<Rect> = None;
        for corner in corners {
            let p = match self.projection {
                Some(h) => h.apply(corner)?,
                None => corner,
            };
            if !p.is_finite() {
                return None;
            }
            bounds = Some(bounds.map_or_else(|| Rect::from_points(p, p), |r| r.union_pt(p)));
        }
        bounds
    }

    fn attachment(self, port: Port) -> Option<Attachment> {
        let (at, direction) = self.resolve(port)?;
        let obstacle = if direction == Vec2::ZERO { None } else { self.obstacle() };
        Some(Attachment { at, direction, obstacle })
    }

    fn resolve(self, port: Port) -> Option<(Point, Vec2)> {
        let port = if port == Port::Auto { Port::Center } else { port };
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
    let box_frame = || crate::orient::OrientedBox { angle: node.bbox_angle, rect: Rect::ZERO }.to_doc();
    let xf = node.extras().port_frame.unwrap_or_else(box_frame);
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
    /// Right-angle legs that leave each port squarely and pass around the two connected objects.
    Orthogonal,
    /// An [`Route::Orthogonal`] route with its corners rounded.
    Rounded,
}

impl Route {
    pub fn path(self, a: Point, b: Point, a_dir: Vec2, b_dir: Vec2) -> PathData {
        self.path_between(Attachment { at: a, direction: a_dir, obstacle: None }, Attachment { at: b, direction: b_dir, obstacle: None })
    }

    /// The path from `from` to `to`. Only [`Route::Orthogonal`] uses the ends' obstacles.
    pub fn path_between(self, from: Attachment, to: Attachment) -> PathData {
        let (a, b, a_dir, b_dir) = (from.at, to.at, from.direction, to.direction);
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
            Self::Orthogonal => {
                for corner in orthogonal::route(from, to).into_iter().skip(1) {
                    path.line_to(corner);
                }
            }
            Self::Rounded => {
                let corners = orthogonal::route(from, to);
                for (i, &corner) in corners.iter().enumerate().skip(1) {
                    let Some(&next) = corners.get(i + 1) else {
                        path.line_to(corner);
                        break;
                    };
                    // Each corner takes at most half of the legs it joins, so neighbouring arcs never overlap.
                    let (before, after) = (corner - corners[i - 1], next - corner);
                    let radius = orthogonal::CORNER_RADIUS.min(before.hypot() / 2.0).min(after.hypot() / 2.0);
                    if radius <= 0.0 || !radius.is_finite() {
                        path.line_to(corner);
                        continue;
                    }
                    let (into, out) = (before / before.hypot() * radius, after / after.hypot() * radius);
                    // The control points of a quarter circle.
                    let reach = 1.0 - 0.552_284_749_830_793_4;
                    path.line_to(corner - into);
                    path.curve_to(corner - into * reach, corner + out * reach, corner + out);
                }
            }
        }
        PathData::from_bezpath(&path)
    }
}

/// Where one end of a connector meets its object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attachment {
    pub at: Point,
    /// Unit direction out of the object, or zero for a free end and for a center port.
    pub direction: Vec2,
    /// The object's extent, for a side port.
    pub obstacle: Option<Rect>,
}

impl Attachment {
    pub fn free(at: Point) -> Self {
        Self { at, direction: Vec2::ZERO, obstacle: None }
    }
}

/// Resolve both ends of a connector together. Each end is its binding, if any, and the point it
/// is at now. An end with no binding, or whose binding has no usable port, gives `None`. An
/// automatic port takes the side that gives the shortest route with the fewest corners to the
/// other end. `existing` follows links to envelope source art outside Edit Contents, as
/// [`Binding::resolve_existing`] does.
pub fn attach(doc: &Document, symbols: &SymbolBoxes, ends: [(Option<Binding>, Point); 2], existing: bool) -> [Option<Attachment>; 2] {
    let choices = |(binding, _): (Option<Binding>, Point)| -> Vec<Attachment> {
        let Some(binding) = binding else { return Vec::new() };
        let Some(frame) = doc.node(binding.object).and_then(|node| PortFrame::new(doc, node, symbols, existing)) else { return Vec::new() };
        if binding.port != Port::Auto {
            return frame.attachment(binding.port).into_iter().collect();
        }
        let sides: Vec<_> = Port::SIDES.into_iter().filter_map(|port| frame.attachment(port)).filter(|side| side.direction != Vec2::ZERO).collect();
        if sides.is_empty() { frame.attachment(Port::Center).into_iter().collect() } else { sides }
    };
    let [first, second] = ends.map(choices);
    let or_free = |found: &[Attachment], at: Point| if found.is_empty() { vec![Attachment::free(at)] } else { found.to_vec() };
    let mut best: Option<(f64, Attachment, Attachment)> = None;
    for a in or_free(&first, ends[0].1) {
        for b in or_free(&second, ends[1].1) {
            let cost = side_cost(a, b);
            if best.is_none_or(|(least, ..)| cost < least) {
                best = Some((cost, a, b));
            }
        }
    }
    let Some((_, a, b)) = best else { return [None, None] };
    [(!first.is_empty()).then_some(a), (!second.is_empty()).then_some(b)]
}

/// The object's extent in document coordinates if a connector can attach to it.
pub fn target_bounds(doc: &Document, node: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    PortFrame::new(doc, node, symbols, false)?.obstacle()
}

/// An estimate of the route between two candidate sides: its length, a charge for each corner,
/// and a larger charge for a side that faces away from the other end.
fn side_cost(a: Attachment, b: Attachment) -> f64 {
    use orthogonal::{BEND_COST, CLEARANCE, Heading};
    let (ha, hb) = (Heading::of(a.direction), Heading::of(b.direction));
    let out = |end: Attachment, heading: Option<Heading>| heading.map_or(end.at, |h| end.at + h.vec() * CLEARANCE);
    let (sa, sb) = (out(a, ha), out(b, hb));
    let between = sb - sa;
    let aligned = |h: Heading| if h.is_horizontal() { between.y.abs() <= 1e-9 } else { between.x.abs() <= 1e-9 };
    let bends = match (ha, hb) {
        (Some(ha), Some(hb)) if ha == hb.opposite() => {
            if aligned(ha) {
                0.0
            } else {
                2.0
            }
        }
        (Some(ha), Some(hb)) if ha == hb => 2.0,
        (Some(_), Some(_)) => 1.0,
        (Some(h), None) | (None, Some(h)) => {
            if aligned(h) {
                0.0
            } else {
                1.0
            }
        }
        (None, None) => 0.0,
    };
    let behind = |heading: Option<Heading>, toward: Vec2| heading.is_some_and(|h| h.vec().dot(toward) < 0.0);
    let turned_away = f64::from(u8::from(behind(ha, between))) + f64::from(u8::from(behind(hb, -between)));
    between.x.abs() + between.y.abs() + BEND_COST * bends + 4.0 * BEND_COST * turned_away
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Connector {
    pub route: Route,
    pub start: Option<Binding>,
    pub end: Option<Binding>,
    /// A copy that lost one link keeps its placed path until a port moves or an endpoint is edited.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_copied_route: bool,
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

    fn insert_box(doc: &mut Document, x: f64, y: f64) -> NodeId {
        let xf = Affine::translate((x, y));
        insert_live(doc, LiveShape::Rectangle { w: 100.0, h: 60.0, xf, radii: [0.0; 4], kinds: Default::default(), radii_relative: false })
    }

    #[test]
    fn an_automatic_port_faces_the_other_end_and_changes_side_when_it_moves() {
        let mut doc = Document::new(1000.0, 1000.0);
        let (a, b) = (insert_box(&mut doc, 400.0, 400.0), insert_box(&mut doc, 700.0, 400.0));
        let auto = |object| Some(Binding { object, port: Port::Auto });
        let sides = |doc: &Document| {
            let [from, to] = attach(doc, &doc.symbol_boxes(), [(auto(a), Point::ZERO), (auto(b), Point::ZERO)], true);
            (from.unwrap().direction, to.unwrap().direction)
        };
        assert_eq!(sides(&doc), (Vec2::new(1.0, 0.0), Vec2::new(-1.0, 0.0)), "side by side: right to left");
        doc.node_mut(b).unwrap().transform(Affine::translate((-300.0, 300.0)), false);
        assert_eq!(sides(&doc), (Vec2::new(0.0, 1.0), Vec2::new(0.0, -1.0)), "stacked: bottom to top");
        doc.node_mut(b).unwrap().transform(Affine::translate((-300.0, -300.0)), false);
        assert_eq!(sides(&doc), (Vec2::new(-1.0, 0.0), Vec2::new(1.0, 0.0)), "swapped: left to right");

        // A free end pulls the side toward itself, and a fixed port stays where it is.
        let [from, to] = attach(&doc, &doc.symbol_boxes(), [(auto(a), Point::ZERO), (None, Point::new(450.0, 100.0))], true);
        assert_eq!((from.unwrap().direction, to), (Vec2::new(0.0, -1.0), None));
        let fixed = Some(Binding { object: b, port: Port::Top });
        let [from, to] = attach(&doc, &doc.symbol_boxes(), [(auto(a), Point::ZERO), (fixed, Point::ZERO)], true);
        assert_eq!(to.unwrap().direction, Vec2::new(0.0, -1.0));
        assert_eq!(from.unwrap().direction, Vec2::new(0.0, -1.0), "the route leaves upward to reach a top port beside it");
        assert_eq!(auto(a).unwrap().resolve(&doc, &doc.symbol_boxes()), Some((Point::new(450.0, 430.0), Vec2::ZERO)));
    }

    #[test]
    fn an_orthogonal_path_between_side_ports_stays_outside_both_objects() {
        let mut doc = Document::new(1000.0, 1000.0);
        let (a, b) = (insert_box(&mut doc, 400.0, 400.0), insert_box(&mut doc, 100.0, 420.0));
        let ends = [(Some(Binding { object: a, port: Port::Right }), Point::ZERO), (Some(Binding { object: b, port: Port::Left }), Point::ZERO)];
        let [from, to] = attach(&doc, &doc.symbol_boxes(), ends, true).map(Option::unwrap);
        let path = Route::Orthogonal.path_between(from, to);
        let anchors: Vec<_> = path.subpaths[0].anchors.iter().map(|anchor| anchor.p).collect();
        assert!(anchors.len() > 4, "both ports face away from each other, so the route wraps around: {anchors:?}");
        for object in [a, b] {
            let r = target_bounds(&doc, doc.node(object).unwrap(), &doc.symbol_boxes()).unwrap();
            for leg in anchors.windows(2) {
                let mid = leg[0].midpoint(leg[1]);
                assert!(!(mid.x > r.x0 && mid.x < r.x1 && mid.y > r.y0 && mid.y < r.y1), "{mid:?} is inside {r:?}");
            }
        }
        let rounded = Route::Rounded.path_between(from, to);
        let round: Vec<_> = rounded.subpaths[0].anchors.iter().map(|anchor| anchor.p).collect();
        assert_eq!((round[0], round[round.len() - 1]), (anchors[0], anchors[anchors.len() - 1]), "rounding keeps both ends");
        assert_eq!(round.len(), 2 * (anchors.len() - 2) + 2, "each corner becomes an arc between two points");
        assert!(anchors[1..anchors.len() - 1].iter().all(|corner| round.iter().all(|p| p.distance(*corner) > 1.0)), "no sharp corner is left");
        let saved = serde_json::to_string(&Connector { route: Route::Orthogonal, start: ends[0].0, end: None, keep_copied_route: false }).unwrap();
        assert_eq!(serde_json::from_str::<Connector>(&saved).unwrap().route, Route::Orthogonal);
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
