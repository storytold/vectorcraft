//! Conservative stored placements for gradients fitted by the existing effects passes.

use std::borrow::Cow;

use craft_geom::{PathData, Point, Rect, Shape as _};
use vectorcraft_doc::color::{GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, Node, NodeId};

use crate::bake::{apply, geometry, item_effects};
use crate::{Carry, GeomContext};

/// Where a shape shows those gradients of its look that have no place of their own.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownGradients {
    /// The box of the shape.
    pub bounds: Rect,
    /// The look of the shape with its gradients at the place where the shape shows them. Each place is stored with the
    /// look, and its geometry effects carry the gradient along. A hidden fill or stroke has the place that it shows
    /// when it is visible. A fill or stroke with a visible Rasterize or plug-in effect, or a stroke with a gradient
    /// along or across it, uses the shape's box. All rows use that box when the shape has a visible Rasterize or
    /// plug-in effect of its own. A gradient whose evaluated place cannot be stored uses the shape's box.
    pub placed: Appearance,
    /// Do the gradients fit `bounds`? Those of type fit the box of its text, while `bounds` is the box of its letters.
    pub fit_bounds: bool,
}

impl ShownGradients {
    /// Those of `n`, a path or a compound path. The effects of the groups around it are not taken into account.
    /// `None` when all of its gradients have a place, and for a shape without a box.
    pub fn of(doc: Option<&Document>, n: &Node) -> Option<Self> {
        if !n.appearance.has_unplaced_gradient() {
            return None;
        }
        let bounds = n.geometric_bounds()?;
        let evaluated = if effects_fit_otherwise(&n.appearance.effects) { None } else { pin_shape_rows(doc, n, |item| !item_fits_otherwise(item)) };
        let mut placed = evaluated.unwrap_or_else(|| (*n.appearance).clone());
        placed.pin_gradients(bounds);
        Some(Self { bounds, placed, fit_bounds: true })
    }

    /// Those of `shape` with `look`.
    fn on(doc: Option<&Document>, look: &Appearance, shape: PathData) -> Option<Self> {
        Self::of(doc, &Node::path(NodeId(0), shape, look.clone()))
    }

    /// Does `piece`, which an operation with `precision` leaves of the shape, show the gradients of `look`, that of
    /// the shape, at the same place when they have none? It does when it has the box of the shape, and when the
    /// geometry effects of the look, if any, then make shapes of both that the gradients fit alike.
    fn fit(&self, doc: Option<&Document>, look: &Appearance, piece: &PathData, precision: f64) -> bool {
        let near = precision.min(craft_pathops::DEFAULT_PRECISION);
        let whole = self.bounds;
        let same_box = |b: Rect| [whole.x0 - b.x0, whole.y0 - b.y0, whole.x1 - b.x1, whole.y1 - b.y1].iter().all(|d| d.abs() <= near);
        if !self.fit_bounds || !piece.bounds().is_none_or(same_box) {
            return false;
        }
        let reshaped = crate::has_geometry(&look.effects) || look.items.iter().any(|i| crate::has_geometry(item_effects(i)));
        !reshaped || Self::on(doc, look, piece.clone()).is_none_or(|own| same_places(&own.placed, &self.placed, near))
    }
}

/// Do `a` and `b`, the same look with its gradients at their places on two shapes, have these within `near` of each
/// other?
fn same_places(a: &Appearance, b: &Appearance, near: f64) -> bool {
    let points = |i: &AppearanceItem| gradient(i).map_or_else(Vec::new, placement_points);
    let same = |(a, b): (&AppearanceItem, &AppearanceItem)| {
        let (a, b) = (points(a), points(b));
        a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| a.distance(*b) <= near)
    };
    a.items.len() == b.items.len() && a.items.iter().zip(&b.items).all(same)
}

/// Collects the points of the gradient's axes, focus, and freeform placement.
fn placement_points(g: &GradientPaint) -> Vec<Point> {
    let axes_and_focus =
        g.geom.into_iter().flat_map(|g| [g.start, g.end, g.start + (g.end - g.start).turn_90() * g.aspect].into_iter().chain(g.focal));
    axes_and_focus.chain(g.freeform.iter().flat_map(|f| f.points.iter().map(|p| p.at))).collect()
}

