//! A connector is a path with optional bindings to ports on other objects.

use craft_geom::{Affine, BezPath, PathData, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

use crate::{Document, LiveShape, Node, NodeId, NodeKind, SymbolBoxes};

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
        PortFrame::new(doc, doc.node(self.object)?, symbols)?.resolve(self.port)
    }

    /// Resolve the ports on one object, measuring its frame once.
    pub fn on_object(doc: &Document, node: &Node, symbols: &SymbolBoxes) -> impl Iterator<Item = (Self, Point, Vec2)> {
        let object = node.id;
        let frame = PortFrame::new(doc, node, symbols);
        Port::ALL.into_iter().filter_map(move |port| {
            let (point, direction) = frame?.resolve(port)?;
            Some((Self { object, port }, point, direction))
        })
    }
}

#[derive(Clone, Copy)]
struct PortFrame {
    bounds: Rect,
    xf: Affine,
    drawn_center: Option<Point>,
}

impl PortFrame {
    fn new(doc: &Document, node: &Node, symbols: &SymbolBoxes) -> Option<Self> {
        if node.extras().connector.is_some() || node.is_ruler_guide() {
            return None;
        }
        let live = node.live_shape();
        let (bounds, xf) = match (&node.kind, live) {
            (_, Some(LiveShape::Rectangle { w, h, xf, .. } | LiveShape::Ellipse { w, h, xf, .. })) => (Rect::new(0.0, 0.0, *w, *h), *xf),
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
                (path.bounds()?, *xf)
            }
            (NodeKind::SymbolInstance { symbol, xf }, _) => (symbols.art(symbol)?.geometric, *xf),
            (NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }, _) => {
                let oriented = doc.oriented_bounds_with(&[node.id], false, symbols)?;
                (oriented.rect, oriented.to_doc())
            }
            _ => return None,
        };
        Some(Self { bounds, xf, drawn_center: live.and_then(LiveShape::center) })
    }

    fn resolve(self, port: Port) -> Option<(Point, Vec2)> {
        let Self { bounds, xf, drawn_center } = self;
        let direction = port.direction();
        let center = bounds.center();
        let position = if port == Port::Center {
            drawn_center.unwrap_or(xf * center)
        } else {
            xf * (center + Vec2::new(bounds.width() * direction.x / 2.0, bounds.height() * direction.y / 2.0))
        };
        let direction = xf * (center + direction) - xf * center;
        let len = direction.hypot();
        position.is_finite().then_some((position, if len > 0.0 { direction / len } else { Vec2::ZERO }))
    }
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
                let side = if b.x >= a.x { Vec2::new(1.0, 0.0) } else { Vec2::new(-1.0, 0.0) };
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, Node};

    fn insert_live(doc: &mut Document, shape: LiveShape) -> NodeId {
        let id = doc.alloc_id();
        let mut node = Node::path(id, shape.to_path(), Appearance::default_art());
        let NodeKind::Path { live, .. } = &mut node.kind else { unreachable!() };
        *live = Some(Box::new(shape));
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
        }
    }
}
