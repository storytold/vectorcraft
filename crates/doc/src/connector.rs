//! A connector is a path with optional bindings to ports on other objects.

use std::collections::HashMap;

use craft_geom::kurbo::ParamCurveNearest;
use craft_geom::{Affine, BezPath, Homography, ParamCurve, PathData, PathSeg, Point, Rect, Shape, Vec2};
use serde::{Deserialize, Serialize};

use crate::{Document, LiveShape, Node, NodeId, NodeKind, SymbolBoxes};

mod around;
mod sides;
mod stored;

pub use sides::CORNER_RADIUS;
pub use stored::{Before, MovedRoutes, Space, Targets, ends, same_path};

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
    /// A position on the object's outline: `t`, from 0 to 1, along its `segment`, counting the segments of
    /// every subpath in order with the one that closes a subpath. The connector leaves squarely from the outline.
    #[serde(rename_all = "camelCase")]
    Outline {
        segment: u32,
        t: f64,
    },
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
            Self::Center | Self::Auto | Self::Outline { .. } => Vec2::ZERO,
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
        let node = doc.node(self.object)?;
        let found = PortFrame::new(doc, node, symbols, false)?.attachment(node, self.port)?;
        Some((found.at, found.direction))
    }

    /// This binding after an edit of its object, `before` to `doc`: a place on the outline is counted along the
    /// segments, so when the outline has another number of them (a corner was rounded, an anchor added or
    /// deleted) the binding names the place on the new outline that is nearest to where it was. `turned` says
    /// that the outline runs the other way now, which keeps the number of segments. Any other binding, and one
    /// whose object has the path it had, is returned as it is.
    pub fn on_edited_outline(self, before: &Document, doc: &Document, turned: bool) -> Self {
        let Port::Outline { segment, t } = self.port else { return self };
        let (Some(old), Some(new)) = (before.node(self.object), doc.node(self.object)) else { return self };
        if std::ptr::eq(old, new) {
            return self;
        }
        let (Some(old), Some(new)) = (old.path_data(), new.path_data()) else { return self };
        let (old, new) = (old.to_bezpath(), new.to_bezpath());
        if !turned && old.segments().count() == new.segments().count() {
            return self;
        }
        let Some(was) = usize::try_from(segment).ok().and_then(|segment| old.segments().nth(segment)) else { return self };
        let was = was.eval(if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 });
        let nearest = new
            .segments()
            .enumerate()
            .map(|(segment, piece)| (segment, piece.nearest(was, 1e-6)))
            .min_by(|(_, a), (_, b)| a.distance_sq.total_cmp(&b.distance_sq));
        let Some((segment, near)) = nearest else { return self };
        let Ok(segment) = u32::try_from(segment) else { return self };
        Self { port: Port::Outline { segment, t: near.t }, ..self }
    }

    /// Follow an existing link to envelope source art even outside Edit Contents.
    pub fn resolve_existing(self, doc: &Document, symbols: &SymbolBoxes) -> Option<(Point, Vec2)> {
        let node = doc.node(self.object)?;
        let found = PortFrame::new(doc, node, symbols, true)?.attachment(node, self.port)?;
        Some((found.at, found.direction))
    }

    /// The position and outward direction of the port on `target`, the bound object in art that is not on
    /// the layers, in the coordinates of that art.
    pub fn resolve_on(self, target: &Node, symbols: &SymbolBoxes) -> Option<(Point, Vec2)> {
        let found = PortFrame::of(target, symbols)?.attachment(target, self.port)?;
        Some((found.at, found.direction))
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

    /// The object's extent in document coordinates.
    fn extent(self) -> Option<Rect> {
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

    /// The places an end attached by `port` to `node`, the object this frame is of, can be at: one for a fixed port
    /// and for a place on the outline, and for an automatic port each side that has a direction, or the center
    /// when none has.
    fn choices(self, node: &Node, port: Port) -> Vec<Attachment> {
        if port != Port::Auto {
            return self.attachment(node, port).into_iter().collect();
        }
        let sides: Vec<_> =
            Port::SIDES.into_iter().filter_map(|port| self.attachment(node, port)).filter(|side| side.direction != Vec2::ZERO).collect();
        if sides.is_empty() {
            return self.attachment(node, Port::Center).into_iter().collect();
        }
        // The middle of a side of the box is off the outline of a triangle or a star: the end goes on from there
        // toward the center until it meets the outline, and leaves in the direction of that side.
        let outline = Some(outline_of(node)).filter(|outline| self.projection.is_none() && !outline.elements().is_empty());
        let center = self.resolve(Port::Center).map(|(center, _)| center);
        let (Some(outline), Some(center)) = (outline, center) else { return sides };
        sides.into_iter().map(|side| Attachment { at: first_on_outline(&outline, side.at, center).unwrap_or(side.at), ..side }).collect()
    }

    fn attachment(self, node: &Node, port: Port) -> Option<Attachment> {
        let (at, direction) = match port {
            Port::Outline { segment, t } => self.on_outline(node, segment, t)?,
            _ => self.resolve(port)?,
        };
        Some(Attachment { at, direction })
    }

    /// The point `t` along a segment of the object's outline, and the direction squarely away from the object there.
    fn on_outline(self, node: &Node, segment: u32, t: f64) -> Option<(Point, Vec2)> {
        if !t.is_finite() {
            return None;
        }
        let path = node.path_data()?.to_bezpath();
        let piece = path.segments().nth(usize::try_from(segment).ok()?)?;
        let t = t.clamp(0.0, 1.0);
        let at = piece.eval(t);
        let along = piece.eval((t + 1e-3).min(1.0)) - piece.eval((t - 1e-3).max(0.0));
        let length = along.hypot();
        let mut out = if length > 0.0 && length.is_finite() { Vec2::new(along.y, -along.x) / length } else { Vec2::ZERO };
        // A closed outline has an inside to point away from. An open one points away from its middle.
        let bounds = path.bounding_box();
        let step = 1e-3 * (1.0 + bounds.width().max(bounds.height()));
        let (ahead, behind) = (path.contains(at + out * step), path.contains(at - out * step));
        if (ahead && !behind) || (ahead == behind && out.dot(at - bounds.center()) < 0.0) {
            out = -out;
        }
        let Some(h) = self.projection else { return at.is_finite().then_some((at, out)) };
        let projected = h.apply(at)?;
        let turned = h.apply(at + out).map_or(Vec2::ZERO, |ahead| ahead - projected);
        let length = turned.hypot();
        projected.is_finite().then_some((projected, if length > 0.0 && length.is_finite() { turned / length } else { Vec2::ZERO }))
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

/// The outline of a path, and of a compound path the outlines of its paths, one after the other. Empty for any
/// other object.
fn outline_of(node: &Node) -> BezPath {
    let mut outline = BezPath::new();
    match &node.kind {
        NodeKind::Path { path, .. } => outline.extend(path.to_bezpath()),
        NodeKind::Compound { children, .. } => children.iter().for_each(|child| outline.extend(outline_of(child))),
        _ => {}
    }
    outline
}

/// Where the line from `from` to `to` first meets `outline`. The line is begun a little before `from`, so that an
/// outline that passes through `from` is met there whichever way the arithmetic rounds.
fn first_on_outline(outline: &BezPath, from: Point, to: Point) -> Option<Point> {
    let before = from + (from - to) * 1e-3;
    let line = craft_geom::Line::new(before, to);
    let meets = outline.segments().flat_map(|piece| piece.intersect_line(line)).map(|hit| hit.line_t).filter(|t| t.is_finite());
    let first = meets.min_by(f64::total_cmp)?;
    // Not before `from`: the sides of the box are as far out as the outline goes.
    let at = craft_geom::Line::new(from, to).eval((first * 1.001 - 1e-3).clamp(0.0, 1.0));
    at.is_finite().then_some(at)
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
    #[serde(alias = "orthogonal")]
    Elbow,
    /// An [`Route::Elbow`] route with its corners rounded.
    Rounded,
}

/// The most waypoints a connector keeps.
pub const MAX_WAYPOINTS: usize = 64;

/// The waypoints of `points` a route can pass through: the finite ones, up to [`MAX_WAYPOINTS`].
pub fn usable_waypoints(mut points: Vec<Point>) -> Vec<Point> {
    points.retain(|p| p.is_finite());
    points.truncate(MAX_WAYPOINTS);
    // A long list from a file is not kept behind the few points that are.
    points.shrink_to_fit();
    points
}

impl Route {
    pub fn path(self, a: Point, b: Point, a_dir: Vec2, b_dir: Vec2) -> PathData {
        self.path_between(Attachment { at: a, direction: a_dir }, Attachment { at: b, direction: b_dir })
    }

    /// The path from `from` to `to`.
    pub fn path_between(self, from: Attachment, to: Attachment) -> PathData {
        self.path_through(from, to, &[], None)
    }

    /// The path from `from` to `to` through `waypoints` in order. `radius` rounds the corners of a
    /// [`Route::Rounded`] route in place of the default.
    pub fn path_through(self, from: Attachment, to: Attachment, waypoints: &[Point], radius: Option<f64>) -> PathData {
        let spans = self.spans(from, to, waypoints);
        let mut path = BezPath::new();
        path.move_to(from.at);
        if self == Self::Curved {
            for el in spans.iter().flat_map(|span| span.elements().iter().skip(1)) {
                path.push(*el);
            }
            return PathData::from_bezpath(&path);
        }
        let mut corners: Vec<Point> = vec![from.at];
        corners.extend(spans.iter().flat_map(|span| span.elements().iter().skip(1)).filter_map(|el| el.end_point()));
        if self == Self::Rounded || !waypoints.is_empty() {
            corners.dedup();
        }
        if !waypoints.is_empty() && matches!(self, Self::Elbow | Self::Rounded) {
            // An end that has moved past a waypoint would run out to it and straight back: the route turns where
            // it meets its own next leg instead. The waypoint stays, for when the end moves back.
            corners = around::without_spikes(corners);
        }
        if corners.len() < 2 {
            // Ends that meet still have a path with both of them, or the route would be no connector's path.
            corners = vec![from.at, to.at];
        }
        let radius = self.corner_radius(radius);
        through_corners(&mut path, &corners, radius, radius > 0.0 || !waypoints.is_empty());
        PathData::from_bezpath(&path)
    }

    /// The radius this route rounds its corners by, given the connector's own `radius`: none unless it is
    /// [`Route::Rounded`].
    fn corner_radius(self, radius: Option<f64>) -> f64 {
        if self == Self::Rounded { radius.filter(|r| r.is_finite()).unwrap_or(sides::CORNER_RADIUS).max(0.0) } else { 0.0 }
    }

    /// The path of an elbow through `corners`, both ends included, rounded as this route rounds them with the
    /// connector's own `radius`. This is how a connector that was turned keeps the legs it is drawn with
    /// ([`Connector::turned_corners`]).
    pub fn along(self, corners: &[Point], radius: Option<f64>) -> PathData {
        let mut path = BezPath::new();
        if let Some(first) = corners.first() {
            path.move_to(*first);
            through_corners(&mut path, corners, self.corner_radius(radius), true);
        }
        PathData::from_bezpath(&path)
    }

    /// The route in pieces, one from each end or waypoint to the next, before any corner is rounded. A waypoint
    /// added to piece `i` goes at index `i` of the waypoints.
    pub fn spans(self, from: Attachment, to: Attachment, waypoints: &[Point]) -> Vec<BezPath> {
        let (a, b, a_dir, b_dir) = (from.at, to.at, from.direction, to.direction);
        let waypoints = &waypoints[..waypoints.len().min(MAX_WAYPOINTS)];
        let polyline = |points: &[Point]| {
            let mut span = BezPath::new();
            if let Some((first, rest)) = points.split_first() {
                span.move_to(*first);
                for p in rest {
                    span.line_to(*p);
                }
            }
            span
        };
        let stops: Vec<Point> = std::iter::once(a).chain(waypoints.iter().copied()).chain(std::iter::once(b)).collect();
        match self {
            Self::Straight => stops.windows(2).map(polyline).collect(),
            Self::Curved if waypoints.is_empty() => {
                let extent = a.distance(b) / 3.0;
                let side = if b.x > a.x || (b.x == a.x && b.y >= a.y) { Vec2::new(1.0, 0.0) } else { Vec2::new(-1.0, 0.0) };
                let a_dir = if a_dir == Vec2::ZERO { side } else { a_dir };
                let b_dir = if b_dir == Vec2::ZERO { -side } else { b_dir };
                let mut span = BezPath::new();
                span.move_to(a);
                span.curve_to(a + a_dir * extent, b + b_dir * extent, b);
                vec![span]
            }
            Self::Curved => {
                // A smooth curve through every stop: at a waypoint it runs parallel to the line between its neighbours.
                let last = stops.len() - 1;
                let tangent = |i: usize| {
                    if i == 0 {
                        let leg = stops[1] - stops[0];
                        if a_dir == Vec2::ZERO { leg } else { a_dir * leg.hypot() }
                    } else if i == last {
                        let leg = stops[last] - stops[last - 1];
                        if b_dir == Vec2::ZERO { leg } else { -b_dir * leg.hypot() }
                    } else {
                        (stops[i + 1] - stops[i - 1]) / 2.0
                    }
                };
                (0..last)
                    .map(|i| {
                        let mut span = BezPath::new();
                        span.move_to(stops[i]);
                        span.curve_to(stops[i] + tangent(i) / 3.0, stops[i + 1] - tangent(i + 1) / 3.0, stops[i + 1]);
                        span
                    })
                    .collect()
            }
            Self::Elbow | Self::Rounded => {
                // Each waypoint sets where one leg runs: the route turns once on its way to the waypoint and passes
                // straight through it.
                let mut spans = Vec::with_capacity(stops.len() - 1);
                let (mut at, mut heading) = (a, a_dir);
                // A leg that would run straight back along the one before it turns aside instead.
                let back = |heading: Vec2, at: Point, corner: Point| (corner - at).dot(heading) < 0.0;
                for &waypoint in waypoints {
                    let across = Point::new(waypoint.x, at.y);
                    let along = Point::new(at.x, waypoint.y);
                    let vertical = heading.y.abs() > heading.x.abs();
                    let mut corner = if vertical { along } else { across };
                    if back(heading, at, corner) {
                        corner = if vertical { across } else { along };
                    }
                    spans.push(polyline(&[at, corner, waypoint]));
                    if waypoint != corner {
                        heading = waypoint - corner;
                    } else if corner != at {
                        heading = corner - at;
                    }
                    at = waypoint;
                }
                let mut rest = vec![at];
                let corners = elbow_corners(at, b, heading, b_dir);
                match corners.first() {
                    Some(&first) if !waypoints.is_empty() && back(heading, at, first) => {
                        rest.push(if heading.y.abs() > heading.x.abs() { Point::new(b.x, at.y) } else { Point::new(at.x, b.y) });
                    }
                    _ => rest.extend(corners),
                }
                rest.push(b);
                spans.push(polyline(&rest));
                spans
            }
        }
    }

    /// The middle of each piece of [`Route::spans`], where a new waypoint is offered.
    pub fn span_middles(self, from: Attachment, to: Attachment, waypoints: &[Point]) -> Vec<Point> {
        use craft_geom::kurbo::ParamCurveArclen;
        self.spans(from, to, waypoints)
            .iter()
            .map(|span| {
                let pieces: Vec<PathSeg> = span.segments().collect();
                let lengths: Vec<f64> = pieces.iter().map(|piece| piece.arclen(1e-3)).collect();
                let mut left = lengths.iter().sum::<f64>() / 2.0;
                for (piece, length) in pieces.iter().zip(&lengths) {
                    if left <= *length && *length > 0.0 {
                        return piece.eval(piece.inv_arclen(left, 1e-3));
                    }
                    left -= length;
                }
                pieces.last().map_or(from.at, |piece| piece.eval(1.0))
            })
            .collect()
    }
}

/// The corners of an elbow route between its two ends. Each end leaves along the axis its direction is nearest to.
fn elbow_corners(a: Point, b: Point, a_dir: Vec2, b_dir: Vec2) -> Vec<Point> {
    let a_vertical = a_dir.y.abs() > a_dir.x.abs();
    let b_vertical = b_dir.y.abs() > b_dir.x.abs();
    // Ends that face the same way are joined past both of them, not along the line they share.
    let past = 2.0 * sides::LEAD;
    if a_vertical && b_vertical {
        let y = if a_dir.y * b_dir.y > 0.0 && a.x != b.x {
            if a_dir.y > 0.0 { a.y.max(b.y) + past } else { a.y.min(b.y) - past }
        } else {
            (a.y + b.y) / 2.0
        };
        vec![Point::new(a.x, y), Point::new(b.x, y)]
    } else if a_vertical {
        vec![Point::new(a.x, b.y)]
    } else if b_vertical {
        vec![Point::new(b.x, a.y)]
    } else {
        let level = |v: Vec2| v.x != 0.0 && v.x.abs() >= v.y.abs();
        let x = if level(a_dir) && level(b_dir) && a_dir.x * b_dir.x > 0.0 && a.y != b.y {
            if a_dir.x > 0.0 { a.x.max(b.x) + past } else { a.x.min(b.x) - past }
        } else {
            (a.x + b.x) / 2.0
        };
        vec![Point::new(x, a.y), Point::new(x, b.y)]
    }
}

/// Where one end of a connector meets its object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attachment {
    pub at: Point,
    /// Unit direction out of the object, or zero for a free end and for a center port.
    pub direction: Vec2,
}

impl Attachment {
    pub fn free(at: Point) -> Self {
        Self { at, direction: Vec2::ZERO }
    }
}

/// Adds to `path`, which is at the first of `corners`, the line through the rest of them, each corner rounded by
/// `radius` where its legs have room. With `merge`, a point on a straight run is no corner.
fn through_corners(path: &mut BezPath, corners: &[Point], radius: f64, merge: bool) {
    for (i, &corner) in corners.iter().enumerate().skip(1) {
        let Some(&next) = corners.get(i + 1) else {
            path.line_to(corner);
            break;
        };
        let (before, after) = (corner - corners[i - 1], next - corner);
        let straight = before.cross(after) == 0.0;
        if straight && before.dot(after) > 0.0 && merge {
            // A point on a straight run is no corner.
            continue;
        }
        if radius == 0.0 || straight {
            // A sharp corner, or one where the route doubles back, has no arc.
            path.line_to(corner);
            continue;
        }
        // Each corner takes at most half of the legs it joins, so neighbouring arcs never overlap.
        let radius = radius.min(before.hypot() / 2.0).min(after.hypot() / 2.0);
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

/// `points` without repeated points and without points on a straight run or at the tip of a leg that runs out and
/// straight back. The first and last stay.
pub fn tidy_corners(points: Vec<Point>) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for (i, &p) in points.iter().enumerate() {
        let last = i + 1 == points.len();
        if out.last().is_some_and(|before| before.distance(p) <= 1e-6) {
            if last && out.len() > 1 {
                out.pop();
                out.push(p);
            }
            continue;
        }
        while let [.., before, corner] = out.as_slice() {
            let (u, v) = (*corner - *before, p - *corner);
            if u.cross(v).abs() <= 1e-6 * (1.0 + u.hypot() * v.hypot()) {
                out.pop();
            } else {
                break;
            }
        }
        if out.last().is_none_or(|before| before.distance(p) > 1e-6) || last {
            out.push(p);
        }
    }
    out
}

/// The corners of an elbow as `path` draws it, both ends included: where its legs turn, and for a rounded corner
/// where the two legs it joins would meet. `None` for a path that is not lines and rounded corners.
pub fn drawn_corners(path: &BezPath) -> Option<Vec<Point>> {
    use craft_geom::PathEl;
    let mut corners: Vec<Point> = Vec::new();
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => corners.push(p),
            PathEl::CurveTo(leaves, arrives, to) => {
                // A rounded corner leaves one leg along it and arrives along the next: the legs meet where those
                // two lines cross.
                let from = *corners.last()?;
                let (out, into) = (leaves - from, to - arrives);
                let across = out.cross(into);
                if across.abs() <= 1e-12 * (1.0 + out.hypot() * into.hypot()) {
                    return None;
                }
                corners.push(from + out * ((to - from).cross(into) / across));
                corners.push(to);
            }
            _ => return None,
        }
    }
    let corners = tidy_corners(corners);
    (corners.len() >= 2 && corners.iter().all(|corner| corner.is_finite())).then_some(corners)
}

/// Resolve both ends of a connector together. Each end is its binding, if any, and the point it
/// is at now. An end with no binding, or whose binding has no usable port, gives `None`. An
/// automatic port takes the side that gives the shortest route with the fewest corners to the
/// other end. `existing` follows links to envelope source art outside Edit Contents, as
/// [`Binding::resolve_existing`] does.
pub fn attach(doc: &Document, symbols: &SymbolBoxes, ends: [(Option<Binding>, Point); 2], existing: bool) -> [Option<Attachment>; 2] {
    attach_each(doc, symbols, ends, [existing; 2])
}

/// [`attach`] with `existing` for each end: a connector whose one end is being moved keeps the link its other end
/// has, and the moved end takes only what a new link can.
pub fn attach_each(doc: &Document, symbols: &SymbolBoxes, ends: [(Option<Binding>, Point); 2], existing: [bool; 2]) -> [Option<Attachment>; 2] {
    let choices = |binding: Option<Binding>, existing: bool| -> Vec<Attachment> {
        let Some(binding) = binding else { return Vec::new() };
        let Some(node) = doc.node(binding.object) else { return Vec::new() };
        PortFrame::new(doc, node, symbols, existing).map_or_else(Vec::new, |frame| frame.choices(node, binding.port))
    };
    let (first, second) = (choices(ends[0].0, existing[0]), choices(ends[1].0, existing[1]));
    cheapest([&first, &second], [ends[0].1, ends[1].1])
}

/// The pair of places, one of `first` and one of `second`, that gives the shortest route with the fewest corners
/// ([`side_cost`]). An end with no place to choose from is free at its point of `at`, and gives `None`.
fn cheapest([first, second]: [&[Attachment]; 2], at: [Point; 2]) -> [Option<Attachment>; 2] {
    let or_free = |found: &[Attachment], at: Point| if found.is_empty() { vec![Attachment::free(at)] } else { found.to_vec() };
    // Of pairs that cost the same, the one whose places come first by their coordinates, whichever end each is
    // of: the ends swapped (Reverse Path Direction) then take the same two places.
    let order = |a: Attachment, b: Attachment| {
        let (p, q) = ([a.at.x, a.at.y], [b.at.x, b.at.y]);
        if (p[0], p[1]) <= (q[0], q[1]) { [p[0], p[1], q[0], q[1]] } else { [q[0], q[1], p[0], p[1]] }
    };
    let mut best: Option<(f64, Attachment, Attachment)> = None;
    for a in or_free(first, at[0]) {
        for b in or_free(second, at[1]) {
            let cost = side_cost(a, b);
            let better = best.is_none_or(|(least, c, d)| {
                let tie = (cost - least).abs() <= 1e-9 * (1.0 + least.abs());
                if tie { order(a, b) < order(c, d) } else { cost < least }
            });
            if better {
                best = Some((cost, a, b));
            }
        }
    }
    let Some((_, a, b)) = best else { return [None, None] };
    [(!first.is_empty()).then_some(a), (!second.is_empty()).then_some(b)]
}

/// The waypoints that take a new `route` from `from` to `to` around shapes: around the objects `ends` names,
/// which it is attached to, and around the other objects in its way. None when the route is not an elbow, when
/// the plain elbow already crosses nothing, and when there is no way around. The waypoints are found once, for a
/// connector that is being drawn: a connector keeps them when its objects move, as it keeps any waypoints.
pub fn waypoints_around(
    doc: &Document,
    symbols: &SymbolBoxes,
    route: Route,
    from: Attachment,
    to: Attachment,
    ends: [Option<NodeId>; 2],
) -> Vec<Point> {
    if !matches!(route, Route::Elbow | Route::Rounded) {
        return Vec::new();
    }
    let (own, others) = in_the_way(doc, symbols, [from, to], ends);
    around_these(from, to, own, &others)
}

/// The corner radius for a new rounded route from `from` to `to` that goes around shapes through `waypoints`
/// ([`waypoints_around`]), each of `ends` with the object it is attached to: `radius`, or the largest of its halves with which no corner cuts through a shape that
/// the legs keep clear of. A wide corner leaves its legs early and passes inside the place where they would
/// meet, which is as near to a shape as the way around it allows. `radius` as it is for a route without
/// waypoints or with sharp corners.
pub fn radius_around(
    doc: &Document,
    symbols: &SymbolBoxes,
    route: Route,
    ends: [(Attachment, Option<NodeId>); 2],
    waypoints: &[Point],
    radius: Option<f64>,
) -> Option<f64> {
    if route != Route::Rounded || waypoints.is_empty() {
        return radius;
    }
    let [(from, _), (to, _)] = ends;
    let (own, others) = in_the_way(doc, symbols, [from, to], ends.map(|(_, object)| object));
    let legs = elbow_through(from, to, waypoints);
    let clear: Vec<Rect> = own.into_iter().flatten().chain(others).filter(|r| !around::crosses(&legs, r)).collect();
    let cuts = |radius: Option<f64>| {
        let mut line = Vec::new();
        craft_geom::flatten(route.path_through(from, to, waypoints, radius).to_bezpath(), 0.25, |el| line.extend(el.end_point()));
        clear.iter().any(|r| around::crosses(&line, r))
    };
    if !cuts(radius) {
        return radius;
    }
    let mut fits = route.corner_radius(radius);
    for _ in 0..8 {
        fits /= 2.0;
        if !cuts(Some(fits)) {
            return Some(fits);
        }
    }
    Some(0.0)
}

/// The extents a route between `at` keeps clear of: of the objects `ends` names, which it is attached to, and of
/// every other visible object a connector can attach to.
fn in_the_way(doc: &Document, symbols: &SymbolBoxes, at: [Attachment; 2], ends: [Option<NodeId>; 2]) -> ([Option<Rect>; 2], Vec<Rect>) {
    let bounds = |id: NodeId| doc.node(id).and_then(|node| target_bounds(doc, node, symbols));
    // An end with no direction, such as a center, starts inside its object: there is no going around that one.
    let own = [(ends[0], at[0]), (ends[1], at[1])].map(|(end, at)| end.filter(|_| at.direction != Vec2::ZERO).and_then(bounds));
    // What is inside an object the route is attached to is part of that object.
    let mut inside_an_end = std::collections::HashSet::new();
    for end in ends.into_iter().flatten().filter_map(|id| doc.node(id)) {
        end.walk(&mut |node| {
            inside_an_end.insert(node.id);
        });
    }
    let mut others = Vec::new();
    for layer in &doc.layers {
        walk_clipped(layer, None, &mut |node, clip| {
            if node.children().is_none_or(|children| children.is_empty())
                && doc.is_visible(node.id)
                && !inside_an_end.contains(&node.id)
                // What a Shaper Group does not show is not in the way.
                && !crate::hit::shaper_hides_object(doc, node.id, None)
                && let Some(r) = target_bounds(doc, node, symbols)
                // Nor is what the clipping paths around the object hide.
                && let r = clip.map_or(r, |clip| r.intersect(clip))
                && r.width() > 0.0
                && r.height() > 0.0
            {
                others.push(r);
            }
        });
    }
    (own, others)
}

/// Visit `node` and what it holds, in paint order, each with the bounds the clipping paths around it leave to see:
/// `clip`, cut to the bounds of the clipping path of each clip group and clipping layer on the way down.
fn walk_clipped<'a>(node: &'a Node, clip: Option<Rect>, f: &mut impl FnMut(&'a Node, Option<Rect>)) {
    f(node, clip);
    let within = match node.clipping_path().and_then(|mask| mask.geometric_bounds()) {
        Some(mask) => Some(clip.map_or(mask, |clip| clip.intersect(mask))),
        None => clip,
    };
    for child in node.children().into_iter().flatten() {
        walk_clipped(child, within, f);
    }
}

/// The place of a text object that labels a connector: it stays at the same part of the route as the route
/// changes. The text is an object of its own, so it is edited, styled and turned as any type is. Kept on the text.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Label {
    pub connector: NodeId,
    /// How far along the route the label is, as a fraction of the route's length.
    pub at: f64,
    /// From that point of the route to the center of the label.
    pub offset: Vec2,
    /// Where the text object was when the label was put last: the origin its transform gives, which a change of
    /// its type size or its lines leaves where it is. A label whose text is elsewhere has been moved by hand, and
    /// takes the place on the route where its center is now.
    pub placed: Point,
}

