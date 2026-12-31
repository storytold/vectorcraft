//! The connector routes in the art of a placed symbol variant. A variant's art is its base symbol's art with
//! the replacements in it, and with its connectors at the ports that the replacements have.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, Vec2};
use vectorcraft_color::{GradientGeom, GradientKind, Paint};
use vectorcraft_doc::connector::{Binding, Connector, PLACED_ROUNDING};
use vectorcraft_doc::objects_on_path::place_along;
use vectorcraft_doc::{ChangedMasks, Node, NodeId, SymbolBoxes};
use vectorcraft_tools::builder::same_lp_paint;

/// How the art of a variant is measured and drawn.
#[derive(Clone, Copy)]
pub(super) struct Measure<'a, 'd> {
    pub symbols: &'a SymbolBoxes<'d>,
    /// Scales the art to its natural size. Connectors are routed at that size.
    pub actual: Affine,
}

/// `art`, a base symbol's art with replacements in it, with the routes that `shown`, the art of the variant,
/// has. Only a route that goes to the ports in `shown` is taken from there. The objects on such a connector are
/// placed along it.
pub(super) fn with_routes_of(art: Arc<Node>, shown: &Node, measure: Measure) -> Arc<Node> {
    routed_tree(&art, shown, measure, &mut ChangedMasks::default()).unwrap_or(art)
}

/// [`with_routes_of`] for art whose connectors name objects of the same art; `None` when it has the routes.
/// `masks` is for the whole art, whose objects go on sharing their opacity masks.
fn routed_tree(art: &Arc<Node>, shown: &Node, measure: Measure, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    let mut objects = HashMap::new();
    shown.walk(&mut |n| {
        objects.entry(n.id).or_insert(n);
    });
    routed(art, shown, &Ports { objects, measure }, masks)
}

/// The objects that the connectors in one piece of art can be attached to, by id.
struct Ports<'n, 'a, 'd> {
    objects: HashMap<NodeId, &'n Node>,
    measure: Measure<'a, 'd>,
}

impl Ports<'_, '_, '_> {
    /// The port of `binding` and the direction away from the object, at the size the art is drawn at.
    fn at(&self, binding: Binding) -> Option<(Point, Vec2)> {
        let mut target = (*self.objects.get(&binding.object)?).clone();
        target.transform(self.measure.actual, false);
        binding.resolve_on(&target, self.measure.symbols)
    }

    /// Whether `connector` reroutes from `own` to `route`. At actual size, at least one attached port must be
    /// [`PLACED_ROUNDING`] or more from its end. An end without a port stays.
    fn give(&self, connector: Connector, own: &PathData, route: &PathData) -> bool {
        let Some([a, b]) = ends(own).map(|ends| ends.map(|end| self.measure.actual * end)) else { return false };
        let port = |binding: Option<Binding>| binding.and_then(|binding| self.at(binding));
        let (start, end) = (port(connector.start), port(connector.end));
        let away = |found: Option<(Point, Vec2)>, at: Point| found.is_some_and(|(port, _)| port.distance(at) >= PLACED_ROUNDING);
        if connector.keep_copied_route || (!away(start, a) && !away(end, b)) {
            return false;
        }
        let (a, a_dir) = start.unwrap_or((a, Vec2::ZERO));
        let (b, b_dir) = end.unwrap_or((b, Vec2::ZERO));
        drawn_alike(&connector.route.path(a, b, a_dir, b_dir), &route.transformed(self.measure.actual))
    }
}

fn routed(art: &Arc<Node>, shown: &Node, ports: &Ports, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    let mut copy = with_route(art, shown, ports);
    if let (Some(mask), Some(shown)) = (art.extras().mask.as_deref(), shown.extras().mask.as_deref())
        && let Some(made) = masks.changed(&mask.art, |art, masks| routed_tree(art, &shown.art, ports.measure, masks))
        && let Some(mask) = copy.get_or_insert_with(|| (**art).clone()).extras_mut().mask.as_mut()
    {
        mask.art = made;
    }
    let (Some(children), Some(shown)) = (art.children(), shown.children()) else { return copy.map(Arc::new) };
    // The objects on a connector move with it before the connectors among them go to their own ports.
    let guide = art.extras().objects_on_path.as_deref().and_then(|on_path| children.iter().position(|c| c.id == on_path.path));
    for i in guide.into_iter().chain((0..children.len()).filter(|i| Some(*i) != guide)) {
        let now = copy.as_ref().and_then(Node::children).unwrap_or(children);
        let (Some(child), Some(shown)) = (now.get(i).cloned(), shown.get(i)) else { continue };
        let Some(made) = routed(&child, shown, ports, masks) else { continue };
        let moved = Some(i) == guide && made.path_data() != child.path_data();
        let group = copy.get_or_insert_with(|| (**art).clone());
        if let Some(place) = group.children_mut().and_then(|children| children.get_mut(i)) {
            *place = made;
        }
        if moved {
            place_along(art, group, ports.measure.symbols, ports.measure.actual);
        }
    }
    copy.map(Arc::new)
}

/// The connector `art` with the route it has in `shown`; `None` when it has that one, or `shown` has one that
/// its ports do not give.
fn with_route(art: &Node, shown: &Node, ports: &Ports) -> Option<Node> {
    let (own, new) = (art.extras().connector?, shown.extras().connector?);
    let (path, route) = (art.path_data()?, shown.path_data()?);
    if (own.start.is_none() && own.end.is_none()) || path == route || !ports.give(new, path, route) {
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

fn ends(path: &PathData) -> Option<[Point; 2]> {
    let [part] = path.subpaths.as_slice() else { return None };
    Some([part.anchors.first()?.p, part.anchors.last()?.p])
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
