//! Places the linear and radial paints decoded by `craft-cdr` (provenance R86–R87, R91).

use craft_cdr::model::{FountainFill, FountainKind, Pt};
use kurbo::{Affine, Point, Rect, Vec2};
use vectorcraft_color::{GradientGeom, GradientKind};

/// The placement in document space, and whether it came from an explicit linear ramp. CDR's
/// angles and offsets point up: the gradient goes through the same page map as the shape.
pub(super) fn geometry(fill: &FountainFill, ends: Option<[Pt; 2]>, bounds: Rect, to_doc: Affine) -> Option<(GradientKind, GradientGeom, bool)> {
    let (w, h) = (bounds.width(), bounds.height());
    let center = bounds.center() + Vec2::new(fill.center_offset[0] * w, fill.center_offset[1] * h);
    let (sin, cos) = fill.angle.to_radians().sin_cos();
    let dir = Vec2::new(cos, sin);
    let (kind, start, end, aspect, map, explicit) = match fill.kind {
        FountainKind::Linear => {
            let (start, end, map, explicit) = if let Some([a, b]) = ends {
                (Point::new(a.x, a.y), Point::new(b.x, b.y), to_doc, true)
            } else {
                // Without a run from the reader, fit the ramp along its direction as for a VectorCraft box.
                let axis = dir * ((w * cos.abs() + h * sin.abs()) * fill.scale[0] / 2.0);
                (center - axis, center + axis, to_doc, false)
            };
            (GradientKind::Linear, start, end, 1.0, map, explicit)
        }
        FountainKind::Radial => {
            let (rx, ry) = (w * fill.scale[0] / 2.0, h * fill.scale[1] / 2.0);
            if rx <= 0.0 || ry <= 0.0 {
                return None;
            }
            (GradientKind::Radial, center, center + dir * rx, ry / rx, to_doc, false)
        }
        _ => return None,
    };
    if !map.determinant().is_finite() || map.determinant().abs() <= 1e-12 || !in_range(start) || !in_range(end) || !aspect.is_finite() {
        return None;
    }
    let mut geom = GradientGeom { start, end, aspect, focal: None };
    geom.transform(map, kind);
    let length = (geom.end - geom.start).hypot();
    let cross = length * geom.aspect;
    if !in_range(geom.start)
        || !in_range(geom.end)
        || length <= 1e-9
        || (kind == GradientKind::Radial && (!cross.is_finite() || cross <= 1e-9 || cross > crate::MAX_COORD))
    {
        return None;
    }
    if kind == GradientKind::Radial && geom.aspect < 1e-3 {
        // The renderer floors the cross-axis scale. Use the short axis as the vector instead:
        // exchanging the axes of a centered radial leaves all its ellipses unchanged.
        let unit = (geom.end - geom.start) / length;
        geom.end = geom.start + Vec2::new(-unit.y, unit.x) * cross;
        geom.aspect = length / cross;
        if !in_range(geom.end) {
            return None;
        }
    }
    Some((kind, geom, explicit))
}

fn in_range(p: Point) -> bool {
    p.x.abs() <= crate::MAX_COORD && p.y.abs() <= crate::MAX_COORD
}