impl Label {
    /// The label of `connector` with its center at `center`: at the part of `route` nearest to it. The caller
    /// gives it the place of its text ([`Self::placed`], [`Self::position`]).
    pub fn on(connector: NodeId, route: &PathData, center: Point) -> Self {
        let arc = craft_geom::ArcPath::new(route);
        let at = arc.fraction_at(center).unwrap_or(0.5);
        let (on_route, _) = arc.at(at * arc.len());
        Self { connector, at, offset: center - on_route, placed: center }
    }

    /// The place of the text object `node` that [`Self::placed`] keeps: the origin its transform gives, or the
    /// center of its bounds for an object that is no type.
    pub fn position(node: &Node) -> Option<Point> {
        match &node.kind {
            NodeKind::Text(text) => Some(text.xf * Point::ZERO),
            _ => node.geometric_bounds().map(|bounds| bounds.center()),
        }
    }

    /// Where the center of the label belongs on `route`.
    pub fn center(&self, route: &PathData) -> Point {
        let arc = craft_geom::ArcPath::new(route);
        arc.at(self.at.clamp(0.0, 1.0) * arc.len()).0 + self.offset
    }

    /// The label as read from a file, or None for one with a number that is no place.
    pub fn usable(self) -> Option<Self> {
        (self.at.is_finite() && self.offset.is_finite() && self.placed.is_finite()).then_some(self)
    }
}

