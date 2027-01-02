use super::params::{is_geometry, merged_params};
use super::{
    Appearance, AppearanceItem, BezPath, Effect, FillRule, Node, NodeKind, PathData, Rect, StrokeLayer, Value, WarpStyle, distort, stroke, stylize,
    util, warp,
};
use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::Affine;
use vectorcraft_doc::{Document, open_fills};
use vectorcraft_plugins::effect::{Overlay, Paints};
use vectorcraft_three_d::{spend_geometry_work, spend_overlap_work};

/// Whether a visible effect uses the object's ID as its random seed: a Transform effect with Random
/// on, or one whose stored effects hold such a Transform effect.
pub fn is_id_seeded(e: &Effect) -> bool {
    e.visible && e.id == "distort.transform" && (util::flag(&e.params, "random", false) || crate::raster::stores_random(e))
}

/// Context the geometry effects may need from the object's appearance.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GeomContext<'a> {
    /// The stroke `path.outlineStroke` outlines (its weight, caps, joins, dashes, alignment,
    /// profile and arrowheads): the stroke the effect sits on, else the object's top painted
    /// stroke. `None` outlines a plain 1 pt stroke.
    pub stroke: Option<&'a StrokeLayer>,
    /// The object's fill rule (inside and outside alignment).
    pub rule: FillRule,
    /// The seed of the Transform effect's Random: the object's id, so each object varies its own
    /// way and keeps its result on every redraw.
    pub seed: u64,
    /// The object's appearance, which live-effect plug-ins are given read only (their fills and
    /// strokes).
    pub appearance: Option<&'a Appearance>,
    /// The index in `appearance.items` of the fill or stroke whose own effects these are; `None`:
    /// the object's effects.
    pub item: Option<usize>,
    /// The document that the swatches and patterns named by a live-effect plug-in that paints its
    /// pieces are looked up in. Without one, a result that names any is refused.
    pub doc: Option<&'a Document>,
    /// The object, fill or stroke and effect index a deferred live-effect plug-in is listed by
    /// ([`vectorcraft_plugins::deferred`]). When `None`, it is the object `seed` names, `item` and
    /// the effect's index in the list being applied.
    pub stage: Option<vectorcraft_plugins::deferred::Stage>,
    /// The path or compound path that has these effects, as it is before them. A fill that paints
    /// only some of its subpaths ([`open_fills::CLOSED_PARTS`]) goes by the subpaths it has there,
    /// since the object's effects can close an open one or join it to another. `None` where the
    /// object's effects are in the geometry already.
    pub source: Option<&'a Node>,
    /// The subpaths that the fill of [`Self::item`] paints, where it holds them itself.
    pub part: Option<&'a open_fills::FillPart>,
    /// For the effects of a fill or stroke, what the object's own Transform effects that ran do to
    /// its raster effects, once the pass left one of them out ([`Self::after`]). `None`: they all ran.
    pub ran: Option<craft_geom::Affine>,
    /// Whether the later effects in the same list take the copies that a Transform effect makes as one area
    /// ([`joins_area`]). `None` when none of them decides it.
    pub joined: Option<bool>,
}

impl<'a> GeomContext<'a> {
    /// What a live-effect plug-in is given of the object's paints (its stage left out: the cache
    /// doesn't key by it).
    fn paints(&self) -> Paints<'a> {
        Paints { appearance: self.appearance, item: self.item, at: None }
    }

    /// The context of `n`'s object-level effects.
    pub fn of(n: &'a Node) -> Self {
        let rule = match &n.kind {
            NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
            _ => FillRule::NonZero,
        };
        let stroke = n.appearance.stroke().filter(|s| !s.paint.is_none() && s.width > 0.0);
        Self { stroke, rule, seed: n.id.0, appearance: Some(&n.appearance), source: Some(n), ..Self::default() }
    }

    /// The context of the effects on the object's fills and strokes, once `carry`'s pass applied
    /// the object's own: they measure their raster effects as the Transform effects that ran left
    /// them ([`Carry::hide_skipped`]).
    pub fn after(self, carry: &Carry) -> Self {
        let Some(appearance) = self.appearance.filter(|_| carry.skipped()) else { return self };
        let mut effects = appearance.effects.clone();
        carry.hide_skipped(&mut effects);
        Self { ran: Some(crate::raster::contents_step(&effects, self.seed).unwrap_or(craft_geom::Affine::IDENTITY)), ..self }
    }

    /// The context of effect `e`, one of `list`: unless [`Self::stage`] is set, a live-effect
    /// plug-in there is listed by `e`'s index in `list`.
    pub(crate) fn at(self, list: &[Effect], e: &Effect) -> Self {
        let stage = self.stage.or_else(|| {
            let effect = list.iter().position(|x| std::ptr::eq(x, e))?;
            Some(vectorcraft_plugins::deferred::Stage { object: self.seed, effect, item: self.item })
        });
        Self { stage, ..self }
    }

    /// The context of the effects on `item`, one of the same object's appearance items: a
    /// stroke's own effects outline that stroke, and a plug-in is told which item it is on.
    pub fn item(self, item: &'a AppearanceItem) -> Self {
        let at = self.appearance.and_then(|a| a.items.iter().position(|i| std::ptr::eq(i, item)));
        match item {
            AppearanceItem::Stroke(s) => Self { stroke: Some(s), item: at, part: None, ..self },
            AppearanceItem::Fill(f) => Self { item: at, part: f.part.as_deref(), ..self },
        }
    }
}

/// Most anchors a chain of geometry effects makes of one path, or of all the paths of a type,
/// symbol or image art together; a path that already has more keeps its own count as the limit.
/// Roughen resamples each segment into up to 2000 points, Zig Zag into up to 101 and the warps
/// into up to 64, so stacked effects multiply: three Roughens of a rectangle needed tens of
/// gigabytes (#3578). Each effect builds within it, and one whose result would still pass it is
/// left out.
pub(crate) const MAX_EFFECT_ANCHORS: usize = 2_000_000;

/// Most lines the renderer is estimated to draw a chain of geometry effects' result with at
/// 1 px/pt ([`util::line_estimate`]), or the path's own estimate when that is more. A large
/// Roughen or Zig Zag makes segments thousands of points long, each drawn as up to hundreds of
/// lines: two million anchors of them came to 141 million lines, 7 GB in the renderer and past
/// the 2²⁷ lines vello takes of one path (#3578). Art of small curves draws its anchors as a few
/// lines each, so this rarely binds before [`MAX_EFFECT_ANCHORS`] does.
pub(crate) const MAX_EFFECT_LINES: usize = 8_000_000;

/// What geometry effects may make of a path, or what a path costs: its anchors and the lines the
/// renderer is estimated to draw it with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Budget {
    pub anchors: usize,
    pub lines: usize,
}

impl Budget {
    /// The budget of a chain of geometry effects.
    pub(crate) const EFFECTS: Self = Self { anchors: MAX_EFFECT_ANCHORS, lines: MAX_EFFECT_LINES };

    /// What `path` costs.
    pub(crate) fn of(path: &PathData) -> Self {
        Self { anchors: path.anchor_count(), lines: util::line_estimate(path) }
    }

    /// This budget, raised to `cost` where that is more.
    pub(crate) fn at_least(self, cost: Self) -> Self {
        Self { anchors: self.anchors.max(cost.anchors), lines: self.lines.max(cost.lines) }
    }

    /// Does `cost` fit this budget?
    pub(crate) fn fits(self, cost: Self) -> bool {
        cost.anchors <= self.anchors && cost.lines <= self.lines
    }

    /// What each of `shapes` shapes may make for all of them to fit this budget.
    pub(crate) fn shared_by(self, shapes: usize) -> Self {
        let shapes = shapes.max(1);
        Self { anchors: self.anchors / shapes, lines: self.lines / shapes }
    }

    /// What is left of this budget once `cost` is spent.
    pub(crate) fn minus(self, cost: Self) -> Self {
        Self { anchors: self.anchors.saturating_sub(cost.anchors), lines: self.lines.saturating_sub(cost.lines) }
    }

    /// This cost and `cost` together.
    pub(crate) fn plus(self, cost: Self) -> Self {
        Self { anchors: self.anchors.saturating_add(cost.anchors), lines: self.lines.saturating_add(cost.lines) }
    }

    /// This cost `times` over.
    pub(crate) fn times(self, times: usize) -> Self {
        Self { anchors: self.anchors.saturating_mul(times), lines: self.lines.saturating_mul(times) }
    }

    /// Spend `cost` when it fits; nothing is spent when it doesn't (`false`).
    pub(crate) fn take(&mut self, cost: Self) -> bool {
        let fits = self.fits(cost);
        if fits {
            *self = self.minus(cost);
        }
        fits
    }

    /// Spend `cost`, or all that is left when it is more (`false`).
    fn spend(&mut self, cost: Self) -> bool {
        let fits = self.fits(cost);
        *self = self.minus(cost);
        fits
    }
}

/// Evaluate the visible geometry effects of `effects` on `path`, in order. `bounds` is the
/// reference box of the first effect (usually the object's geometric bounds); each later effect
/// uses the bounds of its input. The reference point of a Transform effect lies on that box with the
/// room the raster effects listed before it add ([`crate::raster::geometry_params`]). Raster and
/// unknown effects are otherwise skipped, and so is an effect whose result would pass 2 million
/// anchors or 8 million lines drawn (or the path's own counts, when they are more).
pub fn apply_geometry(effects: &[Effect], path: &PathData, bounds: Rect) -> PathData {
    apply_geometry_with(effects, path, bounds, &GeomContext::default())
}

/// [`apply_geometry`] with an explicit [`GeomContext`].
pub fn apply_geometry_with(effects: &[Effect], path: &PathData, bounds: Rect, ctx: &GeomContext) -> PathData {
    apply_geometry_within(effects, path, bounds, ctx, Budget::EFFECTS)
}

/// Does effect `e` safely commute with pure translation when it is terminal?
/// Only positive offsets with round joins commute exactly with pure translations for non-zero fills (#4145).
fn is_terminal_offset_eligible(e: &Effect) -> bool {
    if e.id != "path.offsetPath" {
        return false;
    }
    let p = merged_params(&e.id, &e.params);
    util::join(&p, "joins") == craft_pathops::Join::Round && util::num(&p, "offset", 10.0) >= 0.0
}

/// Optimize a list of visible geometry effects: move pure-translation Transform effects with
/// copies after a terminal Offset Path effect when the effective style is safe (NonZero fill and
/// no stroke), so that the offset path is evaluated once on the base path rather than on dozens
/// of overlapping copies, avoiding combinatorial explosions in the planar sweep (#4145).
pub(crate) fn optimize_geometry_effects<'a>(effects: &[&'a Effect], style_safe: bool) -> Vec<&'a Effect> {
    let mut out: Vec<&'a Effect> = effects.to_vec();
    if !style_safe || out.len() < 2 {
        return out;
    }
    let mut changed = true;
    while changed {
        changed = false;
        for i in 0..out.len().saturating_sub(1) {
            let e1 = out[i];
            if e1.id == "distort.transform" {
                let p1 = merged_params(&e1.id, &e1.params);
                if let Some((_, copies)) = crate::distort::transform_move(&p1)
                    && copies > 0
                    && is_terminal_offset_eligible(out[i + 1])
                    && out.get(i + 2..).is_some_and(|tail| tail.iter().all(|e| e.id == "distort.transform"))
                {
                    out.swap(i, i + 1);
                    changed = true;
                }
            }
        }
    }
    out
}

/// Is the effective style of `ctx` one whose Offset Path effects [`optimize_geometry_effects`] may
/// run before a Transform effect's copies: a NonZero fill and no stroke?
pub(crate) fn offsets_first(ctx: &GeomContext) -> bool {
    let drawn = |s: &StrokeLayer| !s.paint.is_none() && s.width > 0.0;
    let has_stroke = match ctx.item.and_then(|i| ctx.appearance?.items.get(i)) {
        Some(AppearanceItem::Stroke(s)) => drawn(s),
        Some(AppearanceItem::Fill(_)) => false,
        None => ctx.stroke.is_some_and(drawn),
    };
    ctx.rule == FillRule::NonZero && !has_stroke
}

