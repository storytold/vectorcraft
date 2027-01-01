//! The geometry effects before a 3D effect, applied to the shapes its solids are built from together
//! with the gradients and patterns that paint them.

use std::borrow::Cow;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, Homography, PathData, Rect};
use vectorcraft_doc::color::{GradientKind, Paint};
use vectorcraft_doc::live::{EffectCopies, PlacementCharges};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, Node, NodeId, NodeKind};
use vectorcraft_three_d::spend_geometry_work;

use super::{Profile, placing_work, union_bounds};
use crate::distort::{TransformOptions, drop_empty_subpaths, transform_affine, transform_map, within_reach};
use crate::geometry::{
    ANCHOR_WORK, Budget, apply_counted, fixes_fit, measuring_effects, offsets_first, optimize_geometry_effects, stroke_scale, stroked_box,
};
use crate::reshape::is_similarity;
use crate::{Carry, GeomContext, is_geometry};

/// The most shapes a Transform effect with copies leaves apart, each with its own place for its
/// gradients and patterns ([`copies_apart`]). Past it the copies are one shape, as copies in plain
/// colors are, and its gradients are [`Adrift`].
pub(super) const MAX_APART: usize = 64;

/// The fills and strokes of a shape that a 3D effect draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Drawn {
    /// Rotate: every one.
    Every,
    /// Extrude & Bevel and Inflate: the top fill and the strokes ([`super::solid_items`]).
    Solids,
    /// Revolve: the one that paints its surface ([`crate::revolve::surface_item`]).
    Surface,
}

impl Drawn {
    /// Those that 3D effect `id` draws.
    fn by(id: &str) -> Self {
        if super::is_plane(id) {
            Self::Every
        } else if crate::is_revolve(id) {
            Self::Surface
        } else {
            Self::Solids
        }
    }

    fn items(self, s: &Profile) -> Vec<&AppearanceItem> {
        match self {
            Self::Every => s.items.iter().collect(),
            Self::Solids => super::solid_items(s).collect(),
            Self::Surface => crate::revolve::surface_item(&s.items).into_iter().collect(),
        }
    }
}

/// When the copies of a Transform effect may be shapes of their own.
#[derive(Clone, Copy, Debug)]
pub(super) struct Room {
    /// The most shapes one effect makes.
    pub(super) most: usize,
    /// The fills and strokes whose paints matter.
    pub(super) drawn: Drawn,
}

impl Room {
    /// The room before 3D effect `id` on `n`. None when it or a visible effect of `n` is a 3D
    /// (Classic) one: Map Art numbers the surfaces of its solids, and the copies of a shape have one
    /// front and one back.
    pub(super) fn of(n: &Node, id: &str) -> Self {
        let classic = super::is_classic_three_d(id) || n.appearance.effects.iter().any(|e| e.visible && super::is_classic_three_d(&e.id));
        Self { most: if classic { 0 } else { MAX_APART }, drawn: Drawn::by(id) }
    }

    /// The same without room: copies stay one outline.
    pub(super) fn none(self) -> Self {
        Self { most: 0, ..self }
    }
}

/// The kinds of paint on a shape whose place is not known after the geometry effects it went
/// through: a mesh shows them in one color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Adrift {
    /// Every gradient but the freeform ones.
    gradients: bool,
    /// Those whose points have no size to spread by: on copies in one outline, and after an effect on a
    /// shape whose outline is not that of the whole art ([`Profile::whole_outline`]).
    freeform: bool,
    patterns: bool,
}

impl Adrift {
    /// Are the freeform gradients?
    pub(super) fn freeform(self) -> bool {
        self.freeform
    }

    /// Is `paint` one of them?
    pub(crate) fn takes(self, paint: &Paint) -> bool {
        match paint {
            Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform => self.freeform,
            Paint::Gradient(_) => self.gradients,
            Paint::Pattern { .. } => self.patterns,
            _ => false,
        }
    }

    /// Those that the meshes of the piece `n` of a shape in a clipping path show in one color
    /// ([`Self::on`]).
    fn of(n: &Node) -> Self {
        let [gradients, freeform, patterns] = n.extras().mesh_one_color;
        Self { gradients, freeform, patterns }
    }

    /// These and those of `other`.
    fn and(self, other: Self) -> Self {
        Self { gradients: self.gradients || other.gradients, freeform: self.freeform || other.freeform, patterns: self.patterns || other.patterns }
    }

    /// `piece`, a part of a shape in a clipping path, marked to show its paints among these in one
    /// color in its meshes ([`vectorcraft_doc::NodeExtras::mesh_one_color`]).
    pub(super) fn on(self, mut piece: Node) -> Node {
        let Self { gradients, freeform, patterns } = self;
        if gradients || freeform || patterns {
            piece.extras_mut().mesh_one_color = [gradients, freeform, patterns];
        }
        piece
    }
}