/// The corners of the elbow from `from` to `to` through `waypoints`, both ends included.
pub fn elbow_through(from: Attachment, to: Attachment, waypoints: &[Point]) -> Vec<Point> {
    let path = Route::Elbow.path_through(from, to, waypoints, None).to_bezpath();
    around::simplify(path.elements().iter().filter_map(|el| el.end_point()).collect())
}

fn around_these(from: Attachment, to: Attachment, own: [Option<Rect>; 2], others: &[Rect]) -> Vec<Point> {
    let corners = |waypoints: &[Point]| elbow_through(from, to, waypoints);
    let plain = corners(&[]);
    if !own.iter().flatten().chain(others).any(|r| around::crosses(&plain, r)) {
        return Vec::new();
    }
    let wanted = around::corners(from, to, own, others);
    // A way around that crosses as much as the plain elbow is no better than it.
    let crossed = |points: &[Point]| own.iter().flatten().chain(others).filter(|r| around::crosses(points, r)).count();
    if wanted.len() < 3 || crossed(&wanted) >= crossed(&plain) {
        return Vec::new();
    }
    // An elbow turns once on its way to a waypoint, so every other corner is enough where the legs fall that way.
    let inner = &wanted[1..wanted.len() - 1];
    let same = |got: &[Point]| got.len() == wanted.len() && got.iter().zip(&wanted).all(|(p, q)| p.distance(*q) <= 1e-6);
    let every_other = |skip: usize| inner.iter().copied().skip(skip).step_by(2).collect::<Vec<_>>();
    let waypoints = [every_other(1), every_other(0)].into_iter().find(|picked| same(&corners(picked))).unwrap_or_else(|| inner.to_vec());
    if waypoints.len() > MAX_WAYPOINTS { Vec::new() } else { waypoints }
}