/// Does stroke `s` show which way its path runs? Its dashes, arrowheads, width profile, brush art and a
/// gradient along it start where the path starts.
fn shows_direction(s: &StrokeLayer) -> bool {
    outline_shows_direction(s) || s.brush.is_some() || matches!(s.paint, vectorcraft_doc::color::Paint::Gradient(_))
}

/// Does the outline that Outline Stroke makes of stroke `s` show which way its path runs? Its dashes, arrowheads
/// and width profile are in the outline.
pub(crate) fn outline_shows_direction(s: &StrokeLayer) -> bool {
    s.dash.is_some() || s.start_arrow.is_some() || s.end_arrow.is_some() || s.profile.is_some()
}

/// Does Outline Stroke need each copy on a path that `rule` fills as it is, to draw `stroke` along it? It does
/// when the outline shows which way the copy runs ([`outline_shows_direction`]). Copies that fill by the even-odd
/// rule are put together as one outline ([`Copied`]), without the lines inside it, so there it does for any stroke. Along
/// a path without a stroke, Outline Stroke draws a plain one.
pub(crate) fn outlines_each(stroke: Option<&StrokeLayer>, rule: FillRule) -> bool {
    rule == FillRule::EvenOdd || stroke.is_some_and(outline_shows_direction)
}

/// Do the effects `later` than a Transform effect take the copies that it puts on one path, which `rule` fills,
/// as one area? `Some(true)` with an Offset Path. `Some(false)` with an Outline Stroke before it, or without one,
/// that draws `stroke` along each copy ([`outlines_each`]). `None` with neither.
pub(crate) fn joins_area<'a>(later: impl IntoIterator<Item = &'a Effect>, stroke: Option<&StrokeLayer>, rule: FillRule) -> Option<bool> {
    let along = outlines_each(stroke, rule);
    later.into_iter().find_map(|e| if along && crate::reshape::makes_outline(e) { Some(false) } else { crate::offset::offsets([e]).then_some(true) })
}

/// Does something take the copies that a Transform effect with context `ctx` puts on one path as one area,
/// by the non-zero rule? A fill does, and so do a stroke inside or outside the path, an Offset Path, a
/// clipping path and a Pathfinder operation. A path without paint can have the fill of a group around it.
/// The copies must then wind alike. `false` when a stroke shows which way they run ([`shows_direction`]),
/// unless an Offset Path takes the copies before that stroke is drawn along them ([`joins_area`]), and when
/// `ctx` has no appearance to go by. The first later effect that decides counts: one in the same list
/// ([`GeomContext::joined`]), then one on the fill or stroke that is drawn along the object's path, then one on a
/// group around it ([`crate::raster::LaterGroups::joined`]).
fn fills_copies_together(ctx: &GeomContext) -> bool {
    use crate::raster::LaterGroups;
    if ctx.rule != FillRule::NonZero {
        return false;
    }
    if let Some(joined) = ctx.joined {
        return joined;
    }
    let region = crate::reshape::PathShapes::on();
    let clips = ctx.source.is_some_and(Node::is_clipping_path);
    // No effects of fills and strokes come between: these are such effects, none draws, or the path is taken without them.
    let groups_next = region || ctx.item.is_some() || ctx.appearance.is_none_or(|a| !a.items.iter().any(crate::draws));
    if groups_next && let Some(joined) = LaterGroups::joined(ctx.stroke, ctx.rule).or_else(|| (region && clips).then_some(true)) {
        return joined;
    }
    let Some(appearance) = ctx.appearance else { return false };
    let one_sided = |s: &StrokeLayer| s.align != vectorcraft_doc::StrokeAlign::Center;
    if let Some(item) = ctx.item {
        return match appearance.items.get(item) {
            Some(AppearanceItem::Fill(f)) => !(f.effects.iter().any(crate::reshape::makes_outline) && ctx.stroke.is_some_and(shows_direction)),
            Some(AppearanceItem::Stroke(s)) => one_sided(s) && !shows_direction(s),
            None => false,
        };
    }
    let mut takes_area = region || clips || !appearance.items.iter().any(crate::draws);
    for item in appearance.items.iter().filter(|i| crate::draws(i)) {
        takes_area |= match (item_joins(ctx, item), item) {
            // An Offset Path makes its outline anew.
            (Some(true), _) => true,
            (Some(false), _) => return false,
            (None, AppearanceItem::Stroke(s)) if shows_direction(s) => return false,
            (None, AppearanceItem::Stroke(s)) => one_sided(s),
            (None, AppearanceItem::Fill(_)) => true,
        };
    }
    takes_area
}

/// [`joins_area`] of what runs on `item`, a fill or stroke drawn along the object's path: its own effects, then
/// those of the groups around the object.
fn item_joins(ctx: &GeomContext, item: &AppearanceItem) -> Option<bool> {
    let stroke = if let AppearanceItem::Stroke(s) = item { Some(s) } else { ctx.stroke };
    joins_area(item.effects(), stroke, ctx.rule).or_else(|| crate::raster::LaterGroups::joined(stroke, ctx.rule))
}

/// Does an Outline Stroke that runs before any Offset Path draw a stroke along each copy that a Transform effect
/// with context `ctx` makes ([`joins_area`])? The copies then stay as they are, and are not put together
/// ([`Copied`]). The first later effect that decides counts, as in [`fills_copies_together`]. `false` when an
/// Offset Path comes first on another fill or stroke along the same path.
pub(crate) fn outlines_copies(ctx: &GeomContext) -> bool {
    if let Some(joined) = ctx.joined {
        return !joined;
    }
    let on_object = ctx.item.is_none() && !crate::reshape::PathShapes::on();
    match ctx.appearance.filter(|a| on_object && a.items.iter().any(crate::draws)) {
        Some(a) => {
            let joins: Vec<Option<bool>> = a.items.iter().filter(|i| crate::draws(i)).map(|item| item_joins(ctx, item)).collect();
            joins.contains(&Some(false)) && !joins.contains(&Some(true))
        }
        None => crate::raster::LaterGroups::joined(ctx.stroke, ctx.rule) == Some(false),
    }
}

/// [`apply_geometry_with`] whose effects keep to `budget`, raised to what `path` costs where that
/// is more.
pub(crate) fn apply_geometry_within(effects: &[Effect], path: &PathData, bounds: Rect, ctx: &GeomContext, budget: Budget) -> PathData {
    apply_geometry_carrying_within(effects, path, bounds, ctx, budget, None)
}

/// [`apply_geometry_with`], and the [`Carry`] that moves the object's gradients along with the
/// effects that move the object as a whole.
pub fn apply_geometry_carrying(effects: &[Effect], path: &PathData, bounds: Rect, ctx: &GeomContext) -> (PathData, Carry) {
    let mut carry = Carry::default();
    let out = apply_geometry_carrying_within(effects, path, bounds, ctx, Budget::EFFECTS, Some(&mut carry));
    (out, carry)
}

/// [`apply_geometry_carrying`] on kurbo paths.
pub fn apply_geometry_bez_carrying(effects: &[Effect], path: &BezPath, bounds: Rect, ctx: &GeomContext) -> (BezPath, Carry) {
    let (out, carry) = apply_geometry_carrying(effects, &PathData::from_bezpath(path), bounds, ctx);
    (out.to_bezpath(), carry)
}

/// How gradients follow geometry effects. The Transform effect without copies maps placed
/// gradients as it maps the object (with copies, `crate::reshape` gives each copy its own). Free
/// Distort and the Warp effects move and scale them from the object's bounds before the effect to
/// its bounds after it. For the other geometry effects it is empty. A gradient fitted to the
/// object fits the geometry each effect makes, until a Transform effect turns, reflects or scales
/// it unevenly (a map after which a refit would not match the mapped gradient): it is fixed to its
/// fit on the geometry that effect takes, and then follows that effect and the ones after it as a
/// placed gradient does.
///
/// It also lists the visible Transform effects that move the art once and that the pass left out,
/// their results past the budget, by their index in the effect list it was given: the raster
/// effects before such an effect stay as they are, as the art does ([`Self::hide_skipped`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carry(Vec<CarryStep>, Vec<usize>);

