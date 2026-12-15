use craft_geom::kurbo::{ParamCurve, ParamCurveDeriv};
use craft_geom::{Affine, FillRule, PathData, Point, Vec2};
use vectorcraft_doc::{Document, Node, NodeKind};
use vectorcraft_render::effects;

/// The enclosed area and its center for closed vector artwork and outlined text. Unsupported
/// silhouettes fall back to the alignment bounds in the caller.
pub(super) fn of(doc: &Document, node: &Node, preview: bool) -> Option<(Point, f64)> {
    if preview && effects::preview::draws_geometry(&doc.symbol_boxes(), node) {
        return None;
    }
    let mut shapes = Vec::new();
    collect(doc, node, &mut shapes)?;
    let bounds = shapes.iter().filter_map(|(path, _)| path.bounds()).reduce(|a, b| a.union(b))?;
    let origin = bounds.center();
    for (path, _) in &mut shapes {
        path.transform(Affine::translate(-origin.to_vec2()));
    }
    let outline = match shapes.as_slice() {
        [(path, rule)] => craft_pathops::try_normalize(path, *rule).ok()?,
        _ => {
            let fills: Vec<_> = shapes.iter().map(|(path, rule)| (path, *rule)).collect();
            craft_pathops::try_unite_all(&fills).ok()?
        }
    };
    let (area, moment) = moments(&outline);
    let minimum = 64.0 * f64::EPSILON * bounds.area();
    if !area.is_finite() || area.abs() <= minimum {
        return None;
    }
    let center = origin + moment / area;
    center.is_finite().then_some((center, area.abs()))
}

fn collect(doc: &Document, node: &Node, shapes: &mut Vec<(PathData, FillRule)>) -> Option<()> {
    if !node.visible || node.opacity == 0.0 {
        return Some(());
    }
    if node.extras().mask.as_ref().is_some_and(|mask| !mask.disabled) || node.extras().perspective.is_some() {
        return None;
    }
    if node.is_compound_shape() {
        let hook = |member: &Node| effects::outline_object(Some(doc), member);
        let path = effects::compound_shape_area(Some(doc), node, Some(&hook))?;
        shapes.push((path, FillRule::NonZero));
        return Some(());
    }
    if let NodeKind::Group { children, clip: false, .. } = &node.kind {
        for child in children {
            collect(doc, child, shapes)?;
        }
        return Some(());
    }
    let (mut path, rule) = crate::cmd::pathops::node_path(node)?;
    if !node.appearance.has_drawn_fill() {
        path.subpaths.retain(|subpath| subpath.closed);
    }
    if !path.is_empty() {
        shapes.push((path, rule));
    }
    Some(())
}

/// Green's theorem gives the signed area and its first moments from the boundary. Five-point
/// Gauss–Legendre quadrature integrates the resulting polynomials exactly for cubic Béziers.
fn moments(path: &PathData) -> (f64, Vec2) {
    const SAMPLES: [(f64, f64); 5] = [
        (-0.906_179_845_938_664, 0.236_926_885_056_189),
        (-0.538_469_310_105_683, 0.478_628_670_499_366),
        (0.0, 0.568_888_888_888_889),
        (0.538_469_310_105_683, 0.478_628_670_499_366),
        (0.906_179_845_938_664, 0.236_926_885_056_189),
    ];
    let (mut area, mut moment) = (0.0, Vec2::ZERO);
    for segment in path.to_bezpath().segments() {
        let curve = segment.to_cubic();
        let derivative = curve.deriv();
        for (sample, weight) in SAMPLES {
            let t = (1.0 + sample) * 0.5;
            let p = curve.eval(t);
            let v = derivative.eval(t);
            area += weight * p.x * v.y * 0.5;
            moment += Vec2::new(p.x * p.x * v.y, -p.y * p.y * v.x) * (weight * 0.25);
        }
    }
    (area, moment)
}
