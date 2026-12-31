//! The connector routes in the art of a placed symbol variant. A variant's art is its base symbol's art with
//! the replacements in it, and with its connectors at the ports that the replacements have.

use std::sync::Arc;

use craft_geom::{PathData, Point, Rect};
use vectorcraft_color::{GradientGeom, GradientKind, Paint};
use vectorcraft_doc::connector::{Connector, PLACED_ROUNDING, Space, Targets};
use vectorcraft_doc::objects_on_path::{guide_of, place_along};
use vectorcraft_doc::{ChangedMasks, Node};
use vectorcraft_tools::builder::same_lp_paint;

/// `art`, a base symbol's art with replacements in it, with the routes that `shown`, the art of the variant,
/// has. Only a route that an edit of a symbol gives the connector too ([`Targets::placed_route`]) is taken from
/// there. The objects on such a connector are placed along it.
pub(super) fn with_routes_of(art: Arc<Node>, shown: &Node, space: Space) -> Arc<Node> {
    routed_tree(&art, shown, space, &mut ChangedMasks::default()).unwrap_or(art)
}

/// [`with_routes_of`] for art whose connectors name objects of the same art; `None` when it has the routes.
/// `masks` is for the whole art, whose objects go on sharing their opacity masks.
fn routed_tree(art: &Arc<Node>, shown: &Node, space: Space, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    routed(art, shown, &Targets::new(&[shown], space), masks)
}

fn routed(art: &Arc<Node>, shown: &Node, targets: &Targets, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    let mut copy = with_route(art, shown, targets);
    if let (Some(mask), Some(shown)) = (art.extras().mask.as_deref(), shown.extras().mask.as_deref())
        && let Some(made) = masks.changed(&mask.art, |art, masks| routed_tree(art, &shown.art, targets.space, masks))
        && let Some(mask) = copy.get_or_insert_with(|| (**art).clone()).extras_mut().mask.as_mut()
    {
        mask.art = made;
    }
    let (Some(children), Some(shown)) = (art.children(), shown.children()) else { return copy.map(Arc::new) };
    // The objects on a connector move with it before the connectors among them go to their own ports.
    let guide = guide_of(art).and_then(|guide| children.iter().position(|c| c.id == guide));
    for i in guide.into_iter().chain((0..children.len()).filter(|i| Some(*i) != guide)) {
        let now = copy.as_ref().and_then(Node::children).unwrap_or(children);
        let (Some(child), Some(shown)) = (now.get(i).cloned(), shown.get(i)) else { continue };
        let Some(made) = routed(&child, shown, targets, masks) else { continue };
        let moved = Some(i) == guide && made.path_data() != child.path_data();
        let group = copy.get_or_insert_with(|| (**art).clone());
        if let Some(place) = group.children_mut().and_then(|children| children.get_mut(i)) {
            *place = made;
        }
        if moved {
            place_along(art, group, targets.space.boxes, targets.space.actual);
        }
    }
    copy.map(Arc::new)
}

/// The connector `art` with the route it has in `shown`; `None` when it has that one, or `shown` has one that
/// `targets`, those in the variant's art, do not give.
fn with_route(art: &Node, shown: &Node, targets: &Targets) -> Option<Node> {
    let (own, new) = (art.extras().connector?, shown.extras().connector?);
    let (path, route) = (art.path_data()?, shown.path_data()?);
    if (own.start.is_none() && own.end.is_none()) || path == route || new.keep_copied_route {
        return None;
    }
    let actual = targets.space.actual;
    if !drawn_alike(&targets.placed_route(shown.id, new, path)?.transformed(actual), &route.transformed(actual)) {
        return None;
    }
    let mut copy = art.clone();
    copy.path_data_mut()?.clone_from(route);
    copy.extras_mut().connector = Some(Connector { keep_copied_route: false, ..own });
    if let Some(fitted) = refitted_stroke(art, &copy, shown) {
        copy.appearance.set_paint_at(None, false, fitted);
    }
    Some(copy)
}

fn stroke_bounds(node: &Node) -> Option<Rect> {
    let bounds = node.appearance.stroke_at(None)?.paint_bounds(node.geometric_bounds()?);
    (bounds.width().max(bounds.height()) > 0.0).then_some(bounds)
}

/// Accept a swatch placement only if it fits both stroke bounds.
fn refitted_stroke(base: &Node, routed: &Node, shown: &Node) -> Option<Paint> {
    let (stroke, fitted) = (base.appearance.stroke_paint(), shown.appearance.stroke_paint());
    let (Paint::Gradient(own), Paint::Gradient(new)) = (&stroke, &fitted) else { return None };
    let geom = own.geom?;
    let kind = own.gradient.kind;
    if own.swatch.is_none() || matches!(kind, GradientKind::Freeform | GradientKind::Contour) || !same_lp_paint(&stroke, &fitted) {
        return None;
    }
    let fit = |bounds| {
        let mut at = GradientGeom::fit(kind, bounds, geom.angle_deg());
        at.aspect = geom.aspect;
        at.keep_focal_from(&geom);
        at
    };
    let (from, to) = (stroke_bounds(base)?, stroke_bounds(routed)?);
    (same_gradient_placement(geom, fit(from)) && same_gradient_placement(new.resolve(to), fit(to))).then_some(fitted)
}

fn same_gradient_placement(actual: GradientGeom, fitted: GradientGeom) -> bool {
    let near = |a: Point, b: Point| a.distance(b) <= PLACED_ROUNDING * (1.0 + fitted.length());
    near(actual.start, fitted.start)
        && near(actual.end, fitted.end)
        && match (actual.focal, fitted.focal) {
            (Some(a), Some(b)) => near(a, b),
            (None, None) => true,
            _ => false,
        }
}

/// Whether `a` and `b` have the same anchors and handles, up to rounding.
fn drawn_alike(a: &PathData, b: &PathData) -> bool {
    let near = |a: Point, b: Point| {
        // Scaling back and forth can round each coordinate by a few ulps.
        let rounds = |a: f64, b: f64| {
            let delta = (a - b).abs();
            delta.is_finite() && delta <= 4.0 * f64::EPSILON * a.abs().max(b.abs())
        };
        a.distance(b) < PLACED_ROUNDING || (rounds(a.x, b.x) && rounds(a.y, b.y))
    };
    a.subpaths.len() == b.subpaths.len()
        && a.subpaths.iter().zip(&b.subpaths).all(|(a, b)| {
            a.closed == b.closed
                && a.anchors.len() == b.anchors.len()
                && a.anchors.iter().zip(b.anchors.iter()).all(|(a, b)| near(a.p, b.p) && near(a.h_in, b.h_in) && near(a.h_out, b.h_out))
        })
}