/// Returns true if a translation and a positive uniform scale map the placement of `before` to that of `after`.
/// Each point can differ by up to 1e-6 times the extent of `after` or 1e-6 pt, whichever is greater.
pub fn keeps_fit(before: &GradientPaint, after: &GradientPaint) -> bool {
    let before = placement_points(before);
    let after = placement_points(after);
    if before.len() != after.len() {
        return false;
    }
    let (Some(&a), Some(&b)) = (before.first(), after.first()) else { return true };
    let extent = |points: &[Point], origin: Point| points.iter().map(|p| p.distance(origin)).fold(0.0, f64::max);
    let old = extent(&before, a);
    let new = extent(&after, b);
    if old == 0.0 || new == 0.0 {
        return old == new;
    }
    let scale = new / old;
    let near = 1e-6 * new.max(1.0);
    before.iter().zip(&after).all(|(&p, &q)| ((p - a) * scale - (q - b)).hypot() <= near)
}

/// The look of `piece`, which an operation with `precision` leaves of shapes that all have `look` and that show
/// their gradients as `shown` says. The piece shows them at the same place, or for several shapes at the place they
/// have on the rectangle around these. They stay without a place when they fit the piece there. An `edge` has a
/// stroke in place of a fill, which they fit otherwise.
pub fn piece_look<'a>(
    doc: Option<&Document>,
    look: &'a Appearance,
    shown: &[&'a ShownGradients],
    piece: &PathData,
    edge: bool,
    precision: f64,
) -> Cow<'a, Appearance> {
    let shown = match shown {
        [] => return Cow::Borrowed(look),
        [one] => Cow::Borrowed(*one),
        [first, others @ ..] => {
            let around = others.iter().fold(first.bounds, |all, s| all.union(s.bounds));
            let Some(joined) = ShownGradients::on(doc, look, craft_geom::shapes::rectangle(around)) else { return Cow::Borrowed(look) };
            Cow::Owned(joined)
        }
    };
    if !edge && shown.fit(doc, look, piece, precision) {
        return Cow::Borrowed(look);
    }
    match shown {
        Cow::Borrowed(one) => Cow::Borrowed(&one.placed),
        Cow::Owned(joined) => Cow::Owned(joined.placed),
    }
}

/// Does `n` have a live-effect plug-in, or something visible that fits its gradients otherwise than to a box: a
/// Rasterize effect, or a stroke whose gradient runs along or across it?
pub fn fits_gradients_otherwise(n: &Node) -> bool {
    crate::has_plugin_effect(n)
        || effects_fit_otherwise(&n.appearance.effects)
        || n.appearance.items.iter().any(|i| i.visible() && item_fits_otherwise(i))
}

/// Returns true if the list has a visible Rasterize or plug-in effect.
fn effects_fit_otherwise(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && (e.id == crate::RASTERIZE || vectorcraft_plugins::effect::plugin_id(&e.id).is_some()))
}

/// Returns true if the row has a visible Rasterize or plug-in effect, or a gradient along or across its stroke.
fn item_fits_otherwise(item: &AppearanceItem) -> bool {
    effects_fit_otherwise(item_effects(item)) || matches!(item, AppearanceItem::Stroke(s) if s.path_gradient().is_some())
}

/// The appearance of `n`, a path or a compound path, with each gradient that a visible fill or stroke fits fixed
/// to its place on what the geometry effects of `n` and of that fill or stroke leave of the shape. The effects of
/// the groups around `n` are not taken into account. A place that cannot be stored ([`pinned_gradient_item`])
/// stays out. `None` when nothing changes, and when [`fits_gradients_otherwise`].
pub fn pinned_shape_appearance(doc: Option<&Document>, n: &Node) -> Option<Appearance> {
    if !n.appearance.has_unplaced_gradient() || fits_gradients_otherwise(n) {
        return None;
    }
    pin_shape_rows(doc, n, AppearanceItem::visible)
}

/// [`pinned_shape_appearance`] for the fills and strokes that `include` names, in any shape.
fn pin_shape_rows(doc: Option<&Document>, n: &Node, include: impl Fn(&AppearanceItem) -> bool) -> Option<Appearance> {
    let (path, _) = geometry(n)?;
    let (shape, object_carry) = apply(&n.appearance.effects, &path, &GeomContext { doc, ..GeomContext::of(n) });
    if shape.is_empty() {
        return None;
    }
    // The object as the renderer has it after its own effects.
    let mut moved = None;
    if object_carry.moves(&n.appearance) || object_carry.skipped() {
        let m = moved.insert(n.clone());
        object_carry.apply(&mut m.appearance);
        object_carry.hide_skipped(&mut m.appearance.effects);
    }
    let paints = moved.as_ref().unwrap_or(n);
    let context = GeomContext { doc, source: Some(n), ..GeomContext::of(paints) };
    let mut appearance = (*n.appearance).clone();
    let mut changed = false;
    let fitted = |i: &AppearanceItem| include(i) && gradient(i).is_some_and(|g| !g.is_placed());
    for (at, original) in n.appearance.items.iter().enumerate().filter(|(_, i)| fitted(i)) {
        // The context finds the index of a fill or stroke by its address in the appearance it borrows.
        let item = paints.appearance.items.get(at)?;
        let (own, item_carry) = apply(item_effects(item), &shape, &context.item(item));
        let bounds = item_bounds(item, &shape, &own, &item_carry);
        if let Some(pinned) = pinned_gradient_item(original, bounds, &[&object_carry, &item_carry]) {
            *appearance.items.get_mut(at)? = pinned;
            changed = true;
        }
    }
    changed.then_some(appearance)
}