/// What a Transform effect does to patterns, and its copies.
#[derive(Clone, Copy)]
struct Move {
    map: Affine,
    /// Does it move patterns (Transform Patterns)?
    patterns: bool,
    /// What it scales the strokes by that a later effect measures: `1.0` with Scale Strokes & Effects off.
    strokes: f64,
    /// None with Transform Objects off.
    copies: usize,
    /// True when `"stackOrder": "above"` stacks copies above the original instead of below.
    copies_above: bool,
}

impl Move {
    /// The move of effect `id` with merged params `p` on art with bounds `b` (`seed` for Random);
    /// `None` for another effect, and for a Transform effect that leaves everything in place.
    fn of(id: &str, p: &serde_json::Value, b: Rect, seed: u64) -> Option<Self> {
        if id != "distort.transform" {
            return None;
        }
        let map = transform_affine(b, p, seed);
        let (_, copies) = transform_map(b, p, seed);
        let options = TransformOptions::of(p);
        let strokes = stroke_scale(map, options);
        (map != Affine::IDENTITY && map.is_finite()).then_some(Self {
            map,
            patterns: options.patterns,
            strokes,
            copies,
            copies_above: options.copies_above,
        })
    }
}

/// The profile of object `n` with outline `path`, filled under `rule` and painted with `items`.
pub(super) fn profile_of(n: &Node, path: PathData, rule: FillRule, items: Vec<AppearanceItem>) -> Profile {
    // The gradients of type's characters are placed on the layout with its outlines.
    let (fit, frame) = match &n.kind {
        NodeKind::Text(t) if items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_))) => {
            (Some(super::mesh_paint::type_box(n, t)), super::mesh_paint::type_frame(n))
        }
        _ => (n.extras().gradient_box, None),
    };
    let is_type = matches!(n.kind, NodeKind::Text(_));
    let whole_outline = match &n.kind {
        // The object's fills and strokes paint the outline of all of its characters, and those of a run
        // paint that run alone.
        NodeKind::Text(t) => {
            let own = n.appearance.items.iter().any(crate::paints);
            !crate::reshape::has_painted_type_frame(n) && (own || t.runs.iter().filter(|r| !r.text.is_empty()).count() < 2)
        }
        _ => n.extras().gradient_box.is_none(),
    };
    let whole = n.extras().gradient_art.clone();
    Profile { one_color: Adrift::of(n), fit, frame, is_type, whole_outline, whole, ..Profile::new(path, rule, items) }
}

/// The letters of the type that `n` stands for, a group that holds them beside the art of the inline graphics of
/// the type ([`super::source`]). `None` for other objects.
pub(super) fn letters_beside_graphics(n: &Node) -> Option<&Node> {
    let children = n.children().filter(|_| super::is_container(n))?;
    let letters = children.iter().find(|c| matches!(c.kind, NodeKind::Text(_)))?;
    children.iter().any(|c| c.extras().inline_art).then_some(&**letters)
}

/// The plane that `n`, type in perspective or the group of its letters and inline graphics, is drawn on for
/// the effects of the groups around it. Type with a 3D effect of its own has the solid of its flat art, and
/// other objects have no plane here.
pub(super) fn plane_of(n: &Node) -> Option<Homography> {
    let n = letters_beside_graphics(n).unwrap_or(n);
    if !matches!(n.kind, NodeKind::Text(_)) || crate::live::makes_solid(n) {
        return None;
    }
    n.projection()
}

/// Draw `shapes`, what the geometry effects of object `n` left of it, on its plane ([`plane_of`]), as the
/// canvas draws it for the effects of the groups around it.
pub(super) fn onto_plane(n: &Node, shapes: &mut [Profile]) {
    let Some(h) = plane_of(n) else { return };
    for s in shapes.iter_mut() {
        // Once a count is refused, so is every later one, and the 3D effect builds nothing.
        let read = s.path.anchor_count();
        if !spend_geometry_work(read.saturating_mul(ANCHOR_WORK)) {
            return;
        }
        // The box of the flat type fits its gradients before they are projected with the outline.
        if s.fits_type() {
            s.pin(s.fit);
        }
        let look = Appearance { items: std::mem::take(&mut s.items), ..Default::default() };
        let mut art = crate::group::shape_node(NodeId(0), std::mem::take(&mut s.path), s.rule, look);
        crate::reshape::project_leaves(&mut art, &h, None);
        s.items = std::mem::take(&mut art.appearance.items);
        if let NodeKind::Path { path, .. } = art.kind {
            s.path = path;
        }
        (s.fit, s.frame, s.reshaped) = (None, None, true);
        s.adrift.freeform |= !s.whole_outline;
        // The projection splits curves, which adds anchors.
        spend_geometry_work(s.path.anchor_count().saturating_sub(read).saturating_mul(ANCHOR_WORK));
    }
}