/// The waypoints of an elbow after one of its ends is attached somewhere else: `last` says which, and `ends`
/// are the two ends as they now are, each with the object it is attached to. `corners` are the corners the route had between its ends, in order. Only the
/// corners nearest the moved end are looked at again, one to three of them, more for a route with more corners: the
/// rest stay. From the last corner kept, the route is found as for a connector that is being drawn, around the
/// shapes in its way, and the corners looked at stay too unless the route without them is plainly simpler. Another
/// route than an elbow keeps `corners` as they are.
pub fn waypoints_reattached(
    doc: &Document,
    symbols: &SymbolBoxes,
    route: Route,
    ends: [(Attachment, Option<NodeId>); 2],
    corners: &[Point],
    last: bool,
) -> Vec<Point> {
    let ([from, to], ends) = (ends.map(|end| end.0), ends.map(|end| end.1));
    let waypoints = corners;
    if !matches!(route, Route::Elbow | Route::Rounded) || waypoints.is_empty() {
        return waypoints.to_vec();
    }
    // Looked at from the end that stayed to the end that moved.
    let (stays, moves, ids) = if last { (from, to, ends) } else { (to, from, [ends[1], ends[0]]) };
    let kept: Vec<Point> = if last { waypoints.to_vec() } else { waypoints.iter().rev().copied().collect() };
    let (own, others) = in_the_way(doc, symbols, [stays, moves], ids);
    let cost = |corners: &[Point]| {
        let length: f64 = corners.windows(2).map(|leg| leg[0].distance(leg[1])).sum();
        let turns = corners.len().saturating_sub(2) as f64;
        let back = corners.windows(3).filter(|w| (w[1] - w[0]).dot(w[2] - w[1]) < 0.0 && (w[1] - w[0]).cross(w[2] - w[1]).abs() < 1e-9).count();
        let crossed = own.iter().flatten().chain(&others).filter(|r| around::crosses(corners, r)).count();
        length + sides::BEND_COST * turns + 1e6 * (back + crossed) as f64
    };
    let mut best: Option<(f64, Vec<Point>)> = None;
    let open = kept.len().div_ceil(2).min(3);
    for keep in (kept.len() - open..=kept.len()).rev() {
        let head = &kept[..keep];
        let lead = match head {
            [] => stays,
            [only] => Attachment { at: *only, direction: *only - stays.at },
            [.., before, at] => Attachment { at: *at, direction: *at - *before },
        };
        let own_here = if keep == 0 { own } else { [None, own[1]] };
        let mut through = head.to_vec();
        through.extend(around_these(lead, moves, own_here, &others));
        let corners = elbow_through(stays, moves, &through);
        let price = cost(&corners);
        // A route that keeps more of the waypoints wins over a new one that saves less than a corner.
        if best.as_ref().is_none_or(|(least, _)| price + sides::BEND_COST < *least) {
            best = Some((price, corners));
        }
    }
    let Some((_, corners)) = best else { return waypoints.to_vec() };
    // A leg that overshoots the moved end and runs back to it is cut to where it turns.
    let corners = around::without_spikes(corners);
    let mut inner = corners[1..corners.len().max(2) - 1].to_vec();
    if !last {
        inner.reverse();
    }
    if inner.len() > MAX_WAYPOINTS { waypoints.to_vec() } else { inner }
}