/// Does `m` fix a gradient fitted to the object to its fit before mapping it? It does when a refit
/// would not reproduce the map (a turn, a reflection or an uneven scale) and `m` keeps area: a map
/// that flattens the geometry to a line (a scale of 0) leaves the gradient fitted, since mapping it
/// would flatten it to one color ([`vectorcraft_doc::node::flattens`]).
pub(crate) fn fixes_fit(m: craft_geom::Affine) -> bool {
    !vectorcraft_doc::node::flattens(m) && !vectorcraft_doc::node::keeps_gradient_fit(m)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CarryStep {
    /// Map `m`; `from` is the geometric bounds of the geometry it takes, which a fitted gradient
    /// fits before `m` moves it (none: fitted gradients stay fitted).
    Affine { m: craft_geom::Affine, from: Option<Rect> },
    /// From box `from` to box `to` (strokes: their stroke-inflated boxes).
    Boxes { from: Rect, to: Rect },
}

impl Carry {
    /// Bytes owned by the steps and skipped-effect index allocations, excluding the value itself.
    pub fn allocated_bytes(&self) -> usize {
        self.0.capacity() * std::mem::size_of::<CarryStep>() + self.1.capacity() * std::mem::size_of::<usize>()
    }

    /// Does effect `id` with merged params `p` on geometry with reference box `b` (`seed` for
    /// Random) move placed gradients? Free Distort does unless it leaves every corner in place, a
    /// Warp effect unless it has no bend and no distortion, and the Transform effect does without
    /// copies (with copies the original stays where it is, and `crate::reshape` gives each copy
    /// its own gradients).
    pub(crate) fn follows(id: &str, p: &Value, b: Rect, seed: u64) -> bool {
        match id {
            "distort.transform" => {
                let (m, copies) = distort::transform_map(b, p, seed);
                copies == 0 && m != craft_geom::Affine::IDENTITY && m.is_finite()
            }
            "distort.freeDistort" => {
                let corners = distort::free_distort_corners(b, p);
                let tol = 1e-9 * b.width().hypot(b.height()).max(1.0);
                let still =
                    [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].iter().zip(&corners).all(|(a, c)| c.distance((*a).into()) <= tol);
                !still && corners.iter().all(|c| c.x.is_finite() && c.y.is_finite())
            }
            _ if id.starts_with("warp.") => crate::warp::bends(id, p),
            _ => false,
        }
    }

    /// Does effect `id` move placed gradients from each path's bounds before it to its bounds
    /// after it, rather than by one map for the whole object?
    pub(crate) fn by_bounds(id: &str) -> bool {
        id == "distort.freeDistort" || id.starts_with("warp.")
    }

    /// How placed gradients follow effect `id` (as [`Self::follows`]) on an object whose geometric
    /// bounds are `from` before the effect and `to` after it; empty when they stay in place.
    pub(crate) fn of(id: &str, p: &Value, b: Rect, from: Option<Rect>, to: Option<Rect>, seed: u64) -> Carry {
        if !Self::follows(id, p, b, seed) {
            return Carry::default();
        }
        let step = match id {
            "distort.transform" => Some(CarryStep::Affine { m: distort::transform_map(b, p, seed).0, from }),
            _ => return Self::between(from, to),
        };
        Carry(step.into_iter().collect(), vec![])
    }

    /// [`Self::of`] for type, whose placed gradients also follow the effects that leave those of
    /// other objects in place (Offset Path, Roughen and the like): from the box `from` of its outlines
    /// before the effect to their box `to` after it. The copies of a Transform effect take their
    /// gradients along on their own.
    pub(crate) fn of_type(id: &str, p: &Value, b: Rect, from: Option<Rect>, to: Option<Rect>, seed: u64) -> Carry {
        if id == "distort.transform" || Self::follows(id, p, b, seed) { Self::of(id, p, b, from, to, seed) } else { Self::between(from, to) }
    }

    /// From box `from` to box `to`; empty when they are the same or one is missing or not finite.
    fn between(from: Option<Rect>, to: Option<Rect>) -> Carry {
        match (from, to) {
            (Some(from), Some(to)) if from != to && from.is_finite() && to.is_finite() => Carry(vec![CarryStep::Boxes { from, to }], vec![]),
            _ => Carry::default(),
        }
    }

    /// Does it leave gradients where they are?
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Does it move any of the gradients of `ap` (those drawn at a place in document space, a
    /// freeform gradient's own points included)? Callers check first, so an appearance shared with
    /// other objects is not copied for nothing.
    pub fn moves(&self, ap: &Appearance) -> bool {
        !self.0.is_empty() && (ap.has_positioned_gradient() || (self.pin().is_some() && ap.has_unplaced_gradient()))
    }

    /// The first step that fixes gradients fitted to the object: a map a refit would not
    /// reproduce, on geometry whose bounds are known.
    pub(crate) fn pin(&self) -> Option<usize> {
        self.0.iter().position(|s| matches!(s, CarryStep::Affine { m, from: Some(_) } if fixes_fit(*m)))
    }

    /// Move the gradients of `ap` along. Placed gradients take every step in turn; fitted ones
    /// are fixed to their fit at the first step [`Self::pin`] finds and take it and the steps
    /// after it.
    pub fn apply(&self, ap: &mut Appearance) {
        if !self.moves(ap) {
            return;
        }
        // The steps move placed gradients only; fitted ones become placed at the pin.
        let pin = self.pin();
        for (k, s) in self.0.iter().enumerate() {
            if Some(k) == pin
                && let CarryStep::Affine { from: Some(b), .. } = *s
            {
                ap.pin_gradients(b);
            }
            match *s {
                CarryStep::Affine { m, .. } => ap.transform_gradients(m),
                CarryStep::Boxes { from, to } => crate::reshape::follow_boxes(ap, from, to),
            }
        }
    }

    /// Undo the actual maps of already placed gradients. Failure only changes this temporary
    /// appearance; callers retain the stored row unchanged when a map cannot be inverted.
    pub(crate) fn unapply_placed(&self, ap: &mut Appearance) -> Option<()> {
        for step in self.0.iter().rev() {
            for item in &mut ap.items {
                if !matches!(item.paint(), vectorcraft_doc::color::Paint::Gradient(_)) {
                    continue;
                }
                let map = match *step {
                    CarryStep::Affine { m, .. } => m,
                    CarryStep::Boxes { from, to } => match item {
                        AppearanceItem::Fill(_) => crate::reshape::box_map(from, to),
                        AppearanceItem::Stroke(s) => crate::reshape::box_map(s.paint_bounds(from), s.paint_bounds(to)),
                    },
                };
                if vectorcraft_doc::node::flattens(map) {
                    return None;
                }
                let inverse = map.inverse();
                if !inverse.is_finite() {
                    return None;
                }
                if let vectorcraft_doc::color::Paint::Gradient(g) = item.paint_mut() {
                    g.transform(inverse);
                }
            }
        }
        Some(())
    }

    pub(crate) fn push(&mut self, more: Carry) {
        self.0.extend(more.0);
        self.1.extend(more.1);
    }

    /// The map that all the steps make together, the identity without any. `None` when a step moves
    /// gradients from box to box, and when the pass left out a Transform effect ([`Self::skipped`]).
    pub(crate) fn map(&self) -> Option<Affine> {
        if self.skipped() {
            return None;
        }
        self.0.iter().try_fold(Affine::IDENTITY, |all, step| match step {
            CarryStep::Affine { m, .. } => Some(*m * all),
            CarryStep::Boxes { .. } => None,
        })
    }

    /// Did the pass leave out a Transform effect that moves the art once ([`Self::hide_skipped`])?
    pub fn skipped(&self) -> bool {
        !self.1.is_empty()
    }

    /// Hide each Transform effect of `effects`, the list the pass was given, that it left out (its
    /// result past the budget): the art stays where it was, so the raster effects listed before it
    /// do not follow it ([`crate::raster::followed`]), and neither do those stored on the Transform
    /// effects after it. Other effects stay as they are.
    pub fn hide_skipped(&self, effects: &mut [Effect]) {
        for &i in &self.1 {
            crate::raster::leave_out(effects, i);
        }
    }

    /// Note that the Transform effect at index `i` of the pass's list was left out.
    pub(crate) fn skip(&mut self, i: usize) {
        if !self.1.contains(&i) {
            self.1.push(i);
        }
    }
}

/// [`apply_geometry_within`], adding to `carry` how gradients follow each effect.
pub(crate) fn apply_geometry_carrying_within(
    effects: &[Effect],
    path: &PathData,
    bounds: Rect,
    ctx: &GeomContext,
    budget: Budget,
    carry: Option<&mut Carry>,
) -> PathData {
    // Without overlays to show, the chain runs its plug-ins and always comes to its end.
    chain(effects, path, bounds, ctx, budget, (carry, None, None)).unwrap_or_else(|| path.clone())
}

/// [`apply_geometry_bez_carrying`], also gathering what its live-effect plug-ins show besides
/// geometry into `overlays`, in the order they run. Their results come from their cache alone, as
/// drawing the same geometry left it: this never runs a plug-in, and is `None` when one hasn't run
/// on what it is given here, or the cache has let the result go since. What the other effects make
/// is kept in `steps`, the object's own, so that looking again runs only what hasn't run.
pub fn apply_geometry_bez_showing(
    effects: &[Effect],
    path: &BezPath,
    bounds: Rect,
    ctx: &GeomContext,
    (overlays, steps): (&mut Vec<Arc<Overlay>>, &mut Steps),
) -> Option<(BezPath, Carry)> {
    let mut carry = Carry::default();
    let out = chain(effects, &PathData::from_bezpath(path), bounds, ctx, Budget::EFFECTS, (Some(&mut carry), Some((overlays, steps)), None))?;
    Some((out.to_bezpath(), carry))
}

/// What the effects other than live-effect plug-ins made of one object while its overlays were
/// looked for ([`apply_geometry_bez_showing`]). Kept with an object whose plug-ins' results aren't
/// all in their cache yet, it lets the next look, when the cache changes, repeat only the plug-ins'
/// lookups and the effects after a plug-in whose result has come. Each object has its own, and a
/// changed object starts a new one.
#[derive(Clone, Debug, Default)]
pub struct Steps(Vec<Step>);

/// Which evaluation of an effect a [`Step`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StepAt {
    /// The list the effect is in: the object's, or the index of the fill or stroke whose effects it
    /// is in ([`GeomContext::item`]).
    list: Option<usize>,
    /// The object's effects run again for a fill that paints a [`Part`] of its path.
    again: bool,
    /// The effect runs on the part that such a fill paints, and not on the whole path.
    part: bool,
    /// The effect's place among those the chain runs.
    effect: usize,
}

/// One effect's result in [`Steps`], and what it was given.
#[derive(Clone, Debug)]
struct Step {
    at: StepAt,
    rule: FillRule,
    bounds: Rect,
    limit: Budget,
    input: PathData,
    /// What it made: `None` when the result didn't fit `limit`.
    made: Option<PathData>,
}

impl Steps {
    /// Whether it holds no result yet.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What the effect at `at` made of `input`, filled by `rule`, with reference box `bounds` within
    /// `limit`, when it was given just that last time; else it runs `make` and keeps what it makes.
    fn made(
        &mut self,
        at: StepAt,
        (input, rule, bounds, limit): (&PathData, FillRule, Rect, Budget),
        make: impl FnOnce() -> Option<PathData>,
    ) -> Option<PathData> {
        let i = self.0.iter().position(|s| s.at == at);
        if let Some(s) = i.and_then(|i| self.0.get(i)).filter(|s| s.rule == rule && s.bounds == bounds && s.limit == limit && s.input == *input) {
            return s.made.clone();
        }
        let made = make();
        let step = Step { at, rule, bounds, limit, input: input.clone(), made: made.clone() };
        match i.and_then(|i| self.0.get_mut(i)) {
            Some(s) => *s = step,
            None => self.0.push(step),
        }
        made
    }
}

/// The steps of 3D geometry ([`spend_geometry_work`]) one anchor a geometry effect reads or makes
/// counts as.
pub(crate) const ANCHOR_WORK: usize = 16;

/// The steps one anchor counts as in one pass of Simplify: about 32 points of the outlines there are
/// each measured to a curve.
const SIMPLIFY_WORK: usize = 256;

/// The steps one run of a live-effect plug-in counts as, however much it does: half the instructions
/// a run may use on a small path. A run has limits of its own, on time too.
const PLUGIN_WORK: usize = 25_000_000;

/// The steps geometry effect `id` counts as on `path` before it is applied: its anchors read, a
/// plug-in's run, and the passes of Simplify, each of which takes away about half the anchors that
/// can go. Those that do more count it themselves as they are applied.
fn effect_work(id: &str, path: &PathData) -> usize {
    let anchors = path.anchor_count();
    let run = if vectorcraft_plugins::effect::plugin_id(id).is_some() {
        PLUGIN_WORK
    } else if id == crate::addons::path::SIMPLIFY && anchors <= crate::addons::path::MAX_SIMPLIFY_ANCHORS {
        let passes = (usize::BITS - anchors.leading_zeros()) as usize;
        anchors.saturating_mul(SIMPLIFY_WORK).saturating_mul(passes)
    } else {
        0
    };
    anchors.saturating_mul(ANCHOR_WORK).saturating_add(run)
}

/// The steps of 3D geometry one anchor or dash counts as when a stroke is outlined or a path offset.
const OUTLINE_WORK: usize = 64;

/// The most dashes a stroke is outlined in: a pattern that makes more draws a solid line.
const MAX_DASHES: f64 = 200_000.0;

/// The most entries of a dash pattern that are followed along one path.
const MAX_DASH_ENTRIES: usize = 20_000_000;

/// Counts the steps of outlining `path` within `reach` of it in `dashes` dashes and gaps, before it
/// is done: its anchors and dashes, and the pairs of its segments whose outlines may cross. `false`
/// as [`spend_geometry_work`] gives it.
pub(crate) fn spend_outline_work(path: &PathData, reach: f64, dashes: usize) -> bool {
    let boxes: Vec<Rect> = vectorcraft_three_d::segment_boxes(path).into_iter().map(|b| b.inflate(reach, reach)).collect();
    let pieces = 1 + dashes / boxes.len().max(1);
    spend_geometry_work(path.anchor_count().saturating_add(dashes).saturating_mul(OUTLINE_WORK)) && spend_overlap_work(&boxes, pieces)
}

/// Counts the steps of outlining stroke `s` along `path` before it is done ([`spend_outline_work`]).
/// Its dashes are measured along the control points, which are no shorter than the curves. Each
/// subpath, and each corner where the dashes are aligned to corners, takes the whole pattern once more.
/// A pattern without a length, or with more than [`MAX_DASHES`] dashes between the ends of the
/// segments, draws a solid line and counts none. Dashes aligned to corners are fitted to each run in
/// whole patterns, which leaves at least two thirds of them.
pub(crate) fn spend_stroke_work(path: &PathData, s: &StrokeLayer) -> bool {
    let dashes = s.dash.as_ref().map_or(0, |d| {
        let segments = path.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(move |i| sp.segment(i)));
        let (mut longest, mut shortest) = (0.0f64, 0.0f64);
        for c in segments {
            longest += c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3);
            shortest += c.p0.distance(c.p3);
        }
        let per_point = d.pattern.len() as f64 / d.pattern.iter().sum::<f64>();
        let fewest = shortest * per_point * if d.align_corners { 2.0 / 3.0 } else { 1.0 };
        if !(per_point > 0.0 && fewest <= MAX_DASHES) {
            return 0;
        }
        // An odd pattern repeats with dashes and gaps swapped.
        let entries = d.pattern.len().saturating_mul(1 + d.pattern.len() % 2);
        let along = (longest * per_point).min(MAX_DASHES) as usize;
        let runs = path.subpaths.len().saturating_add(if d.align_corners { path.anchor_count() } else { 0 });
        along.saturating_add(runs.saturating_mul(entries)).min(MAX_DASH_ENTRIES)
    });
    // An inside or outside stroke is outlined at twice its width, and cut to its side.
    spend_outline_work(path, s.width * s.profile_max().max(1.0), dashes)
}