/// The shapes Revolve on object `n` itself builds from its outline `path`, filled under `rule` and
/// painted with `items`, after the geometry effects of `before`: one, or one for each copy of a
/// Transform effect that gives each its own paint ([`reshape`]).
pub(crate) fn object_shapes(n: &Node, path: PathData, rule: FillRule, items: Vec<AppearanceItem>, before: &[Effect]) -> Vec<Profile> {
    let mut shapes = vec![profile_of(n, path, rule, items)];
    reshape(before, &mut shapes, &GeomContext::of(n), Room::of(n, crate::REVOLVE));
    pin_frames(&mut shapes);
    shapes
}

/// [`object_shapes`] for 3D effect `fx`, its id and parameters, whether or not `n` carries it. The
/// copies of a Transform effect stay one outline when their solids would pass an object's limits
/// ([`past_limits`]).
pub(crate) fn solid_shapes(
    n: &Node,
    (path, rule): (PathData, FillRule),
    items: Vec<AppearanceItem>,
    before: &[Effect],
    fx: (&str, &serde_json::Value),
) -> Vec<Profile> {
    let whole = profile_of(n, path, rule, items);
    let build = |room| {
        let mut shapes = vec![whole.clone()];
        reshape(before, &mut shapes, &GeomContext::of(n), room);
        pin_frames(&mut shapes);
        shapes
    };
    apart_or_whole(Room::of(n, fx.0), build, |shapes| shapes.len() > 1 && past_limits(fx, shapes))
}

/// What `build` makes with `room` for copies as shapes of their own or, when that is `past` a limit,
/// with the copies as one outline. The shapes that are not kept take nothing from a limit on the
/// objects of the result ([`PlacementCharges`]).
pub(super) fn apart_or_whole<T>(room: Room, build: impl Fn(Room) -> T, past: impl FnOnce(&T) -> bool) -> T {
    let charges = PlacementCharges::now();
    let apart = build(room);
    if !past(&apart) {
        return apart;
    }
    charges.take_back();
    build(room.none())
}

/// The shapes 3D effect `fx`, its id and parameters, builds from the members of group or layer `n`,
/// after the geometry effects `before` it, each about the bounds of all of them. As in
/// [`solid_shapes`], copies stay one outline where the limits ask for it.
pub(crate) fn solid_members(n: &Node, label: &str, before: &[Effect], fx: (&str, &serde_json::Value)) -> Result<Vec<Profile>, String> {
    let build = |room| -> Result<Vec<Profile>, String> {
        let mut shapes = super::members_apart(n, label, room)?;
        reshape(before, &mut shapes, &GeomContext::of(n), room);
        pin_frames(&mut shapes);
        Ok(shapes)
    };
    apart_or_whole(Room::of(n, fx.0), build, |made| made.as_ref().is_ok_and(|shapes| shapes.iter().any(|s| s.share > 1) && past_limits(fx, shapes)))
}

/// Do the solids that Extrude & Bevel or Inflate `fx`, its id and parameters, builds from `shapes`
/// fail to build or pass an object's faces together? Overlapping copies have more faces apart than
/// as one outline, and so have twisted ones, whose cuts are fitted to each solid. Rotate's planes
/// are not counted, and Revolve sweeps each contour of an outline on its own.
pub(super) fn past_limits((id, p): (&str, &serde_json::Value), shapes: &[Profile]) -> bool {
    let solids = Drawn::by(id) == Drawn::Solids;
    let Some(b) = union_bounds(shapes).filter(|_| solids) else { return false };
    let p = crate::merged_params(id, p);
    let (parts, bounds) = super::beveled_parts(id, &p, shapes, b);
    super::built_solids(id, &p, &parts, bounds, super::object_face_limit()).any(|solid| solid.is_err())
}

/// An object with 3D effects on its fills and strokes, after its own geometry effects.
pub(crate) struct Own<'a> {
    /// Its outline and the fills and strokes that paint it, in their order.
    pub(crate) shape: Profile,
    /// The context of the effects on its fills and strokes ([`GeomContext::after`]).
    pub(crate) ctx: GeomContext<'a>,
    /// Its effects, with the Transform effects that did not run hidden ([`Carry::hide_skipped`]).
    pub(crate) ran: Vec<Effect>,
}