/// The object's extent in document coordinates if a connector can attach to it.
pub fn target_bounds(doc: &Document, node: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    PortFrame::new(doc, node, symbols, false)?.extent()
}

/// An estimate of the route between two candidate sides: its length, a charge for each corner,
/// and a larger charge for a side that faces away from the other end.
fn side_cost(a: Attachment, b: Attachment) -> f64 {
    use sides::{BEND_COST, Heading, LEAD};
    let (ha, hb) = (Heading::of(a.direction), Heading::of(b.direction));
    let out = |end: Attachment, heading: Option<Heading>| heading.map_or(end.at, |h| end.at + h.vec() * LEAD);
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
    // Judged from the ports themselves: the leads of two close shapes pass each other, which would turn the facing
    // sides away from each other.
    let apart = b.at - a.at;
    let turned_away = f64::from(u8::from(behind(ha, apart))) + f64::from(u8::from(behind(hb, -apart)));
    between.x.abs() + between.y.abs() + BEND_COST * bends + 4.0 * BEND_COST * turned_away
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
    /// The corner radius of a [`Route::Rounded`] route, in document units, in place of the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
}

impl Connector {
    /// The corners of this connector's elbow as `path` draws it ([`drawn_corners`]), when both its ends are free
    /// and that is not the route its ends and `waypoints` give: the connector was turned or flipped, which moves
    /// its path and keeps its legs. Also the drawn corners of a copy that keeps its path
    /// ([`Connector::keep_copied_route`]), whose attached end would give another route. `None` for another route,
    /// and for an elbow that is drawn as it is routed.
    pub fn turned_corners(&self, path: &PathData, waypoints: &[Point]) -> Option<Vec<Point>> {
        if !matches!(self.route, Route::Elbow | Route::Rounded) {
            return None;
        }
        if self.keep_copied_route {
            return drawn_corners(&path.to_bezpath());
        }
        if self.start.is_some() || self.end.is_some() {
            return None;
        }
        let [a, b] = ends(path)?;
        let routed = self.route.path_through(Attachment::free(a), Attachment::free(b), waypoints, self.radius).to_bezpath();
        let drawn = path.to_bezpath();
        let points = |path: &BezPath| path.elements().iter().filter_map(|el| el.end_point()).collect::<Vec<_>>();
        let (was, now) = (points(&routed), points(&drawn));
        if was.len() == now.len() && was.iter().zip(&now).all(|(p, q)| p.distance(*q) <= 1e-6) {
            return None;
        }
        drawn_corners(&drawn)
    }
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
            // An automatic end is at one of the sides, whichever its other end made it take.
            let matches =
                |object: &Node, frame: PortFrame| frame.choices(object, binding.port).iter().any(|place| place.at.distance(end) < PLACED_ROUNDING);
            if let Some(frames) = group_ports.get(&binding.object) {
                return frames.iter().find_map(|&(object, frame)| matches(object, frame).then_some(Binding { object: object.id, ..binding }));
            }
            let target = held.get(&binding.object).copied().flatten().or_else(|| self.node(binding.object))?;
            matches(target, PortFrame::of(target, &boxes)?).then_some(binding)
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
}