/// The parameter that measures a Warp or Twist from the bounds of the path with its strokes instead
/// of the bounds of its outline ([`takes_stroke_bounds`]).
pub const STROKE_BOUNDS: &str = "strokeBounds";

/// Does effect `id` take [`STROKE_BOUNDS`]: a Warp or Twist?
pub fn takes_stroke_bounds(id: &str) -> bool {
    id == "distort.twist" || id.starts_with("warp.")
}

/// Does effect `id` with params `p` measure the path with its strokes?
pub(crate) fn measures_strokes(id: &str, p: &Value) -> bool {
    takes_stroke_bounds(id) && util::flag(p, STROKE_BOUNDS, false)
}

/// The reference box of effect `id` with params `p` on `path`, whose box is `b` otherwise: with
/// [`STROKE_BOUNDS`], grown to what the strokes of `ctx`'s object that show paint along `path`, or
/// for the effects of one fill or stroke to what that stroke paints. `scale` is what the Transform
/// effects before this one scaled the strokes by ([`stroke_step`]).
pub(crate) fn stroked_box(id: &str, p: &Value, path: &PathData, b: Rect, ctx: &GeomContext, scale: f64) -> Rect {
    if !measures_strokes(id, p) {
        return b;
    }
    let Some(own) = path.bounds() else { return b };
    let items = ctx.appearance.into_iter().flat_map(|a| a.items.iter().enumerate());
    let strokes = items.filter(|(i, _)| ctx.item.is_none_or(|own| own == *i)).filter_map(|(_, item)| match item {
        AppearanceItem::Stroke(s) if (s.visible || s.measure_in_clip_fill) && s.opacity > 0.0 && !s.paint.is_none() && s.width * scale > 0.0 => {
            Some(s)
        }
        _ => None,
    });
    let mut outline = None;
    strokes.fold(b, |out, s| {
        let mut s = Cow::Borrowed(s);
        if scale != 1.0 {
            let s = s.to_mut();
            s.width *= scale;
            s.dash.iter_mut().for_each(|dash| dash.scale(scale));
        }
        let painted = s.bounds_on(outline.get_or_insert_with(|| path.to_bezpath()), own);
        if painted.is_finite() { out.union(painted) } else { out }
    })
}

/// What a Transform effect with map `map` and `options` scales strokes by: with Scale Strokes & Effects
/// on, the mean scale of the map, else `1.0`. A map that flattens the path leaves its strokes no width,
/// and with Transform Objects off it leaves them as they are.
pub(crate) fn stroke_scale(map: Affine, options: distort::TransformOptions) -> f64 {
    let factor = vectorcraft_doc::Scaling::factor(map).filter(|k| options.strokes && k.is_finite() && (options.objects || *k > 0.0));
    factor.unwrap_or(1.0)
}

/// What effect `id` with params `p` on art with bounds `b` (`seed` for Random) scales the strokes by that
/// a later effect measures ([`stroked_box`]): the [`stroke_scale`] of a Transform effect. `1.0` for any
/// other effect, and for one that makes copies: in one outline, they are measured with the strokes of the
/// original.
fn stroke_step(id: &str, p: &Value, b: Rect, seed: u64) -> f64 {
    let moves = id == "distort.transform" && distort::transform_map(b, p, seed).1 == 0;
    if moves { stroke_scale(distort::transform_affine(b, p, seed), distort::TransformOptions::of(p)) } else { 1.0 }
}

/// Where [`chain`] gathers what live-effect plug-ins show, and keeps what the other effects make.
pub(crate) type Showing<'a> = (&'a mut Vec<Arc<Overlay>>, &'a mut Steps);

/// What [`chain`] fills in besides the path: where its effects carry the object's points, what its
/// plug-ins show, and what is left to work out effects with.
pub(crate) type ChainOut<'a, 'b> = (Option<&'a mut Carry>, Option<Showing<'b>>, Option<&'a mut Budget>);

/// [`apply_geometry_carrying_within`]. Given `showing`, it gathers what its live-effect plug-ins
/// show besides geometry into its overlays and takes their results from their cache alone
/// ([`vectorcraft_plugins::effect::cached`]): `None` when one isn't there. The other effects' results
/// then come from its [`Steps`] when they ran on the same input before. Given `work`, it takes what
/// `path` and each effect's result cost from it: `None` once one doesn't fit, before that effect is
/// worked out where [`expected`] tells.
pub(crate) fn chain(effects: &[Effect], path: &PathData, bounds: Rect, ctx: &GeomContext, budget: Budget, out: ChainOut<'_, '_>) -> Option<PathData> {
    let (whole, part) = run(effects, path, bounds, ctx, budget, None, out)?;
    Some(part.map_or(whole, |p| p.path))
}

/// [`apply_geometry_carrying_within`] with, for a fill that paints a [`Part`] of its path, the whole
/// path as the effects leave it, which the effects after them measure, and the [`Places`] of the part
/// in it when they are known.
pub(crate) fn apply_geometry_measured_within(
    effects: &[Effect],
    path: &PathData,
    bounds: Rect,
    ctx: &GeomContext,
    budget: Budget,
    carry: &mut Carry,
) -> (PathData, Option<(PathData, Option<Places>)>) {
    match run(effects, path, bounds, ctx, budget, None, (Some(carry), None, None)) {
        Some((whole, Some(part))) => {
            let places = part.at.map(|at| Places { at, count: whole.subpaths.len() });
            (part.path, Some((whole, places)))
        }
        Some((whole, None)) => (whole, None),
        // Without overlays to show, the chain always comes to its end.
        None => (path.clone(), None),
    }
}

/// The places of the subpaths of a [`Part`] among the `count` subpaths of its whole path.
#[derive(Clone, Debug)]
pub(crate) struct Places {
    at: Vec<usize>,
    count: usize,
}

impl Places {
    /// Does the geometry effect `id` go by the place of a subpath in its path (the noise of Roughen and
    /// Tweak)?
    fn counts(id: &str) -> bool {
        matches!(id, "distort.roughen" | "distort.tweak")
    }

    /// These places once effect `id` ran on the part: `None` when it does not keep them.
    pub(crate) fn after(self, id: &str) -> Option<Self> {
        open_fills::keeps_places(id).then_some(self)
    }

    /// These places once an effect made `next`, whole copies, of `whole`: without the subpaths that have
    /// no anchors when it left them out ([`places_without_empty`]).
    pub(crate) fn drawn(self, whole: &PathData, next: &[PathData]) -> Self {
        let drawn = places_without_empty(&self.at, whole).filter(|_| !next.iter().any(has_empty));
        drawn.map_or(self, |(at, count)| Self { at, count })
    }

    /// What `make`, the effect `id`, makes of `part`, the subpaths at these places or whole copies of
    /// them. An effect that goes by the places of the subpaths finds each at its own, with a single
    /// point at every other place.
    pub(crate) fn apply(&self, id: &str, part: &PathData, make: impl FnOnce(&PathData) -> Option<PathData>) -> Option<PathData> {
        let copies = if self.at.is_empty() { 0 } else { part.subpaths.len() / self.at.len() };
        let made = copies * self.count;
        let places = followed_places(Some(&self.at), self.count, made).filter(|places| Self::counts(id) && places.len() == part.subpaths.len());
        let (Some(places), Some(point)) = (places, part.subpaths.iter().find_map(|sp| sp.anchors.first())) else { return make(part) };
        let mut whole = vec![craft_geom::SubPath::polyline(&[point.p], false); made];
        for (&place, sp) in places.iter().zip(&part.subpaths) {
            whole.get_mut(place)?.clone_from(sp);
        }
        let out = make(&PathData::new(whole))?;
        Some(PathData::new(places.iter().filter_map(|&place| out.subpaths.get(place).cloned()).collect()))
    }
}

/// Can a visible geometry effect in `later` make other art of the copies of a path on one path than of each
/// copy by itself? One that reshapes each subpath alone, given the box of them all, can't, unless it goes by
/// the place of the subpath ([`Places::counts`]).
pub(crate) fn joins_copies<'a>(later: impl IntoIterator<Item = &'a Effect>) -> bool {
    later.into_iter().any(|e| {
        let id = &e.id;
        e.visible && is_geometry(id) && (Places::counts(id) || !(open_fills::keeps_places(id) || open_fills::keeps_open(id)))
    })
}

/// The subpaths of a path that a fill paints: the closed ones ([`open_fills::CLOSED_PARTS`]), or the
/// open ones ([`open_fills::OPEN_PARTS`]).
#[derive(Clone, Debug, Default)]
struct Part {
    path: PathData,
    /// See [`open_fills::FillPart::at`].
    at: Option<Vec<usize>>,
    /// See [`open_fills::FillPart::reclosed`].
    reclosed: bool,
}

/// The place of each subpath that had a place `at` among `count`, once effects that keep the places of
/// subpaths ([`open_fills::keeps_places`]) made `made` subpaths of them. `None` when those are not the
/// same subpaths, once or in copies.
pub(crate) fn followed_places(at: Option<&[usize]>, count: usize, made: usize) -> Option<Vec<usize>> {
    let at = at.filter(|_| count > 0 && made > 0 && made.is_multiple_of(count))?;
    Some((0..made / count).flat_map(|copy| at.iter().map(move |i| copy * count + i)).collect())
}

/// Does `path` hold a subpath without anchors?
pub(crate) fn has_empty(path: &PathData) -> bool {
    path.subpaths.iter().any(|sp| sp.anchors.is_empty())
}

/// The places `at` among the subpaths of `path` once those without anchors are left out of it, as a
/// Transform effect that makes copies does ([`distort::drop_empty_subpaths`]), and how many subpaths are
/// left. `None` when it has none without anchors.
pub(crate) fn places_without_empty(at: &[usize], path: &PathData) -> Option<(Vec<usize>, usize)> {
    if !has_empty(path) {
        return None;
    }
    let mut left = 0;
    let mut places = vec![];
    for (i, _) in path.subpaths.iter().enumerate().filter(|(_, sp)| !sp.anchors.is_empty()) {
        if at.binary_search(&i).is_ok() {
            places.push(left);
        }
        left += 1;
    }
    Some((places, left))
}

impl Part {
    /// The part of `path` that the effect `id` keeps. `at`: the places of the subpaths of `path`.
    fn kept(id: &str, path: &PathData, at: Option<Vec<usize>>, reclosed: bool) -> Self {
        let closed = id == open_fills::CLOSED_PARTS;
        let at = at.map(|at| at.into_iter().zip(&path.subpaths).filter(|(_, sp)| sp.closed == closed).map(|(i, _)| i).collect());
        Self { path: open_fills::parts(id, path).unwrap_or_default(), at, reclosed }
    }

    /// The part of `path`, a whole path, that the effect `id` keeps.
    fn of(id: &str, path: &PathData) -> Self {
        Self::kept(id, path, Some((0..path.subpaths.len()).collect()), false)
    }

    /// The part that was at the places `at` of `whole` ([`followed_places`]) once the effect `id` made
    /// `next` of it. `reclosed`: as it was for that part. `None` when the effect keeps no places.
    fn followed(id: &str, (at, reclosed): (Option<&[usize]>, bool), whole: &PathData, next: &PathData) -> Option<Self> {
        if !open_fills::keeps_places(id) {
            return None;
        }
        let drawn = at.and_then(|at| places_without_empty(at, whole)).filter(|_| !has_empty(next));
        let (at, count) = drawn.as_ref().map_or((at, whole.subpaths.len()), |(at, count)| (Some(at.as_slice()), *count));
        let at = followed_places(at, count, next.subpaths.len())?;
        let subpaths = at.iter().filter_map(|&i| next.subpaths.get(i).cloned()).collect();
        Some(Self { path: PathData { subpaths }, at: Some(at), reclosed: reclosed || !open_fills::keeps_ends(id) })
    }