/// Object `n` with outline `path`, filled under `rule` and painted with `items`, after its own
/// geometry effects. The copies of a Transform effect are one outline.
pub(crate) fn own_shape(n: &Node, path: PathData, rule: FillRule, items: Vec<AppearanceItem>) -> Option<Own<'_>> {
    let ctx = GeomContext::of(n);
    let mut shapes = vec![profile_of(n, path, rule, items)];
    let left_out = reshape(&n.appearance.effects, &mut shapes, &ctx, Room { most: 0, drawn: Drawn::Every });
    let mut ran = n.appearance.effects.clone();
    left_out.hide_skipped(&mut ran);
    Some(Own { shape: shapes.pop()?, ctx: ctx.after(&left_out), ran })
}

impl Own<'_> {
    /// The shape painted with `item`, one of [`Self::shape`]'s fills and strokes, after the geometry
    /// effects of `before`. `source` is the item of the object that `item` copies. The copies of a
    /// Transform effect are one outline.
    pub(crate) fn item(&self, item: &AppearanceItem, source: &AppearanceItem, before: &[Effect]) -> Option<Profile> {
        let mut shapes = vec![self.painted(item)];
        let ctx = self.ctx.item(source);
        let room = Room { most: 0, drawn: Drawn::Every };
        if !crate::geometry::paints_part(source) {
            reshape(before, &mut shapes, &ctx, room);
            pin_frames(&mut shapes);
            return shapes.pop();
        }
        // A fill that paints only some subpaths of the shape is where it is when it paints them all, and
        // so are its gradients: its later effects reshape the whole shape too.
        let mut later = before.to_vec();
        if let Some(part) = later.first_mut() {
            part.visible = false;
        }
        reshape(&later, &mut shapes, &ctx, room);
        pin_frames(&mut shapes);
        let whole = &self.shape.path;
        let path = crate::apply_geometry_with(before, whole, whole.bounds().unwrap_or_default(), &ctx);
        shapes.pop().map(|shape| Profile { path, ..shape })
    }

    /// `item`, one of [`Self::shape`]'s fills and strokes without a 3D effect, as it paints the outline
    /// beside the solids of the others. The outline does not give the box that a gradient on type fits
    /// ([`Profile::fit`]), so one without a place is placed on it, as on type without a 3D effect.
    pub(crate) fn flat_item(&self, item: &AppearanceItem) -> AppearanceItem {
        let mut ap = Appearance { items: vec![item.clone()], ..Default::default() };
        if let Some(fit) = self.shape.fit.filter(|_| self.shape.fits_type()) {
            ap.pin_gradients(fit);
        }
        ap.items.pop().unwrap_or_else(|| item.clone())
    }

    /// The shape painted with `item` alone.
    fn painted(&self, item: &AppearanceItem) -> Profile {
        Profile {
            adrift: self.shape.adrift,
            one_color: self.shape.one_color,
            fit: self.shape.fit,
            frame: self.shape.frame.clone(),
            reshaped: self.shape.reshaped,
            moved: self.shape.moved,
            is_type: self.shape.is_type,
            whole_outline: self.shape.whole_outline,
            whole: self.shape.whole.clone(),
            stroke_scale: self.shape.stroke_scale,
            ..Profile::new(self.shape.path.clone(), self.shape.rule, vec![item.clone()])
        }
    }
}