/// Measures the port frames of a group's descendants in paint order, without those of clipping paths.
fn group_port_frames<'a>(group: &'a Node, boxes: &SymbolBoxes) -> Option<(NodeId, Vec<(&'a Node, PortFrame)>)> {
    if !matches!(group.kind, NodeKind::Group { .. }) {
        return None;
    }
    let mut frames = vec![];
    add_port_frames_inside(group, boxes, &mut frames);
    Some((group.id, frames))
}

/// Adds the port frames of the descendants of `n` to `frames`. A clipping path, with all in it, has no
/// ports to attach to, also when it is a compound path or has no mark of its own ([`PortFrame::new`]).
fn add_port_frames_inside<'a>(n: &'a Node, boxes: &SymbolBoxes, frames: &mut Vec<(&'a Node, PortFrame)>) {
    let clip = n.clipping_path_index();
    for (i, child) in n.children().into_iter().flatten().enumerate() {
        if Some(i) != clip {
            frames.extend(PortFrame::of(child, boxes).map(|frame| (&**child, frame)));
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
            radius: None,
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
    fn an_outline_port_stays_at_its_place_on_the_path_and_points_away_from_the_shape() {
        let mut doc = Document::new(1000.0, 1000.0);
        let object = insert_box(&mut doc, 400.0, 400.0);
        let symbols = doc.symbol_boxes();
        let center = Point::new(450.0, 430.0);
        let segments = doc.node(object).unwrap().path_data().unwrap().to_bezpath().segments().count() as u32;
        assert_eq!(segments, 4);
        for segment in 0..segments {
            for t in [0.1, 0.25, 0.8] {
                let binding = Binding { object, port: Port::Outline { segment, t } };
                let (at, out) = binding.resolve(&doc, &symbols).unwrap();
                let on_edge =
                    (at.x - 400.0).abs() < 1e-9 || (at.x - 500.0).abs() < 1e-9 || (at.y - 400.0).abs() < 1e-9 || (at.y - 460.0).abs() < 1e-9;
                assert!(on_edge && (out.hypot() - 1.0).abs() < 1e-9, "{segment} {t}: {at:?} {out:?}");
                assert!((at + out * 5.0).distance(center) > at.distance(center), "{segment} {t}: {out:?} points into the shape");
                let saved = serde_json::to_value(binding).unwrap();
                assert_eq!(serde_json::from_value::<Binding>(saved).unwrap(), binding);
            }
        }
        let binding = Binding { object, port: Port::Outline { segment: 1, t: 0.25 } };
        let before = binding.resolve(&doc, &symbols).unwrap().0;
        let turn = Affine::rotate_about(0.5, center) * Affine::translate((30.0, -20.0));
        doc.node_mut(object).unwrap().transform(turn, false);
        let after = binding.resolve(&doc, &doc.symbol_boxes()).unwrap().0;
        assert!(after.distance(turn * before) < 1e-9, "the port moves and turns with its shape");
        for port in [Port::Outline { segment: 9, t: 0.5 }, Port::Outline { segment: 0, t: f64::NAN }] {
            assert!(Binding { object, port }.resolve(&doc, &doc.symbol_boxes()).is_none(), "{port:?}");
        }
    }

    #[test]
    fn a_rounded_elbow_keeps_the_elbows_ends_and_replaces_each_corner_with_an_arc() {
        let (a, b) = (Point::new(100.0, 100.0), Point::new(300.0, 220.0));
        for (a_dir, b_dir) in [(Vec2::new(1.0, 0.0), Vec2::new(-1.0, 0.0)), (Vec2::new(0.0, 1.0), Vec2::new(-1.0, 0.0)), (Vec2::ZERO, Vec2::ZERO)] {
            let sharp: Vec<_> = Route::Elbow.path(a, b, a_dir, b_dir).subpaths[0].anchors.iter().map(|anchor| anchor.p).collect();
            let round: Vec<_> = Route::Rounded.path(a, b, a_dir, b_dir).subpaths[0].anchors.iter().map(|anchor| anchor.p).collect();
            assert_eq!((round[0], round[round.len() - 1]), (a, b), "rounding keeps both ends");
            assert_eq!(round.len(), 2 * (sharp.len() - 2) + 2, "each corner becomes an arc between two points");
            assert!(sharp[1..sharp.len() - 1].iter().all(|corner| round.iter().all(|p| p.distance(*corner) > 1.0)), "no sharp corner is left");
        }
        // Ends on one line have no corner to round, and a file that named the route by its earlier name still opens.
        assert_eq!(Route::Rounded.path(a, Point::new(300.0, 100.0), Vec2::new(1.0, 0.0), Vec2::new(-1.0, 0.0)).subpaths[0].anchors.len(), 2);
        assert_eq!(serde_json::from_str::<Route>("\"orthogonal\"").unwrap(), Route::Elbow);
        assert_eq!(serde_json::to_string(&Route::Rounded).unwrap(), "\"rounded\"");
    }

    #[test]
    fn a_new_elbow_goes_around_a_shape_in_its_way_and_stays_plain_where_nothing_is() {
        let mut doc = Document::new(1000.0, 1000.0);
        let (a, b) = (insert_box(&mut doc, 100.0, 400.0), insert_box(&mut doc, 700.0, 400.0));
        let auto = |object| Some(Binding { object, port: Port::Auto });
        let around = |doc: &Document, route: Route| {
            let symbols = doc.symbol_boxes();
            let [from, to] = attach(doc, &symbols, [(auto(a), Point::ZERO), (auto(b), Point::ZERO)], true).map(Option::unwrap);
            let waypoints = waypoints_around(doc, &symbols, route, from, to, [Some(a), Some(b)]);
            let corners: Vec<Point> =
                Route::Elbow.path_through(from, to, &waypoints, None).to_bezpath().elements().iter().filter_map(|el| el.end_point()).collect();
            (waypoints, corners)
        };
        assert!(around(&doc, Route::Elbow).0.is_empty(), "nothing is in the way of the plain elbow");
        let blocker = insert_box(&mut doc, 400.0, 400.0);
        let symbols = doc.symbol_boxes();
        let wall = target_bounds(&doc, doc.node(blocker).unwrap(), &symbols).unwrap();
        let (waypoints, corners) = around(&doc, Route::Elbow);
        assert!(!waypoints.is_empty() && !around::crosses(&corners, &wall), "{corners:?} passes around {wall:?}");
        assert_eq!(around(&doc, Route::Rounded).0, waypoints, "a rounded elbow takes the same way");
        assert!(around(&doc, Route::Straight).0.is_empty() && around(&doc, Route::Curved).0.is_empty(), "the other routes stay direct");
        // Ends on the centers of their shapes go around the shape between them too.
        let center = |object| Some(Binding { object, port: Port::Center });
        let [from, to] = attach(&doc, &symbols, [(center(a), Point::ZERO), (center(b), Point::ZERO)], true).map(Option::unwrap);
        let through = waypoints_around(&doc, &symbols, Route::Elbow, from, to, [Some(a), Some(b)]);
        let corners: Vec<Point> =
            Route::Elbow.path_through(from, to, &through, None).to_bezpath().elements().iter().filter_map(|el| el.end_point()).collect();
        assert!(!through.is_empty() && !around::crosses(&corners, &wall), "{corners:?}");
        // A hidden shape is not in the way.
        doc.node_mut(blocker).unwrap().visible = false;
        assert!(around(&doc, Route::Elbow).0.is_empty());
    }

    /// A shape that a clipping mask hides is not in the way; the part of it the mask shows is.
    #[test]
    fn an_elbow_goes_around_only_what_a_clipping_mask_shows() {
        let mut doc = Document::new(1000.0, 1000.0);
        let (a, b) = (insert_box(&mut doc, 100.0, 400.0), insert_box(&mut doc, 700.0, 400.0));
        let (mask, blocker) = (insert_box(&mut doc, 400.0, 100.0), insert_box(&mut doc, 400.0, 400.0));
        let group = doc.wrap(&[mask, blocker], |children| Node::new(NodeId(9000), NodeKind::Group { children, clip: true })).unwrap();
        assert_eq!(doc.node(group).unwrap().clipping_path().map(|path| path.id), Some(mask));
        let auto = |object| Some(Binding { object, port: Port::Auto });
        let around = |doc: &Document| {
            let symbols = doc.symbol_boxes();
            let [from, to] = attach(doc, &symbols, [(auto(a), Point::ZERO), (auto(b), Point::ZERO)], true).map(Option::unwrap);
            waypoints_around(doc, &symbols, Route::Elbow, from, to, [Some(a), Some(b)])
        };
        assert!(around(&doc).is_empty(), "the mask is away from the route and hides the shape between the ends");
        doc.node_mut(group).unwrap().set_clips(false);
        assert!(!around(&doc).is_empty(), "released, the shape is in the way again");
    }

    /// A rounded route around a shape takes a smaller radius than the one asked for when a corner that wide would
    /// cut through the shape.
    #[test]
    fn a_rounded_route_around_a_shape_takes_a_radius_that_stays_clear_of_it() {
        let mut doc = Document::new(1000.0, 1000.0);
        let square = |x: f64, y: f64, side: f64| LiveShape::Rectangle {
            w: side,
            h: side,
            xf: Affine::translate((x, y)),
            radii: [0.0; 4],
            kinds: Default::default(),
            radii_relative: false,
        };
        // Two boxes level with the middle of a 200 pt square, each 24 pt from it.
        let a = insert_live(&mut doc, square(316.0, 480.0, 60.0));
        let b = insert_live(&mut doc, square(624.0, 480.0, 60.0));
        let blocker = Rect::new(400.0, 410.0, 600.0, 610.0);
        insert_live(&mut doc, square(blocker.x0, blocker.y0, 200.0));
        let symbols = doc.symbol_boxes();
        let auto = |object| Some(Binding { object, port: Port::Auto });
        let [from, to] = attach(&doc, &symbols, [(auto(a), Point::ZERO), (auto(b), Point::ZERO)], true).map(Option::unwrap);
        let waypoints = waypoints_around(&doc, &symbols, Route::Rounded, from, to, [Some(a), Some(b)]);
        assert!(!waypoints.is_empty(), "the square is in the way");
        let cuts = |radius: Option<f64>| {
            let mut inside = false;
            craft_geom::flatten(Route::Rounded.path_through(from, to, &waypoints, radius).to_bezpath(), 0.1, |el| {
                inside |= el.end_point().is_some_and(|p| blocker.inset(-0.01).contains(p));
            });
            inside
        };
        assert!(cuts(Some(60.0)), "a corner with a radius of 60 passes through the square");
        let ends = [(from, Some(a)), (to, Some(b))];
        let fits = radius_around(&doc, &symbols, Route::Rounded, ends, &waypoints, Some(60.0));
        assert!(fits.is_some_and(|radius| radius > 0.0 && radius < 60.0), "{fits:?}");
        assert!(!cuts(fits), "the radius it takes stays clear of the square");
        assert_eq!(radius_around(&doc, &symbols, Route::Rounded, ends, &waypoints, Some(4.0)), Some(4.0), "a small radius is kept");
        assert_eq!(radius_around(&doc, &symbols, Route::Elbow, ends, &waypoints, Some(60.0)), Some(60.0), "sharp corners cut nothing");
    }

    /// An end attached to a whole triangle is on its outline, where the line from the middle of the facing side of
    /// its box toward its center meets it, and leaves in the direction of that side. So is one attached to a
    /// compound path of the triangle and a small shape inside it.
    #[test]
    fn an_automatic_end_on_a_triangle_is_on_its_outline() {
        for is_compound in [false, true] {
            let mut doc = Document::new(1000.0, 1000.0);
            let outline = craft_geom::PathData::from_bezpath(&BezPath::from_svg("M 500 300 L 600 500 L 400 500 Z").unwrap());
            let mut node = Node::path(doc.alloc_id(), outline.clone(), Appearance::default_art());
            if is_compound {
                let inner = craft_geom::shapes::rectangle(Rect::new(480.0, 420.0, 520.0, 460.0));
                let inner = Node::path(doc.alloc_id(), inner, Appearance::default_art());
                let children = vec![std::sync::Arc::new(node), std::sync::Arc::new(inner)];
                node = Node::new(doc.alloc_id(), NodeKind::Compound { children, rule: craft_geom::FillRule::EvenOdd });
            }
            let triangle = doc.insert(Some(doc.layers[0].id), usize::MAX, node).unwrap();
            let symbols = doc.symbol_boxes();
            let auto = Some(Binding { object: triangle, port: Port::Auto });
            for (other, out) in [(Point::new(100.0, 400.0), Vec2::new(-1.0, 0.0)), (Point::new(900.0, 400.0), Vec2::new(1.0, 0.0))] {
                let [end, _] = attach(&doc, &symbols, [(auto, Point::ZERO), (None, other)], true);
                let end = end.unwrap();
                assert!((end.direction - out).hypot() < 1e-9, "compound {is_compound}: it leaves toward the other end: {end:?}");
                let gap = outline.to_bezpath().segments().map(|piece| piece.nearest(end.at, 1e-6).distance_sq).fold(f64::INFINITY, f64::min);
                assert!(gap < 1e-9, "compound {is_compound}: on the outline of the triangle: {end:?}");
                assert!((end.at.x - 500.0).abs() < 99.0, "compound {is_compound}: inside the side of the box, 100 from the middle: {end:?}");
                assert!((end.at.y - 400.0).abs() < 1e-6, "compound {is_compound}: level with the middle of the side: {end:?}");
            }
        }
    }

    /// An end attached to a whole ring is on its outer edge from every side, however the ring is turned: the hole
    /// is never the first edge met.
    #[test]
    fn an_automatic_end_on_a_turned_ring_is_on_its_outer_edge() {
        let center = Point::new(300.0, 300.0);
        let ring = "M 200 200 H 400 V 400 H 200 Z M 250 250 H 350 V 350 H 250 Z";
        // The corners of the hole are the farthest the hole reaches from the center.
        let hole = center.distance(Point::new(350.0, 350.0));
        for step in 0..72 {
            let angle = f64::from(step) * 5.0_f64.to_radians() + 1e-3 * f64::from(step);
            let mut doc = Document::new(1000.0, 1000.0);
            let path = craft_geom::PathData::from_bezpath(&BezPath::from_svg(ring).unwrap());
            let mut node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            node.transform(Affine::rotate_about(angle, center), false);
            let object = doc.insert(Some(doc.layers[0].id), usize::MAX, node).unwrap();
            let symbols = doc.symbol_boxes();
            let auto = Some(Binding { object, port: Port::Auto });
            for side in 0..4 {
                let toward = angle + f64::from(side) * std::f64::consts::FRAC_PI_2;
                let other = center + Vec2::new(toward.cos(), toward.sin()) * 600.0;
                let [end, _] = attach(&doc, &symbols, [(auto, Point::ZERO), (None, other)], true);
                let end = end.unwrap();
                assert!(end.at.distance(center) > hole, "turned {angle}, side {side}: outside the hole: {end:?}");
                assert!(end.at.distance(other) < center.distance(other), "turned {angle}, side {side}: on the side that faces the other end");
            }
        }
    }

    #[test]
    fn an_elbow_between_ends_that_face_the_same_way_passes_beyond_both() {
        let down = Vec2::new(0.0, 1.0);
        let (a, b) = (Point::new(100.0, 200.0), Point::new(400.0, 180.0));
        let corners: Vec<Point> = Route::Elbow.path(a, b, down, down).subpaths[0].anchors.iter().map(|anchor| anchor.p).collect();
        assert_eq!(corners.len(), 4);
        assert!(corners[1].y > a.y.max(b.y) && corners[1].y == corners[2].y, "the level leg is below both ends: {corners:?}");
        let right = Vec2::new(1.0, 0.0);
        let corners: Vec<Point> = Route::Elbow.path(a, b, right, right).subpaths[0].anchors.iter().map(|anchor| anchor.p).collect();
        assert!(corners[1].x > a.x.max(b.x) && corners[1].x == corners[2].x, "the upright leg is right of both ends: {corners:?}");
    }

    #[test]
    fn an_elbow_whose_end_has_moved_past_a_waypoint_does_not_run_out_to_it_and_back() {
        let down = |x: f64| Attachment { at: Point::new(x, 100.0), direction: Vec2::new(0.0, 1.0) };
        let to = Attachment { at: Point::new(500.0, 200.0), direction: Vec2::new(-1.0, 0.0) };
        let waypoints = [Point::new(100.0, 300.0), Point::new(400.0, 300.0)];
        let doubles_back =
            |corners: &[Point]| corners.windows(3).any(|w| (w[1] - w[0]).cross(w[2] - w[1]).abs() < 1e-9 && (w[1] - w[0]).dot(w[2] - w[1]) < 0.0);
        // Above its first waypoint the route comes straight down to it.
        assert!(!doubles_back(&elbow_through(down(100.0), to, &waypoints)));
        // Moved to the right of it, the route turns where it meets the leg to the next waypoint.
        let moved = elbow_through(down(200.0), to, &waypoints);
        assert!(!doubles_back(&moved), "{moved:?}");
        assert!(moved.iter().all(|p| p.x >= 200.0 - 1e-9), "nothing left of the end: {moved:?}");
        assert!(
            moved.windows(2).any(|leg| leg[0].y == 300.0 && leg[1].y == 300.0 && leg[1].x >= 400.0),
            "the leg through the next waypoint stays: {moved:?}"
        );
    }

    #[test]
    fn a_reattached_end_takes_a_new_way_for_the_corners_beside_it_and_keeps_the_rest() {
        let mut doc = Document::new(1000.0, 1000.0);
        let (a, b) = (insert_box(&mut doc, 100.0, 400.0), insert_box(&mut doc, 700.0, 400.0));
        let symbols = doc.symbol_boxes();
        let side = |object, port| Binding { object, port }.resolve(&doc, &symbols).map(|(at, direction)| Attachment { at, direction }).unwrap();
        let (from, to) = (side(a, Port::Right), side(b, Port::Left));
        // A long way round, below both boxes, with six corners.
        let detour = [(300.0, 430.0), (300.0, 600.0), (450.0, 600.0), (450.0, 700.0), (600.0, 700.0), (600.0, 430.0)].map(Point::from);
        let was = elbow_through(from, to, &detour);
        assert_eq!(&was[1..was.len() - 1], detour, "each corner is a waypoint");
        // The end moves to the top of its box. The corners beside it are found again; the ones by the start stay.
        let top = side(b, Port::Top);
        let now = waypoints_reattached(&doc, &symbols, Route::Elbow, [(from, Some(a)), (top, Some(b))], &detour, true);
        assert_eq!(now[..2], detour[..2], "the corners far from the moved end stay: {now:?}");
        let route = elbow_through(from, top, &now);
        let wall = target_bounds(&doc, doc.node(b).unwrap(), &symbols).unwrap();
        assert!(!around::crosses(&route, &wall), "the new end is reached from outside its box: {route:?}");
        // The start moved instead: the corners by the end stay.
        let from_top = side(a, Port::Top);
        let now = waypoints_reattached(&doc, &symbols, Route::Elbow, [(from_top, Some(a)), (to, Some(b))], &detour, false);
        assert_eq!(now[now.len() - 2..], detour[4..], "{now:?}");
        // An end moved to where the last leg would overshoot it and run back leaves no such leg.
        let bent = [Point::new(300.0, 430.0), Point::new(300.0, 600.0)];
        let under = Attachment { at: Point::new(500.0, 600.0), direction: Vec2::new(-1.0, 0.0) };
        let far = Attachment { at: Point::new(200.0, 600.0), direction: Vec2::new(1.0, 0.0) };
        for end in [under, far] {
            let now = waypoints_reattached(&doc, &symbols, Route::Elbow, [(from, Some(a)), (end, None)], &bent, true);
            let route = elbow_through(from, end, &now);
            let back = |w: &[Point]| (w[1] - w[0]).cross(w[2] - w[1]).abs() < 1e-9 && (w[1] - w[0]).dot(w[2] - w[1]) < 0.0;
            assert!(!route.windows(3).any(back), "{route:?}");
        }
        // A straight route keeps what it has.
        assert_eq!(waypoints_reattached(&doc, &symbols, Route::Straight, [(from, Some(a)), (top, Some(b))], &detour, true), detour);
    }

    #[test]
    fn a_route_passes_through_its_waypoints_and_offers_a_new_one_on_each_piece() {
        use craft_geom::kurbo::ParamCurveNearest;
        let from = Attachment { at: Point::new(100.0, 100.0), direction: Vec2::new(1.0, 0.0) };
        let to = Attachment { at: Point::new(300.0, 220.0), direction: Vec2::new(-1.0, 0.0) };
        let waypoints = [Point::new(160.0, 40.0), Point::new(240.0, 300.0)];
        for route in [Route::Straight, Route::Curved, Route::Elbow, Route::Rounded] {
            let path = route.path_through(from, to, &waypoints, None).to_bezpath();
            let near = |p: Point| path.segments().map(|piece| piece.nearest(p, 1e-6).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
            // A waypoint the route turns at is cut by less than the corner's radius when the corner is rounded.
            let cut = if route == Route::Rounded { CORNER_RADIUS } else { 1e-6 };
            assert!(waypoints.iter().all(|w| near(*w) < cut), "{route:?} passes through each waypoint");
            // No leg runs straight back along the one before it.
            let corners: Vec<Point> =
                Route::Elbow.path_through(from, to, &waypoints, None).to_bezpath().elements().iter().filter_map(|el| el.end_point()).collect();
            assert!(corners.windows(3).all(|w| (w[1] - w[0]).cross(w[2] - w[1]) != 0.0 || (w[1] - w[0]).dot(w[2] - w[1]) > 0.0), "{corners:?}");
            let middles = route.span_middles(from, to, &waypoints);
            assert_eq!(middles.len(), waypoints.len() + 1, "{route:?} has one piece more than it has waypoints");
            // A rounded corner may cut the middle of a short piece by less than its radius.
            assert!(middles.iter().all(|m| near(*m) < 8.0), "{route:?} offers each new waypoint on the route");
            assert_eq!(route.path_through(from, to, &[], None), route.path_between(from, to));
        }
        // One waypoint of an elbow between two sides sets where the middle leg runs.
        let moved: Vec<_> = Route::Elbow.path_through(from, to, &[Point::new(130.0, 180.0)], None).subpaths[0].anchors.iter().map(|a| a.p).collect();
        assert_eq!(moved, [from.at, Point::new(130.0, 100.0), Point::new(130.0, 220.0), to.at]);
        // A larger radius rounds more, and none leaves the elbow.
        let wide = Route::Rounded.path_through(from, to, &[], Some(30.0)).to_bezpath();
        let tight = Route::Rounded.path_through(from, to, &[], None).to_bezpath();
        let corner = Point::new(200.0, 100.0);
        let gap = |path: &BezPath| path.segments().map(|piece| piece.nearest(corner, 1e-6).distance_sq).fold(f64::INFINITY, f64::min);
        assert!(gap(&wide) > gap(&tight));
        assert_eq!(Route::Rounded.path_through(from, to, &[], Some(0.0)), Route::Elbow.path_between(from, to));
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
                radius: None,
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
            radius: None,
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

    /// Art with a labeled connector twice, as a Repeat has it: once the second copy has IDs of its own, its label
    /// names its own connector.
    #[test]
    fn repeated_art_keeps_each_label_with_its_own_connector() {
        use std::sync::Arc;
        for grouped in [false, true] {
            let mut doc = Document::new(500.0, 500.0);
            let mut first = joined(&mut doc, 0.0);
            let mut label = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(60.0, 5.0, 80.0, 15.0)), Appearance::default_art());
            label.extras_mut().connector_label = Some(Label { connector: first[2].id, at: 0.5, offset: Vec2::ZERO, placed: Point::new(70.0, 10.0) });
            first.push(Arc::new(label));
            let second = first.clone();
            let children =
                if grouped { [first, second].map(|art| Arc::new(Node::group(doc.alloc_id(), art))).to_vec() } else { [first, second].concat() };
            let mut art = Node::group(doc.alloc_id(), children);
            doc.with_connectors_kept(&mut art, |doc, art| {
                let children = art.children_mut().unwrap();
                let repeated = if grouped { Arc::make_mut(&mut children[1]).children_mut().unwrap().as_mut_slice() } else { &mut children[4..] };
                repeated.iter_mut().for_each(|n| Arc::make_mut(n).id = doc.alloc_id());
            });
            let children = art.children().unwrap();
            let kept: Vec<Arc<Node>> =
                if grouped { children.iter().flat_map(|group| group.children().unwrap().clone()).collect() } else { children.clone() };
            assert_ne!(kept[2].id, kept[6].id);
            for copy in kept.chunks(4) {
                assert_eq!(copy[3].extras().connector_label.map(|label| label.connector), Some(copy[2].id), "grouped: {grouped}");
            }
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

    /// Art with a symbol instance on the left, a rectangle on the right and a connector from the instance, by an
    /// automatic port, to a place on the rectangle's outline. Returns the art, the connector's id, and where its
    /// ends are on the layers.
    fn automatic_to_outline(doc: &mut Document) -> (Vec<std::sync::Arc<Node>>, NodeId, [Point; 2]) {
        use crate::Symbol;
        use std::sync::Arc;
        let art = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::default_art());
        doc.symbols.push(Symbol { name: "S".into(), dynamic: false, art: Arc::new(art) });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((10.0, 100.0)) });
        let shape = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(200.0, 90.0, 260.0, 150.0)), Appearance::default_art());
        let start = Binding { object: instance.id, port: Port::Auto };
        // A place a third of the way along each segment in turn: the first that faces the instance is used.
        let boxes = doc.symbol_boxes();
        let end = (0..4)
            .map(|segment| Binding { object: shape.id, port: Port::Outline { segment, t: 0.3 } })
            .find(|end| end.resolve_on(&shape, &boxes).is_some_and(|(_, out)| out.x < -0.5))
            .unwrap();
        drop(boxes);
        let layer = doc.default_layer().unwrap();
        let (instance, shape) = (doc.insert(Some(layer), 0, instance).unwrap(), doc.insert(Some(layer), 1, shape).unwrap());
        let boxes = doc.symbol_boxes();
        let placed = attach(doc, &boxes, [(Some(start), Point::ZERO), (Some(end), Point::ZERO)], false).map(Option::unwrap);
        drop(boxes);
        let mut wire = Node::path(doc.alloc_id(), Route::Straight.path_between(placed[0], placed[1]), Appearance::default_art());
        wire.extras_mut().connector =
            Some(Connector { route: Route::Straight, start: Some(start), end: Some(end), keep_copied_route: false, radius: None });
        let id = wire.id;
        let parts = vec![Arc::new(doc.node(instance).unwrap().clone()), Arc::new(doc.node(shape).unwrap().clone()), Arc::new(wire)];
        (parts, id, placed.map(|end| end.at))
    }

    /// An automatic end and an end on an outline are where the layers have them, not at the centers of their
    /// objects, in art that is drawn as a copy: both ends stay attached.
    #[test]
    fn automatic_and_outline_ends_stay_attached_in_a_drawn_copy() {
        let mut doc = Document::new(500.0, 500.0);
        let (parts, wire, _) = automatic_to_outline(&mut doc);
        let was = parts[2].extras().connector.unwrap();
        let mut art = Node::group(doc.alloc_id(), parts);

        doc.release_moved_connector_ends(&mut art);

        let mut now = None;
        art.walk(&mut |node| now = now.or(node.extras().connector.filter(|_| node.id == wire)));
        let now = now.unwrap();
        assert_eq!((now.start, now.end), (was.start, was.end));
    }

    /// A connector in stored art whose symbol instance moved is routed to the side of the instance that faces
    /// its other end and to its place on the outline, as on the layers, not to the two centers.
    #[test]
    fn automatic_and_outline_ends_in_stored_art_are_routed_as_on_the_layers() {
        let mut doc = Document::new(500.0, 500.0);
        let (mut parts, wire, placed) = automatic_to_outline(&mut doc);
        // The instance moves down and the connector's path is left behind.
        let by = Vec2::new(0.0, 30.0);
        std::sync::Arc::make_mut(&mut parts[0]).transform(Affine::translate(by), false);
        let boxes = doc.symbol_boxes();
        let roots: Vec<&Node> = parts.iter().map(|part| &**part).collect();
        let targets = Targets::new(&roots, Space { boxes: &boxes, actual: Affine::IDENTITY });
        let connector = parts[2].extras().connector.unwrap();

        let route = targets.moved_route(wire, connector, parts[2].path_data().unwrap()).unwrap();

        let [start, end] = ends(&route).unwrap();
        let (center, _) = Binding { object: parts[0].id, port: Port::Center }.resolve_on(&parts[0], &boxes).unwrap();
        let (middle, _) = Binding { object: parts[1].id, port: Port::Center }.resolve_on(&parts[1], &boxes).unwrap();
        assert!(start.distance(center) > 1.0 && end.distance(middle) > 1.0, "{start:?} {end:?}");
        // The end on the outline has not moved, and the start is on a side of the instance where it is now.
        assert!(end.distance(placed[1]) < 1e-9, "{end:?}");
        assert!(start.distance(placed[0]) > 1.0 && (start.x - center.x).abs().max((start.y - center.y).abs()) > 5.0, "{start:?}");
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