    /// The part that the effect `id` made of the geometry `part` alone, `made`, as it made `next` of
    /// `whole`. A Transform effect can make fewer copies of the whole path, which is larger: the part
    /// then has no more of them.
    fn remade(id: &str, (part, mut made): (&PathData, PathData), (whole, next): (&PathData, &PathData)) -> Self {
        let drawn = |path: &PathData| path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count();
        if id == "distort.transform"
            && let Some(copies) = drawn(next).checked_div(drawn(whole))
        {
            distort::drop_empty_subpaths(&mut made);
            made.subpaths.truncate(copies * drawn(part));
        }
        Self { path: made, at: None, reclosed: true }
    }

    /// Keep this part on `item`, a fill whose first effect gives a part of its path: the path holds
    /// effects of the object, so that its subpaths do not tell the part.
    fn keep(self, item: &mut AppearanceItem) {
        if let AppearanceItem::Fill(f) = item {
            f.part = Some(Arc::new(self.into()));
        }
    }
}

impl From<Part> for open_fills::FillPart {
    fn from(part: Part) -> Self {
        Self { path: part.path, at: part.at, reclosed: part.reclosed }
    }
}

/// The part that `item`, a fill that paints one, holds ([`Part::keep`]).
fn kept_part(item: &AppearanceItem) -> Option<&open_fills::FillPart> {
    match item {
        AppearanceItem::Fill(f) if paints_part(item) => f.part.as_deref(),
        _ => None,
    }
}

/// Keep, on each fill of `one` that paints a [`Part`] of its path, that part of the path as it is: the
/// effects of the object are to be applied to the path one by one ([`advanced_parts`]), and one of them
/// can close or join its subpaths.
pub(crate) fn start_parts(one: &mut Node) {
    if !one.appearance.items.iter().any(paints_part) {
        return;
    }
    let Some((path, _)) = crate::reshape::leaf_geometry(one) else { return };
    // Fills that paint the same subpaths share them.
    let mut parts: Vec<(String, Arc<open_fills::FillPart>)> = vec![];
    for item in one.appearance.items.iter_mut().filter(|i| paints_part(i)) {
        let Some(id) = item.effects().first().map(|e| e.id.clone()) else { continue };
        let known = parts.iter().find(|(part, _)| *part == id).map(|(_, part)| part.clone());
        let part = known.unwrap_or_else(|| {
            let part: Arc<open_fills::FillPart> = Arc::new(Part::of(&id, &path).into());
            parts.push((id, part.clone()));
            part
        });
        if let AppearanceItem::Fill(f) = item {
            f.part = Some(part);
        }
    }
}

/// Does one of `items` keep the [`Part`] of its path that it paints ([`start_parts`]) and need it: does
/// the path no longer tell the part by which of its subpaths are closed?
pub(crate) fn needs_parts(items: &[AppearanceItem]) -> bool {
    items.iter().filter_map(kept_part).any(|part| part.reclosed || part.at.is_none())
}

/// Let the subpaths of the path of `items` tell each [`Part`] that they paint.
pub(crate) fn forget_parts(items: &mut [AppearanceItem]) {
    for i in items {
        if let AppearanceItem::Fill(f) = i {
            f.part = None;
        }
    }
}

/// The subpaths without anchors are left out of `path`, the path of `items`: each [`Part`] that they
/// keep finds its subpaths among those that are left ([`places_without_empty`]).
pub(crate) fn parts_without_empty(items: &mut [AppearanceItem], path: &PathData) {
    if !has_empty(path) {
        return;
    }
    for i in items {
        if let AppearanceItem::Fill(f) = i
            && let Some(part) = &mut f.part
        {
            let part = Arc::make_mut(part);
            part.at = part.at.as_deref().and_then(|at| places_without_empty(at, path)).map(|(at, _)| at);
            distort::drop_empty_subpaths(&mut part.path);
        }
    }
}

/// The fills and strokes `items` of a path, once effect `id` with params `p`, whose reference box is
/// `b`, made `next` of the path, which was `whole`: each part they keep has taken the effect too, as
/// `copied` says. `next` is what the effect made of its [`Copied::source`]. The parts together keep to
/// `limit`, or to what they cost already where that is more. `None` when the effect is left out for one
/// of them, and so for the path. The inner one is `None` when they keep no part.
pub(crate) fn advanced_parts(
    items: &[AppearanceItem],
    (id, p, b): (&str, &Value, Rect),
    (whole, next, copied): (&PathData, &PathData, Copied),
    ctx: &GeomContext,
    limit: Budget,
) -> Option<Option<Vec<AppearanceItem>>> {
    if !items.iter().any(paints_part) {
        return Some(None);
    }
    // Fills that paint the same subpaths share them.
    let mut parts: Vec<(&open_fills::FillPart, Option<Arc<open_fills::FillPart>>)> = vec![];
    for part in items.iter().filter_map(kept_part) {
        if parts.iter().all(|(p, _)| *p != part) {
            parts.push((part, None));
        }
    }
    let held = parts.iter().fold(Budget { anchors: 0, lines: 0 }, |all, (part, _)| all.plus(Budget::of(&part.path)));
    let mut left = limit.at_least(held);
    for (part, made) in &mut parts {
        let follow = || Part::followed(id, (part.at.as_deref(), part.reclosed), whole, next);
        let part = match copied.keeps_subpaths().then(follow).flatten() {
            Some(part) => part,
            None if part.path.is_empty() => Part::default(),
            None => {
                let taken = copied.source(&part.path);
                // The whole path was charged for the copies the effect makes.
                let again = || apply_counted(id, p, &taken, b, ctx, left, false);
                let made = vectorcraft_doc::live::without_second_charge(vectorcraft_doc::live::generation_refusals(), again)?;
                let part = Part::remade(id, (&taken, made), (&copied.source(whole), next));
                Part { path: copied.together(part.path, taken.subpaths.len()), ..part }
            }
        };
        let cost = Budget::of(&part.path);
        if !left.fits(cost) {
            note_incomplete_effect();
            return None;
        }
        left = left.minus(cost);
        *made = Some(Arc::new(part.into()));
    }
    let mut out = items.to_vec();
    for (item, source) in out.iter_mut().zip(items) {
        let made = kept_part(source).and_then(|part| parts.iter().find(|(p, _)| *p == part)).and_then(|(_, made)| made.clone());
        if let (AppearanceItem::Fill(f), Some(made)) = (item, made) {
            f.part = Some(made);
        }
    }
    Some(Some(out))
}

/// `m` is the path or compound path `n` with the geometry effects of the object in its geometry.
/// Keep, on each fill of `m` that paints a [`Part`] of its path, that part as those effects make it:
/// the subpaths of `m` do not tell it.
pub fn keep_parts(n: &Node, m: &mut Node, doc: Option<&Document>) {
    if !n.appearance.effects.iter().any(crate::group::can_close) || !n.appearance.items.iter().any(paints_part) {
        return;
    }
    let Some((path, _)) = crate::reshape::leaf_geometry(m) else { return };
    let ctx = GeomContext { doc, ..GeomContext::of(n) };
    // Fills that paint the same subpaths share them, and the effects run once for them.
    let mut parts: Vec<(&AppearanceItem, Option<Arc<open_fills::FillPart>>)> = vec![];
    for (item, source) in m.appearance.items.iter_mut().zip(&n.appearance.items).filter(|(_, source)| paints_part(source)) {
        let same = |of: &AppearanceItem| of.effects()[0].id == source.effects()[0].id && kept_part(of) == kept_part(source);
        let known = parts.iter().find(|(of, _)| same(of)).map(|(_, part)| part.clone());
        let part = known.unwrap_or_else(|| {
            let part = part_after(source, &path, &ctx).map(|part| Arc::new(part.into()));
            parts.push((source, part.clone()));
            part
        });
        if let (AppearanceItem::Fill(f), Some(part)) = (item, part) {
            f.part = Some(part);
        }
    }
}

/// `item` of a new path `path`, which has the geometry effects of the object of `ctx` in it, made
/// from `source`, the object's own fill or stroke: it keeps the [`Part`] that it paints, which `path`
/// does not tell. Unchanged when `path` does.
pub(crate) fn with_part(mut item: AppearanceItem, source: &AppearanceItem, path: &PathData, ctx: &GeomContext) -> AppearanceItem {
    if ctx.source.is_some_and(|n| n.appearance.effects.iter().any(crate::group::can_close))
        && let Some(part) = part_after(source, path, ctx)
    {
        part.keep(&mut item);
    }
    item
}

/// The [`Part`] that `item`, a fill of the object of `ctx`, paints of `path`, the object's path after
/// its geometry effects. `None` when it paints the whole path.
fn part_after(item: &AppearanceItem, path: &PathData, ctx: &GeomContext) -> Option<Part> {
    let e = item.effects().first().filter(|_| paints_part(item))?;
    row_part(e, path, &ctx.item(item), Budget::EFFECTS, None)
}

/// Does `item` paint a [`Part`] of its path? The effect for it is the first of its effects.
pub(crate) fn paints_part(item: &AppearanceItem) -> bool {
    item.effects().first().is_some_and(|e| open_fills::is_part_effect(&e.id))
}

/// The part of `path` that a fill with the effect `e` first paints: the one it keeps ([`Part::keep`]),
/// or the subpaths of `path` that `e` tells. An effect of the object that can close an open subpath, or
/// join it to another, runs again on the part that the object's path has before it. `None` when
/// `showing` has no result for a live-effect plug-in in it.
fn row_part(e: &Effect, path: &PathData, ctx: &GeomContext, budget: Budget, showing: Option<&mut Steps>) -> Option<Part> {
    if let Some(part) = ctx.part {
        return Some(Part { path: part.path.clone(), at: part.at.clone(), reclosed: part.reclosed });
    }
    let source = ctx.source.filter(|n| ctx.item.is_some() && n.appearance.effects.iter().any(crate::group::can_close));
    let Some((n, (path, _))) = source.and_then(|n| Some((n, crate::reshape::leaf_geometry(n)?))) else {
        return Some(Part::of(&e.id, path));
    };
    let object = GeomContext { doc: ctx.doc, ..GeomContext::of(n) };
    let bounds = path.bounds().unwrap_or_default();
    let start = Part::of(&e.id, &path);
    // What the plug-ins of the object show is shown for the whole path.
    let mut shown = vec![];
    let showing = showing.map(|steps| (&mut shown, steps));
    // The object's path was charged for the copies these effects make.
    let again = || run(&n.appearance.effects, &path, bounds, &object, budget, Some(start), (None, showing, None));
    let (_, part) = vectorcraft_doc::live::without_second_charge(vectorcraft_doc::live::generation_refusals(), again)?;
    Some(part.unwrap_or_default())
}

/// How an effect takes a path: as it is, or as the copies need it that an Offset Path takes later
/// ([`crate::offset::to_copy`]).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Copied {
    /// The map from each copy to the next, when the effect makes such copies.
    pub map: Option<Affine>,
    /// The rule that fills the path.
    pub rule: FillRule,
}

impl Copied {
    /// `path` as the effect takes it.
    pub(crate) fn source<'s>(&self, path: &'s PathData) -> Cow<'s, PathData> {
        match self.map {
            Some(_) => Cow::Owned(crate::offset::to_copy(path.clone(), self.rule)),
            None => Cow::Borrowed(path),
        }
    }

    /// `made`, which the effect made of a [`Self::source`] of `each` subpaths, with its copies put
    /// together where an Offset Path takes them.
    pub(crate) fn together(&self, made: PathData, each: usize) -> PathData {
        match self.map {
            Some(m) => crate::offset::united(made, self.rule, (m, each)),
            None => made,
        }
    }

    /// Has a [`Self::source`] the subpaths of the path? An outline can have others.
    fn keeps_subpaths(&self) -> bool {
        self.map.is_none() || self.rule == FillRule::NonZero
    }
}

/// One effect of a chain, and what it is given besides the geometry.
struct Link<'a> {
    e: &'a Effect,
    p: &'a Value,
    bounds: Rect,
    limit: Budget,
    ctx: &'a GeomContext<'a>,
    at: StepAt,
    copied: Copied,
}