/// Apply the visible geometry effects of `fx` to `shapes`, in order, each about the bounds of all of
/// them, and move the gradients and patterns that paint them as the same effects move them on flat
/// art:
///
/// * A gradient follows Transform, Free Distort and the Warp effects ([`Carry`]), and on type every
///   effect that reshapes the outlines ([`Carry::of_type`]). The points of a freeform one spread by the
///   box of the outline that the effects leave ([`Profile::spread_box`]). It is [`Adrift`] where the
///   outline does not give the box of the art that flat art spreads its points by
///   ([`Profile::whole_outline`]). Any other gradient fitted to the type path that
///   gives the paint fits that path as the effects leave it ([`Profile::frame`]). A gradient that
///   follows an outline (a contour gradient, or one along or across a stroke) follows the outline the
///   effects leave, and on a piece that a clipping path cut the whole art it was cut from, which only
///   a Transform that moves, turns or scales evenly moves ([`Profile::move_whole`]).
/// * A pattern follows Transform with Transform Patterns on.
/// * Each copy a Transform effect makes becomes a shape of its own when gradients or patterns that
///   the 3D effect draws move with it, up to `room` shapes in all ([`copies_apart`]). Otherwise the
///   copies of a shape are one outline, and the paints that differ from copy to copy are [`Adrift`].
///
/// Gradients fitted to a type path that an effect removes stay on its last box. The effects of a group
/// run on the shapes of its members in a second call, so [`pin_frames`] places the gradients that are
/// still fitted to a type path after the last one.
///
/// The effects of type measure its letters without its inline graphics ([`measured`]).
///
/// Returns the Transform effects that were left out, their results past the budget
/// ([`Carry::skipped`]).
pub(super) fn reshape(fx: &[Effect], shapes: &mut Vec<Profile>, ctx: &GeomContext, room: Room) -> Carry {
    let mut left_out = Carry::default();
    let visible: Vec<&Effect> = fx.iter().filter(|e| e.visible && is_geometry(&e.id)).collect();
    if visible.is_empty() {
        return left_out;
    }
    let Some(mut b) = measured_bounds(shapes, Affine::IDENTITY) else { return left_out };
    shapes.iter_mut().for_each(|s| s.reshaped = true);
    let order = optimize_geometry_effects(&visible, offsets_first(ctx));
    // What the object's own Transform effects do to the raster effects of the fill or stroke.
    let owner = ctx.item.and(ctx.appearance).and_then(|a| ctx.ran.or_else(|| crate::raster::contents_step(&a.effects, ctx.seed)));
    let mut ran = Cow::Borrowed(fx);
    for e in order {
        b = measured_bounds(shapes, Affine::IDENTITY).unwrap_or(b);
        let index = fx.iter().position(|x| std::ptr::eq(x, e));
        let mut p = crate::raster::geometry_params(&ran, index.and_then(|i| ran.get(i)).unwrap_or(e), owner, ctx.seed);
        crate::distort::pin_reference(&e.id, &mut p, ctx.seed, |back| measured_bounds(shapes, back));
        let stroked = |s: &Profile| s.stroke_scale.map(|scale| stroked_box(&e.id, &p, &s.path, b, ctx, scale));
        let b = measured(shapes).filter_map(stroked).fold(b, |out, painted| out.union(painted));
        let step = Move::of(&e.id, &p, b, ctx.seed);
        if let Some(apart) = step.and_then(|step| copies_apart(shapes, step, room)) {
            *shapes = apart;
            continue;
        }
        // Copies in one outline, those that a Transform effect leaves in place on each other too.
        let copies = e.id == "distort.transform" && transform_map(b, &p, ctx.seed).1 > 0;
        let mut skipped = false;
        for s in shapes.iter_mut().filter(|s| !s.path.is_empty()) {
            let limit = Budget::EFFECTS.shared_by(s.share).at_least(Budget::of(&s.path));
            let Some(next) = apply_counted(&e.id, &p, &s.path, b, &ctx.at(fx, e), limit, false) else {
                skipped = true;
                continue;
            };
            s.adrift.freeform |= s.fit.is_some() && !s.whole_outline;
            if let Some(frame) = s.frame.take() {
                // The gradients with a place follow the box of the whole type. Those fitted to the type
                // path fit it again as the effect leaves it, unless the effect gives them a place.
                let from = if e.id == "distort.transform" { frame.bounds() } else { s.path.bounds() };
                let carry = s.carry_of(&e.id, &p, b, from, next.bounds(), ctx.seed);
                s.moved |= !carry.is_empty() && Carry::follows(&e.id, &p, b, ctx.seed);
                let mut fitted = false;
                s.paints(|ap| {
                    carry.apply(ap);
                    fitted = ap.has_unplaced_gradient();
                });
                // A live-effect plug-in runs once, on the outline.
                let after = if !fitted || vectorcraft_plugins::effect::plugin_id(&e.id).is_some() {
                    None
                } else if copies {
                    // Copies in one outline leave the gradients without a place ([`Profile::follow`]),
                    // or on the frame when every copy lies on it.
                    Some(frame)
                } else {
                    let limit = Budget::EFFECTS.shared_by(s.share).at_least(Budget::of(&frame));
                    measuring_effects(|| apply_counted(&e.id, &p, &frame, b, &ctx.at(fx, e), limit, false)).or(Some(frame))
                };
                let last = s.fit;
                s.fit_frame(after);
                if fitted && s.frame.is_none() {
                    // Keep the last box so a later effect can move the gradients from there.
                    s.fit = last;
                    if s.moved {
                        s.pin(last);
                    }
                }
            } else {
                let carry = s.carry_of(&e.id, &p, b, s.path.bounds(), next.bounds(), ctx.seed);
                s.carry(&carry);
            }
            if let Some(step) = step {
                s.follow(step);
            }
            if next != s.path {
                s.move_whole(step.filter(|step| step.copies == 0).map(|step| step.map));
            }
            s.path = next;
            // Copies in one outline are measured with the strokes of the original.
            let scaled = step.filter(|step| step.copies == 0).map_or(1.0, |step| step.strokes);
            s.stroke_scale = s.stroke_scale.map(|scale| scale * scaled);
        }
        if skipped
            && e.id == "distort.transform"
            && !crate::raster::holds_back(e)
            && let Some(i) = index
        {
            // The raster effects before it stay as the art does.
            crate::raster::leave_out(ran.to_mut(), i);
            left_out.skip(i);
        }
    }
    left_out
}

