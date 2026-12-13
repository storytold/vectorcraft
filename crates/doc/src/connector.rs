//! A connector is a path with optional bindings to ports on other objects.

use craft_geom::{Affine, BezPath, PathData, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

use crate::{Document, LiveShape, NodeId, NodeKind, SymbolBoxes};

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
        let node = doc.node(self.object)?;
        if node.extras().connector.is_some() || node.is_ruler_guide() {
            return None;
        }
        let (bounds, xf) = match (&node.kind, node.live_shape()) {
            (_, Some(LiveShape::Rectangle { w, h, xf, .. } | LiveShape::Ellipse { w, h, xf, .. })) => (Rect::new(0.0, 0.0, *w, *h), *xf),
            (_, Some(LiveShape::Polygon { radius, xf, .. })) => (Rect::new(-radius, -radius, *radius, *radius), *xf),
            (_, Some(LiveShape::Star { r1, r2, xf, .. })) => {
                let radius = r1.max(*r2);
                (Rect::new(-radius, -radius, radius, radius), *xf)
            }
            (NodeKind::SymbolInstance { symbol, xf }, _) => (symbols.art(symbol)?.geometric, *xf),
            (NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }, _) => {
                let bounds = node.geometric_bounds_with(symbols)?;
                (bounds, Affine::IDENTITY)
            }
            _ => return None,
        };
        let direction = self.port.direction();
        let center = bounds.center();
        let position = xf * (center + Vec2::new(bounds.width() * direction.x / 2.0, bounds.height() * direction.y / 2.0));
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