impl Link<'_> {
    /// What the effect makes of `input`, as [`Self::make`] gives it, with its copies put together.
    fn apply(&self, input: &PathData, showing: &mut Option<Showing<'_>>) -> Option<Option<PathData>> {
        let source = self.copied.source(input);
        Some(self.make(&source, (false, true), showing)?.map(|made| self.copied.together(made, source.subpaths.len())))
    }

    /// What the effect makes of `input`: the inner `None` when it is left out, the outer one when
    /// `showing` needs the result of a plug-in that is not in the cache. `part`: `input` is the part
    /// that a fill paints. `shows`: whether what a plug-in shows is gathered.
    fn make(&self, input: &PathData, (part, shows): (bool, bool), showing: &mut Option<Showing<'_>>) -> Option<Option<PathData>> {
        let Self { e, p, bounds, limit, ctx, at, .. } = *self;
        let one = || apply_one(&e.id, p, input, bounds, ctx, limit, false);
        Some(match (showing.as_mut(), vectorcraft_plugins::effect::plugin_id(&e.id)) {
            (Some((out, _)), Some(plugin)) => {
                let ran = vectorcraft_plugins::effect::cached(plugin, p, input, bounds, ctx.rule, ctx.paints())?;
                // Kept as `apply_one` keeps a plug-in's geometry: only when it fits. The overlay goes
                // with it, so that the canvas shows nothing for geometry drawing left out.
                if limit.fits(Budget::of(&ran.path)) {
                    if shows {
                        out.extend(ran.overlay);
                    }
                    Some(ran.path)
                } else {
                    None
                }
            }
            (Some((_, steps)), None) => steps.made(StepAt { part, ..at }, (input, ctx.rule, bounds, limit), one),
            (None, _) => one(),
        })
    }

    /// What the effect makes of `whole`, and of the `part` of it that a fill paints. It measures
    /// `whole` for both, and is left out for both when it is for one.
    fn apply_part(&self, whole: &PathData, part: &Part, showing: &mut Option<Showing<'_>>) -> Option<Option<(PathData, Part)>> {
        let refusals = vectorcraft_doc::live::generation_refusals();
        let source = self.copied.source(whole);
        let Some(made) = self.make(&source, (false, false), showing)? else { return Some(None) };
        // An effect can go by the place of a subpath in the path (the noise of Roughen).
        let follow = || Part::followed(&self.e.id, (part.at.as_deref(), part.reclosed), whole, &made);
        let part = match self.copied.keeps_subpaths().then(follow).flatten() {
            Some(part) => part,
            None => {
                let taken = self.copied.source(&part.path);
                if !spend_geometry_work(effect_work(&self.e.id, &taken)) {
                    return Some(None);
                }
                // The whole path was charged for the copies the effect makes.
                let again = || self.make(&taken, (true, true), showing);
                let Some(remade) = vectorcraft_doc::live::without_second_charge(refusals, again)? else { return Some(None) };
                let part = Part::remade(&self.e.id, (&taken, remade), (&source, &made));
                Part { path: self.copied.together(part.path, taken.subpaths.len()), ..part }
            }
        };
        Some(Some((self.copied.together(made, source.subpaths.len()), part)))
    }
}

/// [`chain`], for the whole path and for the [`Part`] of it that a fill paints, once an effect of the
/// list gives one or from the start with `part`. Each effect measures the whole path, so that the fill
/// is where it is when it paints every subpath.
fn run(
    effects: &[Effect],
    path: &PathData,
    bounds: Rect,
    ctx: &GeomContext,
    budget: Budget,
    mut part: Option<Part>,
    (mut carry, mut showing, mut work): ChainOut<'_, '_>,
) -> Option<(PathData, Option<Part>)> {
    let again = part.is_some();
    let visible_fx: Vec<&Effect> = effects.iter().filter(|e| e.visible && is_geometry(&e.id)).collect();
    let fx = optimize_geometry_effects(&visible_fx, offsets_first(ctx));
    if !fx.is_empty() && work.as_deref_mut().is_some_and(|left| !left.take(Budget::of(path))) {
        return None;
    }
    // What the object's own Transform effects do to the raster effects of the fill or stroke.
    let owner = ctx.item.and(ctx.appearance).and_then(|a| ctx.ran.or_else(|| crate::raster::contents_step(&a.effects, ctx.seed)));
    // `budget` raised to what `path` costs, measured once, and only for a path that has geometry
    // effects.
    let mut limit = None;
    let mut cur = path.clone();
    let mut b = bounds;
    let mut first = true;
    // What the Transform effects so far scaled the strokes by.
    let mut strokes = 1.0;
    // `effects` with the Transform effects left out so far hidden: a later one's reference point
    // counts the raster effects as they are then drawn.
    let mut ran = Cow::Borrowed(effects);
    // Whether a clip, a compound shape or a Pathfinder operation takes the object's path: then its own
    // effects make that path, whatever effects its fills and strokes have.
    let region = crate::reshape::PathShapes::on();
    // Whether an Offset Path comes after all of these: on a fill or stroke, when they are the object's
    // effects, or on a group around the object.
    let on_item = |a: &Appearance| a.items.iter().any(|i| crate::paints(i) && crate::offset::offsets(crate::bake::item_effects(i)));
    let offset_later = crate::raster::LaterGroups::offsets() || (ctx.item.is_none() && !region && ctx.appearance.is_some_and(on_item));
    // Its copies are then not put together, and the non-zero rule covers them all.
    let copies = region && ctx.item.and(ctx.appearance).is_some_and(|a| crate::geometry_makes_copies(&a.effects));
    let last_offset = fx.iter().rposition(|e| crate::offset::offsets([*e]));
    for (at, e) in fx.iter().copied().enumerate() {
        if part.as_ref().map_or(&cur, |p| &p.path).is_empty() {
            break;
        }
        if open_fills::is_part_effect(&e.id) {
            part = Some(match part {
                Some(p) => Part::kept(&e.id, &p.path, p.at, p.reclosed),
                None if first => row_part(e, &cur, ctx, budget, showing.as_mut().map(|(_, steps)| &mut **steps))?,
                None => Part::of(&e.id, &cur),
            });
            continue;
        }
        if !first {
            b = cur.bounds().unwrap_or(b);
        }
        first = false;
        // Within a limit on 3D geometry ([`vectorcraft_three_d::within_geometry_work`]), a 3D effect
        // is not checked on a shape that takes more work than is left.
        if !spend_geometry_work(effect_work(&e.id, &cur)) {
            break;
        }
        let index = effects.iter().position(|x| std::ptr::eq(x, e));
        let mut p = crate::raster::geometry_params(&ran, index.and_then(|i| ran.get(i)).unwrap_or(e), owner, ctx.seed);
        distort::pin_reference(&e.id, &mut p, ctx.seed, |back| cur.transformed(back).bounds());
        let b = stroked_box(&e.id, &p, &cur, b, ctx, strokes);
        let limit = *limit.get_or_insert_with(|| budget.at_least(Budget::of(path)));
        if work.as_deref().is_some_and(|left| !left.fits(expected(&e.id, &p, &cur, b, ctx.seed, limit))) {
            return None;
        }
        // Whether this effect makes copies that an Offset Path takes. [`outlines_copies`] leaves some of them out.
        let offset_here = last_offset.is_some_and(|offset| at < offset);
        let copied = ((offset_later || offset_here) && e.id == "distort.transform")
            .then(|| distort::transform_map(b, &p, ctx.seed))
            .filter(|(_, copies)| *copies > 0)
            .map(|(m, _)| m);
        let ctx = GeomContext {
            rule: if copies && e.id == "path.offsetPath" { FillRule::NonZero } else { ctx.rule },
            joined: joins_area(fx.iter().skip(at + 1).copied(), ctx.stroke, ctx.rule).or(ctx.joined),
            ..*ctx
        };
        let place = StepAt { list: ctx.item, again, part: false, effect: at };
        let copied = Copied { map: copied.filter(|_| !outlines_copies(&ctx)), rule: ctx.rule };
        let link = Link { e, p: &p, bounds: b, limit, ctx: &ctx.at(effects, e), at: place, copied };
        let next = match &part {
            None => link.apply(&cur, &mut showing)?.map(|next| (next, None)),
            Some(part) => link.apply_part(&cur, part, &mut showing)?.map(|(next, part)| (next, Some(part))),
        };
        // A result past the limit is left out, and took as much work as one that reaches it.
        if work.as_deref_mut().is_some_and(|left| !left.spend(next.as_ref().map_or(limit, |(next, _)| Budget::of(next)))) {
            return None;
        }
        if let Some((next, made)) = next {
            if let Some(c) = carry.as_deref_mut() {
                c.push(Carry::of(&e.id, &p, b, cur.bounds(), next.bounds(), ctx.seed));
            }
            spend_geometry_work(next.anchor_count().saturating_mul(ANCHOR_WORK));
            strokes *= stroke_step(&e.id, &p, b, ctx.seed);
            (cur, part) = (next, made);
        } else if e.id == "distort.transform"
            && !crate::raster::holds_back(e)
            && let Some(i) = index
        {
            // The raster effects before it stay as the art does.
            crate::raster::leave_out(ran.to_mut(), i);
            if let Some(c) = carry.as_deref_mut() {
                c.skip(i);
            }
        }
    }
    Some((cur, part))
}

/// What geometry effect `id` with params `p` is expected to make of `path`, whose reference box is
/// `b`, within `limit`: its anchors and lines, counted without making them. Distort & Transform and
/// Warp effects have the anchors they place counted, and Convert to Shape a rectangle's; the others
/// count as leaving `path` its own number, and can make more. Copies count the lines `path` is drawn
/// with for each; any other result one line between each two anchors, which can be drawn with more.
fn expected(id: &str, p: &Value, path: &PathData, b: Rect, seed: u64, limit: Budget) -> Budget {
    let anchors = if id.starts_with("convertToShape.") {
        4
    } else if id.starts_with("warp.") {
        util::nonlinear_anchors(path, warp::piece(b))
    } else {
        distort::counted_anchors(id, p, path, b, seed, limit.anchors).unwrap_or_else(|| path.anchor_count())
    };
    let lines = if id == "distort.transform" {
        util::line_estimate(path).saturating_mul(distort::transform_map(b, p, seed).1.saturating_add(1))
    } else {
        anchors.saturating_sub(path.subpaths.len())
    };
    Budget { anchors: anchors.min(limit.anchors), lines: lines.min(limit.lines) }
}

/// Convenience wrapper on kurbo paths.
pub fn apply_geometry_bez(effects: &[Effect], path: &BezPath, bounds: Rect, ctx: &GeomContext) -> BezPath {
    apply_geometry_with(effects, &PathData::from_bezpath(path), bounds, ctx).to_bezpath()
}

/// Geometry effect `id` with params `p` on `path`, whose reference box is `b`; `None` when its
/// result would not fit `budget` (the effects that multiply anchors build within its anchors),
/// or a plug-in fails to return geometry when `strict`. An effect left incomplete is reported to the
/// enclosing evaluation that requires whole effects ([`try_whole_effects`]), except a plug-in whose
/// pieces name a swatch or pattern when `ctx` has no document to look it up in. Roughen, Zig Zag and
/// the other effects that space their points to fit the anchors they are given are whole.
pub(crate) fn apply_one(id: &str, p: &Value, path: &PathData, b: Rect, ctx: &GeomContext, budget: Budget, strict: bool) -> Option<PathData> {
    let out = apply_one_unreported(id, p, path, b, ctx, budget, strict);
    if requires_whole_effects() && out.as_ref().is_none_or(|out| makes_fewer_copies(id, p, path, b, ctx, out)) {
        note_incomplete_effect();
    }
    out
}

/// [`apply_one`] that counts its steps of 3D geometry: those of [`effect_work`] before it is applied
/// and the anchors it makes after. `None` as well when the first do not fit the steps left.
pub(crate) fn apply_counted(id: &str, p: &Value, path: &PathData, b: Rect, ctx: &GeomContext, budget: Budget, strict: bool) -> Option<PathData> {
    if !spend_geometry_work(effect_work(id, path)) {
        return None;
    }
    let out = apply_one(id, p, path, b, ctx, budget, strict)?;
    spend_geometry_work(out.anchor_count().saturating_mul(ANCHOR_WORK));
    Some(out)
}