/// Those of `shapes` that the effects of their object measure: all of them, and of type with inline graphics
/// its letters, when it has any ([`Profile::beside`]).
fn measured(shapes: &[Profile]) -> impl Iterator<Item = &Profile> {
    let letters = shapes.iter().any(|s| !s.beside && s.path.bounds().is_some());
    shapes.iter().filter(move |s| !(letters && s.beside))
}

/// The box of the [`measured`] of `shapes` moved by `map`. `None` for shapes without bounds.
fn measured_bounds(shapes: &[Profile], map: Affine) -> Option<Rect> {
    let bounds = |s: &Profile| if map == Affine::IDENTITY { s.path.bounds() } else { s.path.transformed(map).bounds() };
    measured(shapes).filter_map(bounds).reduce(|a, c| a.union(c))
}

/// Place the gradients without a place of type that geometry effects reshaped on the box they fit
/// ([`Profile::fit`]), after the last call of [`reshape`]: the faces of a solid then take them where its
/// mesh has them. Those of copies in one outline fit each face, unless an effect moved the type
/// before.
pub(super) fn pin_frames(shapes: &mut [Profile]) {
    for s in shapes.iter_mut().filter(|s| s.reshaped && s.fits_type()) {
        s.pin(s.fit);
    }
}

impl Profile {
    /// Do its gradients without a place fit the box of type ([`Self::fit`])? Not those of copies in one
    /// outline, unless an effect moved the type before.
    fn fits_type(&self) -> bool {
        (self.frame.is_some() || self.is_type) && (self.moved || !self.adrift.gradients)
    }

    /// The paints that its meshes show in one color: those the geometry effects left [`Adrift`], and
    /// those that had no place already when a clipping path cut the shape ([`Self::one_color`]).
    pub(crate) fn in_one_color(&self) -> Adrift {
        self.adrift.and(self.one_color)
    }

    /// How its placed gradients follow effect `id` with merged params `p`, about box `b`, that takes its
    /// outline from box `from` to box `to` ([`Carry::of`], and [`Carry::of_type`] for type that is not
    /// several copies in one outline).
    fn carry_of(&self, id: &str, p: &serde_json::Value, b: Rect, from: Option<Rect>, to: Option<Rect>, seed: u64) -> Carry {
        if self.is_type && !self.adrift.gradients { Carry::of_type(id, p, b, from, to, seed) } else { Carry::of(id, p, b, from, to, seed) }
    }

    /// Move its gradients along `carry`.
    fn carry(&mut self, carry: &Carry) {
        if carry.is_empty() {
            return;
        }
        self.adrift.freeform |= !self.whole_outline;
        let fit = self.fit.take();
        self.paints(|ap| {
            if let Some(fit) = fit {
                ap.pin_gradients(fit);
            }
            carry.apply(ap);
        });
    }

    /// Move its patterns as `step`, whose copies are part of its outline, does.
    fn follow(&mut self, step: Move) {
        if step.copies > 0 {
            self.adrift.gradients = true;
            self.adrift.freeform = true;
            self.adrift.patterns |= step.patterns;
        } else if step.patterns {
            vectorcraft_doc::pattern::move_pattern_tiles(self.items.iter_mut(), step.map);
        }
    }

    /// Move the whole art that its gradient follows ([`Self::whole`]) along `map`, by which an effect
    /// moved its outline. Without a map, or with one that flips or stretches, nothing gives the art as
    /// the effect would leave it: its gradients have no place then. Nor have they when moving it takes
    /// more steps than are left for 3D geometry ([`placing_work`]).
    fn move_whole(&mut self, map: Option<Affine>) {
        let Some(whole) = &mut self.whole else { return };
        if let Some(map) = map.filter(|m| is_similarity(*m) && m.determinant() > 0.0)
            && spend_geometry_work(placing_work(whole))
        {
            Arc::make_mut(whole).transform(map, true);
        } else {
            self.whole = None;
            self.one_color.gradients = true;
        }
    }

    /// Place its gradients without a place on box `fit`, if any.
    fn pin(&mut self, fit: Option<Rect>) {
        if let Some(fit) = fit {
            self.paints(|ap| ap.pin_gradients(fit));
        }
    }

    /// Its gradients without a place fit the type path `frame` ([`Self::frame`]), or its outline when
    /// there is none or the effects left nothing of it.
    fn fit_frame(&mut self, frame: Option<PathData>) {
        self.fit = frame.as_ref().and_then(PathData::bounds);
        self.frame = frame.filter(|_| self.fit.is_some());
    }