/// The box that `item`, a fill or stroke of an object that shows `shape`, fits its gradient to: that of `own`, which
/// its geometry effects leave of the shape, unless these leave nothing or do nothing. `carry` is that of these effects.
fn item_bounds(item: &AppearanceItem, shape: &PathData, own: &PathData, carry: &Carry) -> Rect {
    let mut effects = Cow::Borrowed(item_effects(item));
    if carry.skipped() {
        carry.hide_skipped(effects.to_mut());
    }
    let fitted = if crate::has_geometry(&effects) && !own.is_empty() { own } else { shape };
    fitted.to_bezpath().bounding_box()
}

/// Stores a fitted gradient's placement on the evaluated row's geometric bounds, in its space before live effects.
/// `carries` lists the object and item passes in rendering order. The stored geometry takes the place of the fitted
/// shape, and stops follow any generated freeform points. Returns `None` when the stored placement cannot reproduce
/// the resolved row.
pub fn pinned_gradient_item(item: &AppearanceItem, bounds: Rect, carries: &[&Carry]) -> Option<AppearanceItem> {
    if gradient(item)?.is_placed() {
        return Some(item.clone());
    }
    if ![bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let resolved = resolve(item, bounds, carries);
    if !finite_placement(resolved.items.first()?) {
        return None;
    }
    let mut stored = resolved.clone();
    for carry in carries.iter().rev() {
        carry.unapply_placed(&mut stored)?;
    }
    if !finite_placement(stored.items.first()?) {
        return None;
    }
    let candidate = missing_placement(item, stored.items.first()?)?;
    let replayed = resolve(&candidate, bounds, carries);
    (finite_placement(replayed.items.first()?) && replayed.approx_eq(&resolved)).then_some(candidate)
}

pub(crate) fn gradient(item: &AppearanceItem) -> Option<&GradientPaint> {
    match item.paint() {
        Paint::Gradient(g) => Some(g),
        _ => None,
    }
}

fn resolve(item: &AppearanceItem, bounds: Rect, carries: &[&Carry]) -> Appearance {
    let mut ap = Appearance { items: vec![item.clone()], ..Default::default() };
    for carry in carries {
        carry.apply(&mut ap);
    }
    ap.pin_gradients(bounds);
    ap
}

/// `item` with the placement that its gradient lacks taken from `placed`.
pub(crate) fn missing_placement(item: &AppearanceItem, placed: &AppearanceItem) -> Option<AppearanceItem> {
    let original = gradient(item)?;
    let placed = gradient(placed)?;
    let mut out = item.clone();
    let Paint::Gradient(g) = out.paint_mut() else { return None };
    if original.geom.is_none()
        && let Some(geom) = placed.geom
    {
        g.geom = Some(geom);
        g.shape = None;
    }
    if original.gradient.kind == GradientKind::Freeform && !original.has_freeform_points() {
        g.set_freeform(placed.freeform.clone()?);
    }
    Some(out)
}

pub(crate) fn finite_placement(item: &AppearanceItem) -> bool {
    let Some(g) = gradient(item) else { return false };
    g.geom.is_none_or(|v| v.start.is_finite() && v.end.is_finite() && v.aspect.is_finite() && v.focal.is_none_or(|p| p.is_finite()))
        && g.freeform.as_ref().is_none_or(|f| f.points.iter().all(|p| p.at.is_finite()))
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes::rectangle;
    use craft_geom::{Affine, BezPath};
    use vectorcraft_doc::color::{Color, Freeform, FreeformMode, Gradient, GradientGeom, GradientStop};
    use vectorcraft_doc::{StrokeGradientMode, StrokeLayer};

    use super::*;

    /// A fill with a gradient that has no place.
    fn fitted() -> Appearance {
        Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(Default::default()))), Paint::None, 0.0)
    }

    /// A radial gradient with a fitted shape and a freeform gradient with automatic points pin to the rectangle.
    #[test]
    fn cutting_places_radial_and_automatic_freeform_gradients() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 60.0);
        let path = rectangle(bounds);
        let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        let mut radial = GradientPaint::new(Gradient::new(GradientKind::Radial, stops.clone()));
        radial.shape = Some(GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: 0.5, focal: None });
        let mut freeform = GradientPaint::new(Gradient::new(GradientKind::Freeform, stops));
        freeform.freeform = Some(Freeform { mode: FreeformMode::Lines, clears_paper: true, ..Default::default() });
        for g in [radial, freeform] {
            let look = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0);
            let mut expected = look.clone();
            expected.pin_gradients(bounds);
            let node = Node::path(NodeId(0), path.clone(), look.clone());
            assert_eq!(pinned_shape_appearance(None, &node).as_ref(), Some(&expected));
            assert_eq!(ShownGradients::on(None, &look, path.clone()).unwrap().placed, expected);
        }
    }

    /// Translation and uniform scale preserve a fitted gradient's placement relative to its shape.
    /// A turn, reflection, collapse, or uneven scale of a radial gradient changes that placement.
    #[test]
    fn fitted_placement_follows_only_translation_and_uniform_scale() {
        let mut before = GradientPaint::new(Default::default());
        before.pin(Rect::new(0.0, 0.0, 100.0, 60.0));
        let follows = |g: &GradientPaint, map| {
            let mut after = g.clone();
            after.transform(map);
            keeps_fit(g, &after)
        };
        let moved = Affine::translate((100.0, -80.0));
        assert!(follows(&before, moved));
        assert!(follows(&before, moved * Affine::scale(2.0)));
        assert!(!follows(&before, Affine::rotate(std::f64::consts::FRAC_PI_2)));
        assert!(!follows(&before, Affine::scale_non_uniform(-1.0, 1.0)));
        assert!(!follows(&before, Affine::scale(0.0)));

        let mut radial = GradientPaint::new(Gradient::new(GradientKind::Radial, before.gradient.stops.clone()));
        radial.pin(Rect::new(0.0, 0.0, 100.0, 60.0));
        assert!(!follows(&radial, Affine::scale_non_uniform(2.0, 1.0)));

        let mut point = before.clone();
        point.transform(Affine::scale(0.0));
        assert!(follows(&point, moved));
        assert!(!keeps_fit(&before, &GradientPaint::new(Default::default())));
    }

    /// A gradient gets its place in a piece that has the box of the shape, but that an effect of the fill makes
    /// smaller than what it makes of the shape.
    #[test]
    fn a_piece_that_an_effect_makes_smaller_has_its_gradient_in_place() {
        let mut look = fitted();
        let inset = Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": -5}), visible: true };
        look.items[0].effects_mut().push(inset);
        let whole = rectangle(Rect::new(0.0, 0.0, 100.0, 60.0));
        let shown = ShownGradients::on(None, &look, whole.clone()).unwrap();
        // The effect leaves nothing of the arm at the left, which is 2 pt high.
        let notched = BezPath::from_svg("M0 29 L20 29 L20 0 L100 0 L100 60 L20 60 L20 31 L0 31 Z").unwrap();
        let made = |piece: &PathData| piece_look(None, &look, &[&shown], piece, false, 0.01).into_owned();
        assert_ne!(shown.placed, look);
        assert_eq!(made(&whole), look);
        assert_eq!(made(&PathData::from_bezpath(&notched)), shown.placed);
    }

    /// A gradient stays without a place in a piece that has the box of the shape, at the precision of the operation
    /// and at most at the default one. An edge gets the place, as its stroke shows the gradient on another box.
    #[test]
    fn a_piece_with_the_box_of_the_shape_keeps_its_gradient_fitted() {
        let look = fitted();
        let thin = Rect::new(0.0, 0.0, 0.02, 10.0);
        let shown = ShownGradients::on(None, &look, rectangle(thin)).unwrap();
        assert_ne!(shown.placed, look);
        let pieces = [(0.02, false, 0.01), (0.012, false, 0.01), (0.012, false, 0.001), (0.005, false, 10.0), (0.02, true, 0.01)];
        let placed = pieces.map(|(x1, edge, precision)| {
            let made = piece_look(None, &look, &[&shown], &rectangle(Rect { x1, ..thin }), edge, precision);
            assert!(*made == look || *made == shown.placed);
            *made == shown.placed
        });
        assert_eq!(placed, [false, false, true, true, true]);
    }

    /// A radial placement changes when its other axis or its focal point moves.
    #[test]
    fn radial_placement_includes_the_other_axis_and_focus() {
        let geom = GradientGeom { start: Point::new(10.0, 20.0), end: Point::new(40.0, 20.0), aspect: 0.5, focal: Some(Point::new(15.0, 22.0)) };
        let look = |geom| {
            let mut g = GradientPaint::new(Default::default());
            g.gradient.kind = GradientKind::Radial;
            g.geom = Some(geom);
            Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0)
        };
        let original = look(geom);
        assert!(same_places(&original, &look(geom), 0.01));
        assert!(!same_places(&original, &look(GradientGeom { aspect: 0.8, ..geom }), 0.01));
        assert!(!same_places(&original, &look(GradientGeom { focal: Some(Point::new(17.0, 22.0)), ..geom }), 0.01));
    }

    /// A fitted fill with an Offset Path effect that grows it by 10 points.
    fn grown_fill() -> Appearance {
        let mut look = fitted();
        look.items[0].effects_mut().push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 10}), visible: true });
        look
    }

    /// The rounded ends of the gradient placed on the first row.
    fn ends(look: &Appearance) -> [Point; 2] {
        let geom = gradient(&look.items[0]).unwrap().geom.unwrap();
        [geom.start.round(), geom.end.round()]
    }

    /// A gradient along a stroke leaves a separate fill's gradient fitted to its grown box.
    #[test]
    fn a_stroke_gradient_does_not_change_a_fills_placement() {
        let mut look = grown_fill();
        let mut stroke = StrokeLayer::new(look.fill_paint(), 2.0);
        stroke.gradient_mode = StrokeGradientMode::Along;
        look.items.push(AppearanceItem::Stroke(stroke));
        let bounds = Rect::new(0.0, 0.0, 100.0, 60.0);
        let path = rectangle(bounds);
        let with_stroke = ShownGradients::on(None, &look, path.clone()).unwrap();
        look.items.retain(|item| !matches!(item, AppearanceItem::Stroke(_)));
        let without_stroke = ShownGradients::on(None, &look, path).unwrap();
        assert_eq!(ends(&with_stroke.placed), [Point::new(-10.0, 30.0), Point::new(110.0, 30.0)]);
        assert_eq!(ends(&with_stroke.placed), ends(&without_stroke.placed));
    }

    /// A hidden fill keeps the placement of its grown geometry when Pathfinder cuts the shape.
    /// The visible-only placement pass leaves the row fitted.
    #[test]
    fn pathfinder_places_a_hidden_fill_on_its_grown_geometry() {
        let mut look = grown_fill();
        let AppearanceItem::Fill(fill) = &mut look.items[0] else { panic!("expected a fill") };
        fill.visible = false;
        let bounds = Rect::new(0.0, 0.0, 100.0, 60.0);
        let n = Node::path(NodeId(0), rectangle(bounds), look.clone());
        assert!(pinned_shape_appearance(None, &n).is_none());
        let shown = ShownGradients::of(None, &n).unwrap();
        assert_eq!(ends(&shown.placed), [Point::new(-10.0, 30.0), Point::new(110.0, 30.0)]);
        let piece = rectangle(Rect { x1: 40.0, ..bounds });
        let part = piece_look(None, &look, &[&shown], &piece, false, 0.01);
        assert_eq!(*part, shown.placed);
        assert!(!part.items[0].visible());
    }

    /// A visible Rasterize effect makes the cut fill use the whole shape's raw box. With Rasterize
    /// hidden, the fill uses the box grown by Offset Path.
    #[test]
    fn rasterized_pathfinder_pieces_use_the_raw_shape_box() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 60.0);
        let piece = rectangle(Rect { x1: 40.0, ..bounds });
        for (visible, left, right) in [(true, 0.0, 100.0), (false, -10.0, 110.0)] {
            let mut look = grown_fill();
            look.items[0].effects_mut().push(Effect { id: crate::RASTERIZE.into(), params: serde_json::json!({}), visible });
            let shown = ShownGradients::on(None, &look, rectangle(bounds)).unwrap();
            let want = [Point::new(left, 30.0), Point::new(right, 30.0)];
            assert_eq!(ends(&shown.placed), want);
            assert_eq!(ends(&piece_look(None, &look, &[&shown], &piece, false, 0.01)), want);
        }
    }
}