/// Counts one run of a live-effect plug-in that paints its pieces on `path`, before it starts, as
/// steps of 3D geometry. `false` as [`spend_geometry_work`] gives it.
pub(crate) fn spend_painted_run(path: &PathData) -> bool {
    spend_geometry_work(path.anchor_count().saturating_mul(ANCHOR_WORK).saturating_add(PLUGIN_WORK))
}

/// Did the run of live-effect plug-in `plugin` that [`spend_painted_run`] counted give pieces that need a
/// document ([`vectorcraft_plugins::effect::needs_document`])? `false` once the steps of 3D geometry pass
/// those left: the run may have been refused, and asking would start it.
pub(crate) fn painted_run_needs_document(
    plugin: &str,
    params: &Value,
    path: &PathData,
    bounds: Rect,
    rule: FillRule,
    paints: vectorcraft_plugins::effect::Paints,
) -> bool {
    spend_geometry_work(0) && vectorcraft_plugins::effect::needs_document(plugin, params, path, bounds, rule, paints)
}

/// Is `out` a Transform effect's result with fewer copies of `path` than the effect asks for, for
/// another reason than that there is no room for them ([`vectorcraft_doc::live::copies_left_out`])?
fn makes_fewer_copies(id: &str, p: &Value, path: &PathData, b: Rect, ctx: &GeomContext, out: &PathData) -> bool {
    id == "distort.transform"
        && !vectorcraft_doc::live::copies_left_out()
        && out.anchor_count() < path.anchor_count().saturating_mul(distort::transform_map(b, p, ctx.seed).1.saturating_add(1))
}

/// [`apply_one`] that reports only a failed plug-in, whose geometry it keeps without `strict`.
fn apply_one_unreported(id: &str, p: &Value, path: &PathData, b: Rect, ctx: &GeomContext, budget: Budget, strict: bool) -> Option<PathData> {
    let out = if let Some(plugin) = vectorcraft_plugins::effect::plugin_id(id) {
        crate::params::check_returned_effects();
        let paints = Paints { at: ctx.stage, ..ctx.paints() };
        match vectorcraft_plugins::effect::apply(plugin, p, path, b, ctx.rule, paints, ctx.doc) {
            Some(out) => out,
            None if strict => return None,
            None => {
                if requires_whole_effects()
                    && (ctx.doc.is_some() || !vectorcraft_plugins::effect::needs_document(plugin, p, path, b, ctx.rule, paints))
                {
                    note_incomplete_effect();
                }
                path.clone()
            }
        }
    } else {
        apply_unchecked(id, p, path, b, ctx, budget.anchors)
    };
    let cost = Budget::of(&out);
    if budget.fits(cost) {
        return Some(out);
    }
    if cost.lines <= budget.lines || !builds_within(id) {
        return None;
    }
    // Anchors drawn as many lines each (a large Roughen or Zig Zag): once more with as many fewer
    // anchors as there were lines too many, and a tenth to spare, as segments vary in their lines.
    let fewer = (cost.anchors as f64 * 0.9 * (budget.lines as f64 / cost.lines as f64)) as usize;
    let out = apply_unchecked(id, p, path, b, ctx, fewer.min(budget.anchors));
    budget.fits(Budget::of(&out)).then_some(out)
}

#[cfg(test)]
thread_local! {
    /// The subpaths the Offset Path effect has offset on this thread.
    pub(crate) static OFFSET_SUBPATHS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

thread_local! {
    /// Whether the current caller requires complete live stroke outlines, and whether one failed.
    static LIVE_OUTLINE_FAILED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Is this thread evaluating an edit that requires complete live stroke outlines?
/// Shared render caches must allow it to check the source geometry.
pub fn requires_complete_outlines() -> bool {
    LIVE_OUTLINE_FAILED.get().is_some()
}

/// Evaluate live geometry for an edit that requires complete outlines. Report failures from the
/// geometry pass itself, including effects evaluated inside transformed copies.
pub fn try_live_outlines<T>(evaluate: impl FnOnce() -> T) -> Result<T, stroke::TooComplex> {
    match with_outline_state(Some(false), evaluate) {
        (_, Some(true)) => Err(stroke::TooComplex),
        (output, _) => Ok(output),
    }
}

/// Evaluate live geometry as the canvas draws it, inside an evaluation that requires complete
/// outlines too: a stroke too complex to outline completely has the outline it is drawn with, and
/// does not fail the enclosing evaluation ([`try_live_outlines`]).
pub(crate) fn with_drawn_outlines<T>(evaluate: impl FnOnce() -> T) -> T {
    with_outline_state(None, evaluate).0
}

/// `evaluate` with [`LIVE_OUTLINE_FAILED`] at `state`, and what it leaves there. The state before is
/// put back.
fn with_outline_state<T>(state: Option<bool>, evaluate: impl FnOnce() -> T) -> (T, Option<bool>) {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            LIVE_OUTLINE_FAILED.set(self.0);
        }
    }

    let _restore = Restore(LIVE_OUTLINE_FAILED.replace(state));
    let output = evaluate();
    (output, LIVE_OUTLINE_FAILED.get())
}