    /// It with its gradients placed on the box they fit ([`Self::fit`]), where those of its copies are.
    /// Gradients that fit a type path stay fitted through later reshapes ([`pin_frames`]).
    fn settled(&self) -> Self {
        let mut s = self.clone();
        if let Some(fit) = s.fit {
            s.adrift.freeform |= !s.whole_outline;
            if s.frame.is_none() {
                s.paints(|ap| ap.pin_gradients(fit));
            }
        }
        s
    }

    /// The copy of it that `map` places, with its gradients, and with `patterns` its patterns. `path` is
    /// the outline of the copy.
    fn copied(&self, path: PathData, map: Affine, patterns: bool) -> Self {
        let mut copy = self.clone();
        let frame = copy.frame.take().filter(|_| !fixes_fit(map));
        let fit = copy.fit.take().filter(|_| frame.is_none()).or_else(|| self.path.bounds().filter(|_| fixes_fit(map)));
        if let Some(frame) = frame {
            copy.fit_frame(Some(frame.transformed(map)));
        }
        copy.adrift.freeform |= !copy.whole_outline;
        copy.paints(|ap| {
            if let Some(fit) = fit {
                ap.pin_gradients(fit);
            }
            ap.transform_gradients(map);
        });
        if patterns {
            vectorcraft_doc::pattern::move_pattern_tiles(copy.items.iter_mut(), map);
        }
        copy.move_whole(Some(map));
        copy.path = path;
        copy
    }

    /// Run `f` on its fills and strokes as an appearance.
    fn paints(&mut self, f: impl FnOnce(&mut Appearance)) {
        let mut ap = Appearance { items: std::mem::take(&mut self.items), ..Default::default() };
        f(&mut ap);
        self.items = ap.items;
    }

    /// Does one of its paints that the 3D effect draws and a mesh shows as a picture move with each
    /// copy of a Transform effect, `patterns` for Transform Patterns? A freeform gradient does not,
    /// also as the contour gradient over no distance that [`super::mesh_paint::settled`] makes of it.
    fn differs_by_copy(&self, patterns: bool, drawn: Drawn) -> bool {
        drawn.items(self).into_iter().any(|item| match item.paint() {
            Paint::Gradient(g) => {
                !self.adrift.gradients
                    && !g.gradient.stops.is_empty()
                    && g.gradient.kind != GradientKind::Freeform
                    && g.contour().is_none_or(|c| c.distance != 0.0)
            }
            Paint::Pattern { .. } => patterns && !self.adrift.patterns,
            _ => false,
        })
    }
}

/// `shapes` and the copies of them that Transform effect `step` makes as shapes of their own, the
/// last copy lowest and all without empty subpaths ([`drop_empty_subpaths`]), as flat art draws them.
/// Without room for the anchors of the copies ([`vectorcraft_doc::live::with_copy_room`]), `shapes`
/// alone, which keep the places of their gradients and patterns. `None` when no paint differs from copy
/// to copy, when a copy would be too far off to draw ([`within_reach`]), and when the shapes would pass
/// `room` or, with the type paths their gradients fit ([`Profile::frame`]), the budget of geometry
/// effects together, or their anchors take more steps than are left for 3D geometry
/// ([`spend_geometry_work`]). The copies made before that still count toward
/// what all effects may make: when little of that is left, the shapes copied on their own can be
/// refused copies, and the evaluation then tells that it left some out.
fn copies_apart(shapes: &[Profile], step: Move, room: Room) -> Option<Vec<Profile>> {
    if step.copies == 0 || room.most == 0 || !shapes.iter().any(|s| s.differs_by_copy(step.patterns, room.drawn)) {
        return None;
    }
    let times = step.copies.saturating_add(1);
    let count = times.saturating_mul(shapes.len());
    if count > room.most {
        return None;
    }
    let alone = || -> Vec<Profile> {
        let one = |s: &Profile| {
            let mut one = s.settled();
            drop_empty_subpaths(&mut one.path);
            one
        };
        shapes.iter().map(one).collect()
    };
    if vectorcraft_doc::live::copies_left_out() {
        return Some(alone());
    }
    let held = shapes.iter().map(|s| s.path.anchor_count()).fold(0usize, usize::saturating_add);
    let mut refused = false;
    let apart = vectorcraft_doc::live::dropping_unused_copies(|| {
        let mut made = Budget { anchors: 0, lines: 0 };
        let mut taken = EffectCopies::default();
        let mut layers = vec![];
        let mut map = Affine::IDENTITY;
        let mut strokes = 1.0;
        for k in 0..times {
            // The outlines come first: they tell whether the copies can be drawn, and only copies that
            // there is room for are made with their paints.
            let mut paths = Vec::with_capacity(shapes.len());
            for s in shapes {
                // The type path that its gradients fit is copied with it.
                let anchors = s.path.anchor_count().saturating_add(s.frame.as_ref().map_or(0, PathData::anchor_count));
                if !spend_geometry_work(anchors.saturating_mul(ANCHOR_WORK)) {
                    return None;
                }
                let mut path = if k == 0 { s.path.clone() } else { s.path.transformed(map) };
                #[cfg(test)]
                crate::distort::COPIES_MADE.with(|n| n.set(n.get() + usize::from(k > 0)));
                drop_empty_subpaths(&mut path);
                made = made.plus(Budget::of(&path));
                if !Budget::EFFECTS.fits(made) || k > 0 && path.bounds().is_some_and(|b| !within_reach(b)) {
                    return None;
                }
                paths.push(path);
            }
            if k > 0 && !taken.take(held) {
                refused = true;
                return None;
            }
            let mut layer = Vec::with_capacity(shapes.len());
            for (s, path) in shapes.iter().zip(paths) {
                let mut copy = if k == 0 { Profile { path, ..s.settled() } } else { s.copied(path, map, step.patterns) };
                if let Some(frame) = &copy.frame {
                    made = made.plus(Budget::of(frame));
                    if !Budget::EFFECTS.fits(made) {
                        return None;
                    }
                }
                copy.share = s.share.saturating_mul(times);
                copy.moved = true;
                copy.is_copy |= k > 0;
                copy.stroke_scale = s.stroke_scale.map(|scale| scale * strokes);
                layer.push(copy);
            }
            layers.push(layer);
            map = step.map * map;
            strokes *= step.strokes;
        }
        // Only when every copy passed: copies that end up in one outline take nothing from the limit.
        if !vectorcraft_doc::live::reserve_placement_work(|| count) {
            return None;
        }
        if !step.copies_above {
            layers.reverse();
        }
        Some(layers.into_iter().flatten().collect())
    });
    if refused {
        if !copies_can_be_drawn(shapes, step) {
            return None;
        }
        // The copies that did fit gave their room back. Asking for all of them again, which there is no
        // room for, notes that they are left out.
        EffectCopies::default().take(held.saturating_mul(step.copies));
        return Some(alone());
    }
    apart
}

/// Checks whether the originals and their copies fit the geometry budget and the copies stay within reach.
/// Uses transformed boxes and a line-count upper bound when they suffice, then checks the outlines individually.
/// Makes and drops the outlines one at a time, holding at most `Budget::EFFECTS.anchors` anchors in total.
/// An evaluation reaches this check with refused copies at most once. `copies_left_out` stops further
/// copies unless this check returns false, in which case the shapes are copied on their own.
fn copies_can_be_drawn(shapes: &[Profile], step: Move) -> bool {
    let paths = shapes.iter().map(|s| Budget::of(&s.path)).fold(Budget { anchors: 0, lines: 0 }, Budget::plus);
    // The type paths that their gradients fit count too, with each copy that keeps one.
    let first = shapes.iter().filter_map(|s| s.frame.as_ref()).map(Budget::of).fold(paths, Budget::plus);
    if !Budget::EFFECTS.fits(first) || paths.anchors.saturating_mul(step.copies.saturating_add(1)) > Budget::EFFECTS.anchors {
        return false;
    }
    let maps = || std::iter::successors(Some(step.map), |map| Some(step.map * *map)).take(step.copies);
    let bounds: Vec<_> = shapes.iter().filter_map(|s| s.path.bounds()).collect();
    let mut made = first;
    if maps().all(|map| {
        let [a, b, c, d, _, _] = map.as_coeffs();
        // The Frobenius norm bounds the stretch of each second difference. The line estimate
        // takes its square root and rounds up for each curve.
        let stretch = (a.hypot(b).hypot(c.hypot(d)).sqrt().ceil() as usize).max(1);
        made = made.plus(Budget { anchors: first.anchors, lines: first.lines.saturating_mul(stretch) });
        Budget::EFFECTS.fits(made) && bounds.iter().all(|&b| within_reach(map.transform_rect_bbox(b)))
    }) {
        return true;
    }

    let mut made = first;
    maps().all(|map| {
        shapes.iter().all(|s| {
            let mut path = s.path.transformed(map);
            drop_empty_subpaths(&mut path);
            made = made.plus(Budget::of(&path));
            if let Some(frame) = s.frame.as_ref().filter(|_| !fixes_fit(map)) {
                made = made.plus(Budget::of(&frame.transformed(map)));
            }
            Budget::EFFECTS.fits(made) && path.bounds().is_none_or(within_reach)
        })
    })
}