thread_local! {
    /// Is the art evaluated now art that does not draw ([`HiddenArt`])?
    static HIDDEN_ART: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Until it is dropped, the art evaluated does not draw. When the caller requires complete outlines
/// ([`try_live_outlines`]), an envelope then leaves a stroke too complex to outline completely as it
/// is, and the evaluation does not fail for it ([`Self::bake`]).
pub(crate) struct HiddenArt(bool);

impl HiddenArt {
    pub(crate) fn enter() -> Self {
        Self(HIDDEN_ART.replace(true))
    }

    pub(crate) fn on() -> bool {
        HIDDEN_ART.get()
    }

    /// The art of `bake`, which outlines strokes for an envelope to bend; `None` in hidden art when
    /// the caller requires complete outlines and one of them is not.
    pub(crate) fn bake(bake: impl FnOnce() -> Option<vectorcraft_doc::Node>) -> Option<vectorcraft_doc::Node> {
        if HIDDEN_ART.get() && requires_complete_outlines() { try_live_outlines(bake).ok().flatten() } else { bake() }
    }
}

impl Drop for HiddenArt {
    fn drop(&mut self) {
        HIDDEN_ART.set(self.0);
    }
}

/// Has a live stroke outline failed in the current evaluation that requires complete outlines
/// ([`try_live_outlines`])? `false` outside one.
pub fn live_outlines_failed() -> bool {
    LIVE_OUTLINE_FAILED.get() == Some(true)
}

thread_local! {
    /// How the art being evaluated is placed ([`with_outlines_placed`]).
    static OUTLINES_PLACED: std::cell::Cell<craft_geom::Affine> = const { std::cell::Cell::new(craft_geom::Affine::IDENTITY) };
}

/// Evaluate art that `placed` then places: its stroke outlines are as close to the strokes there as
/// other outlines are, however much `placed` enlarges them.
pub fn with_outlines_placed<T>(placed: craft_geom::Affine, evaluate: impl FnOnce() -> T) -> T {
    struct Restore(craft_geom::Affine);
    impl Drop for Restore {
        fn drop(&mut self) {
            OUTLINES_PLACED.set(self.0);
        }
    }

    let _restore = Restore(OUTLINES_PLACED.replace(OUTLINES_PLACED.get() * placed));
    evaluate()
}

/// How the art being evaluated is placed ([`with_outlines_placed`]).
pub(crate) fn outlines_placed() -> craft_geom::Affine {
    OUTLINES_PLACED.get()
}

/// The filled outline of stroke `st` along `path` as the art being evaluated is placed
/// ([`with_outlines_placed`]), with an error for a stroke too complex to outline completely.
pub fn try_live_outline_region(path: &PathData, rule: FillRule, st: &StrokeLayer) -> Result<PathData, stroke::TooComplex> {
    stroke::try_outline_region_placed(path, rule, st, OUTLINES_PLACED.get())
}

/// Run `attempt`, whose result is dropped when it is `Err`: the stroke outlines that failed in it are then
/// not reported to the enclosing evaluation that requires complete outlines ([`try_live_outlines`]).
pub(crate) fn dropping_failed_outlines<T, E>(attempt: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let before = LIVE_OUTLINE_FAILED.get();
    let out = attempt();
    if out.is_err() {
        LIVE_OUTLINE_FAILED.set(before);
    }
    out
}

/// The filled outline of stroke `st` along `path`. When the caller requires complete outlines
/// ([`try_live_outlines`]), a stroke too complex to outline completely gives an empty path and
/// is reported as a failure of the enclosing evaluation. A stroke whose outline takes more steps than
/// are left for 3D geometry ([`spend_stroke_work`]) gives an empty path too.
pub(crate) fn live_outline_region(path: &PathData, rule: FillRule, st: &StrokeLayer) -> PathData {
    if !spend_stroke_work(path, st) {
        return PathData::default();
    }
    if !requires_complete_outlines() {
        return stroke::outline_region_placed(path, rule, st, OUTLINES_PLACED.get());
    }
    try_live_outline_region(path, rule, st).unwrap_or_else(|_| {
        LIVE_OUTLINE_FAILED.set(Some(true));
        PathData::default()
    })
}

/// [`live_outline_region`] of a stroke that is shown enlarged by `scale` (finite and over 1), in the
/// space of `path`. Outlining fits curves to a fixed tolerance and drops shapes thinner than a fixed
/// width, so the stroke is outlined at the size it is shown at and the region is scaled back. The
/// inner lobes it loses at its own size, where the canvas trims them, are trimmed, and its other
/// lobes stay ([`stroke::EnlargedStroke`]). A stroke too complex to outline completely at the size it
/// is shown at is outlined at its own size. When nothing of it is left there, the result is what
/// [`live_outline_region`] gives at the size it is shown at.
pub(crate) fn live_outline_region_enlarged(path: &PathData, rule: FillRule, st: &StrokeLayer, scale: f64) -> PathData {
    let enlarged = stroke::EnlargedStroke::new(&path.to_bezpath(), st, scale);
    let shown = PathData::from_bezpath(&enlarged.path);
    if !spend_stroke_work(&shown, &enlarged.stroke) {
        return PathData::default();
    }
    let region = enlarged.outlined(|| try_live_outline_region(&shown, rule, &enlarged.stroke)).unwrap_or_else(|_| {
        let own = live_outline_region(path, rule, st).transformed(Affine::scale(scale));
        if own.is_empty() { enlarged.outlined(|| live_outline_region(&shown, rule, &enlarged.stroke)) } else { own }
    });
    region.transformed(Affine::scale(scale.recip()))
}

thread_local! {
    /// Whether the current caller requires whole geometry effects, and whether one was left
    /// incomplete.
    static EFFECT_INCOMPLETE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// How many times an effect was left incomplete on this thread where whole effects are required,
    /// in trials and measurements too ([`noting_incomplete_effects_as_drawn`]).
    static INCOMPLETE_NOTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// [`incomplete_bakes`].
    static INCOMPLETE_BAKES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// [`incomplete_brush_art`].
    static INCOMPLETE_BRUSH_ART: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A geometry effect that could not be applied in full ([`try_whole_effects`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IncompleteEffect;

/// Run `evaluate` with [`EFFECT_INCOMPLETE`] set to `state`, and return what it leaves there. The
/// enclosing evaluation gets its own state back. Where whole effects are required, an evaluation past
/// the steps left for 3D geometry ([`vectorcraft_three_d::within_geometry_work`]) leaves
/// `Some(true)`, wherever in it a stage was refused.
fn with_effect_state<T>(state: Option<bool>, evaluate: impl FnOnce() -> T) -> (T, Option<bool>) {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            EFFECT_INCOMPLETE.set(self.0);
        }
    }

    let _restore = Restore(EFFECT_INCOMPLETE.replace(state));
    let output = evaluate();
    (output, EFFECT_INCOMPLETE.get().map(|incomplete| incomplete || !spend_geometry_work(0)))
}

/// Evaluate live geometry for an edit that replaces the effects with what they make. `Err` when a
/// geometry effect in it could not be applied in full: its result passed the geometry budget, a
/// Transform effect made fewer copies than it asks for, a path was too complex for Offset Path, a
/// live-effect plug-in failed, is missing or is turned off, or an object's linked opacity mask could not take the effect with it. Copies left out
/// because a writer has no room for them ([`vectorcraft_doc::live::copies_left_out`]) don't count.
/// `Err` as well when the steps counted pass those left for 3D geometry
/// ([`vectorcraft_three_d::within_geometry_work`]).
pub fn try_whole_effects<T>(evaluate: impl FnOnce() -> T) -> Result<T, IncompleteEffect> {
    let (output, incomplete) = noting_incomplete_effects(evaluate);
    if incomplete { Err(IncompleteEffect) } else { Ok(output) }
}

/// [`try_whole_effects`], with what `evaluate` gives also when an effect in it was left incomplete, and
/// whether one was.
pub fn noting_incomplete_effects<T>(evaluate: impl FnOnce() -> T) -> (T, bool) {
    let (output, state) = with_effect_state(Some(false), evaluate);
    (output, state == Some(true))
}

pub(crate) fn probe_incomplete_effects(evaluate: impl FnOnce()) -> bool {
    let notes = INCOMPLETE_NOTES.get();
    let ((), incomplete) = noting_incomplete_effects(evaluate);
    INCOMPLETE_NOTES.set(notes);
    incomplete
}

/// What `evaluate` draws outside an evaluation that requires whole effects, and whether an effect in it
/// was left incomplete. [`noting_incomplete_effects`] can leave out effects that follow an incomplete
/// one, which are drawn otherwise, so `evaluate` runs a second time, without that requirement, when an
/// effect in it was incomplete, also in a trial or a measurement ([`measuring_effects`]). The flag
/// comes from the first run. An effect incomplete only in a measurement causes a second run and
/// gives `false`. Each run of `evaluate` must start from the same input. Both runs count toward an
/// enclosing limit on 3D geometry ([`vectorcraft_three_d::within_geometry_work`]), so it is for callers
/// without one, such as a file save. What the first run spent of the other limits around it, and the
/// losses it reported, are taken back before the second.
pub fn noting_incomplete_effects_as_drawn<T>(mut evaluate: impl FnMut() -> T) -> (T, bool) {
    let notes = INCOMPLETE_NOTES.get();
    let (spent, unbaked, inlines) = (crate::bake::Spent::now(), crate::live::files_shown_unbaked(), crate::reshape::inline_counts());
    let copies = crate::bake::CopiesMark::now();
    let (output, incomplete) = noting_incomplete_effects(&mut evaluate);
    if !incomplete && INCOMPLETE_NOTES.get() == notes {
        return (output, false);
    }
    drop(output);
    spent.put_back();
    if let Some(copies) = copies {
        copies.put_back();
    }
    crate::live::set_files_shown_unbaked(unbaked);
    crate::reshape::set_inline_counts(inlines);
    (with_effect_state(None, evaluate).0, incomplete)
}

/// The incomplete-effect state of this thread, as [`crate::carry`] carries it: the scope that requires
/// whole effects, and the counts of [`incomplete_bakes`], [`incomplete_brush_art`] and the notes.
#[derive(Clone, Copy)]
pub(crate) struct IncompleteCounts {
    effect: Option<bool>,
    notes: u64,
    bakes: u64,
    brush_art: u64,
}

/// This thread's [`IncompleteCounts`].
pub(crate) fn incomplete_counts() -> IncompleteCounts {
    IncompleteCounts {
        effect: EFFECT_INCOMPLETE.get(),
        notes: INCOMPLETE_NOTES.get(),
        bakes: INCOMPLETE_BAKES.get(),
        brush_art: INCOMPLETE_BRUSH_ART.get(),
    }
}

/// Puts `counts` on this thread.
pub(crate) fn set_incomplete_counts(counts: IncompleteCounts) {
    EFFECT_INCOMPLETE.set(counts.effect);
    INCOMPLETE_NOTES.set(counts.notes);
    INCOMPLETE_BAKES.set(counts.bakes);
    INCOMPLETE_BRUSH_ART.set(counts.brush_art);
}

/// Warning when an effect in the art baked for a file could not be applied in full
/// ([`incomplete_bakes`], [`incomplete_brush_art`]).
pub const INCOMPLETE_EFFECTS: &str = "some live effects could not be applied in full, because their art is too complex or too large or their \
     plug-in is missing, turned off or failed: where the output holds the art that effects make, it holds what could be applied of them";

/// How many times this thread has baked art for a file so far with an effect in it left incomplete
/// ([`counting_incomplete_bakes`]). An export compares the count before and after it bakes
/// ([`INCOMPLETE_EFFECTS`]).
pub fn incomplete_bakes() -> u64 {
    INCOMPLETE_BAKES.get()
}

pub(crate) fn note_incomplete_bake() {
    INCOMPLETE_BAKES.set(INCOMPLETE_BAKES.get().wrapping_add(1));
}

/// How many times this thread baked a stroke's brush art for a writer with an effect left incomplete
/// ([`crate::BrushArtBaker::bake`]).
pub fn incomplete_brush_art() -> u64 {
    INCOMPLETE_BRUSH_ART.get()
}

/// Count one bake of a stroke's brush art with an incomplete effect.
pub(crate) fn note_incomplete_brush_art() {
    INCOMPLETE_BRUSH_ART.set(INCOMPLETE_BRUSH_ART.get().wrapping_add(1));
}

/// Snapshot both incomplete bake counts for a trial or measurement.
pub(crate) fn incomplete_bake_counts() -> (u64, u64) {
    (incomplete_bakes(), incomplete_brush_art())
}

/// Restore both counts from [`incomplete_bake_counts`].
pub(crate) fn restore_incomplete_bake_counts((bakes, brush_art): (u64, u64)) {
    INCOMPLETE_BAKES.set(bakes);
    INCOMPLETE_BRUSH_ART.set(brush_art);
}

/// What `bake` makes, counted in [`incomplete_bakes`] when an effect in it was left incomplete. `bake`
/// can run twice, as in [`noting_incomplete_effects_as_drawn`], and must start from the same input each
/// time. In an evaluation that requires whole effects ([`try_whole_effects`]) it runs once, and the
/// evaluation learns of the effect instead.
pub fn counting_incomplete_bakes<T>(mut bake: impl FnMut() -> T) -> T {
    if requires_whole_effects() {
        return bake();
    }
    let (baked, incomplete) = noting_incomplete_effects_as_drawn(bake);
    if incomplete {
        note_incomplete_bake();
    }
    baked
}

/// Is this thread evaluating an edit that requires whole geometry effects ([`try_whole_effects`])?
/// Shared render caches must not hand it art drawn with an incomplete one.
pub fn requires_whole_effects() -> bool {
    EFFECT_INCOMPLETE.get().is_some()
}

/// Has a geometry effect been left incomplete in the current evaluation that requires whole effects
/// ([`try_whole_effects`])? `false` outside one.
pub fn whole_effects_failed() -> bool {
    EFFECT_INCOMPLETE.get() == Some(true)
}

/// Report a geometry effect left incomplete as a failure of the enclosing evaluation that requires
/// whole effects ([`try_whole_effects`]); nothing outside one.
pub fn note_incomplete_effect() {
    if requires_whole_effects() {
        INCOMPLETE_NOTES.set(INCOMPLETE_NOTES.get().wrapping_add(1));
        EFFECT_INCOMPLETE.set(Some(true));
    }
}

/// Evaluate geometry whose result may be dropped (a trial or a measurement): whether an effect in it
/// was left incomplete is returned instead of failing the enclosing evaluation. Always `false`
/// outside an evaluation that requires whole effects.
pub(crate) fn trial_effects<T>(evaluate: impl FnOnce() -> T) -> (T, bool) {
    let state = requires_whole_effects().then_some(false);
    let (output, state) = with_effect_state(state, evaluate);
    (output, state == Some(true))
}

/// Measure art whose effects are evaluated only for the measurement, such as its bounds: one left
/// incomplete does not fail the enclosing evaluation that requires whole effects
/// ([`try_whole_effects`]), as art that is measured, hidden art included, need not be drawn. Nor do the
/// meshes made in it count for [`crate::finding_gradient_meshes`].
pub fn measuring_effects<T>(measure: impl FnOnce() -> T) -> T {
    use crate::bake::gradient_meshes;

    let meshes = gradient_meshes::mark();
    let (measured, _) = trial_effects(measure);
    gradient_meshes::drop_since(meshes);
    measured
}

/// Does geometry effect `id` build within the anchors it is given?
fn builds_within(id: &str) -> bool {
    matches!(id, "distort.freeDistort" | "distort.roughen" | "distort.transform" | "distort.twist" | "distort.zigZag") || id.starts_with("warp.")
}

/// [`apply_one`] whose result may pass `max` when the effect doesn't build within it.
fn apply_unchecked(id: &str, p: &Value, path: &PathData, b: Rect, ctx: &GeomContext, max: usize) -> PathData {
    use util::{join, num};
    match id {
        "distort.freeDistort" => distort::free_distort(path, b, p, max),
        "distort.puckerBloat" => distort::pucker_bloat(path, b, num(p, "amount", 0.0)),
        "distort.roughen" => distort::roughen(path, b, p, max),
        "distort.transform" => distort::transform_within(path, b, p, ctx.seed, max, fills_copies_together(ctx)),
        "distort.tweak" => distort::tweak(path, b, p),
        "distort.twist" => distort::twist(path, b, num(p, "angle", 10.0), max),
        "distort.zigZag" => distort::zig_zag(path, b, p, max),
        "path.offsetPath" => {
            let off = num(p, "offset", 10.0).clamp(-1e5, 1e5);
            if off.abs() < 1e-9 || !spend_outline_work(path, off.abs(), 0) {
                return path.clone();
            }
            #[cfg(test)]
            OFFSET_SUBPATHS.with(|n| n.set(n.get() + path.subpaths.len()));
            let miter_limit = num(p, "miterLimit", 4.0).clamp(1.0, 500.0);
            let values = crate::offset::Values { rule: ctx.rule, delta: off, join: join(p, "joins"), miter_limit };
            match crate::offset::offset_filled_kept(path, values) {
                Ok(offset) => offset,
                Err(craft_pathops::PathOpsError::NonFinite) => PathData::default(),
                // A path too complex to offset stays as it is (#4145), and the effect is incomplete.
                Err(_) => {
                    note_incomplete_effect();
                    path.clone()
                }
            }
        }
        // Outline Object returns the geometry unchanged. Type reaches every geometry effect as its
        // glyph outlines (`reshape::reshape`), so type that carries it is drawn as those outlines.
        "path.outlineObject" => path.clone(),
        "path.outlineStroke" => {
            let fallback;
            let base = match ctx.stroke {
                Some(s) => s,
                None => {
                    fallback = StrokeLayer::new(vectorcraft_doc::color::Paint::None, 1.0);
                    &fallback
                }
            };
            let st = match util::number(p, "width") {
                Some(w) => std::borrow::Cow::Owned(StrokeLayer { width: w, ..base.clone() }),
                None => std::borrow::Cow::Borrowed(base),
            };
            if st.width.is_nan() || st.width <= 0.0 {
                return path.clone();
            }
            live_outline_region(path, ctx.rule, &st)
        }
        "convertToShape.rectangle" | "convertToShape.roundedRectangle" | "convertToShape.ellipse" => stylize::convert_to_shape(id, b, p),
        "stylize.roundCorners" => stylize::round_corners(path, num(p, "radius", 10.0)),
        "stylize.scribble" => stylize::scribble(path, b, p),
        _ if id.starts_with(crate::addons::path::PREFIX) => crate::addons::path::apply(id, p, path, max),
        _ => match id.strip_prefix("warp.").and_then(WarpStyle::from_id) {
            Some(style) => warp::warp(path, b, style, p, max),
            // Don't Fill Open Paths draws a path's open and closed subpaths apart.
            None => open_fills::parts(id, path).unwrap_or_else(|| path.clone()),
        },
    }
}
