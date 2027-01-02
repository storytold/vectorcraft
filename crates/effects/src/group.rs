//! The appearance of groups and layers.
//!
//! **Effect → Pathfinder**: live Pathfinder operations on a group (or layer). The group's direct
//! children are the Pathfinder stack (back → front). In the shape modes (Add, Subtract, Intersect,
//! Exclude, Minus Back) a child group acts as one shape — the union of its leaves, styled like its
//! top leaf — as in the Pathfinder panel. The geometry effects that all of a member's fills and
//! strokes share reshape it first, and a nested group with a Pathfinder effect takes part as the
//! shapes that effect leaves, or as its members when they are too complex for it. The fills and
//! strokes of a nested group or layer take part on the shapes that they paint on the canvas, below
//! or above the members as its contents slot says, and its opacity and blend mode are on
//! each shape it takes part as. The shape modes take the members of a nested clip group
//! whole, with its clipping path below them; the other operations take what the clipping path shows of
//! them. The result replaces the children at render time; each
//! result keeps the appearance of the object whose paint it takes. Trap ([`crate::trap`]) keeps the
//! children and adds its traps above them. Trim, Merge and Crop remove any strokes, and Merge then
//! joins the shapes that look the same.
//!
//! **Compound shapes** ([`compound_shape_area`]): a compound shape draws as the one area its
//! members' shape modes make, painted by its own appearance as a group's own fills and strokes
//! paint its members.
//!
//! **Container appearance** ([`evaluate_container`]): a group's or layer's own fills and strokes
//! paint every member's geometry, below or above the members as its contents slot says
//! ([`Appearance::contents_at`]); its geometry effects reshape the members as one piece; its raster
//! effects (one combined shadow) apply to the composite and stay for the renderer and exporters.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Rect};
use craft_pathops::{self as po, PathfinderOp};
use serde_json::Value;
use vectorcraft_doc::color::{BlendMode, Color, Paint};
use vectorcraft_doc::intertwine::{MarkRaised, tier_areas, without_raised_copies};
use vectorcraft_doc::live::{PlacementCharges, RepeaterCharges, generation_left, generation_refusals, restore_generation, without_second_charge};
use vectorcraft_doc::open_fills::{self, CLOSED_PARTS};
use vectorcraft_doc::overprint::{DiscardWhite, is_white};
use vectorcraft_doc::path_outline;
use vectorcraft_doc::stroke_geometry::stretched::HAIRLINE;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, Node, NodeId, NodeKind, ShapeMode, StrokeLayer, TextObject, WovenPart};
use vectorcraft_three_d::{spend_geometry_work, spend_union_work};

use crate::member_images::without_places;
use crate::open_operands::close_filled;
use crate::placement::{ShownGradients, piece_look};
use crate::reshape::{ArtOf, MarkedCharacterStrokes, MeasuredArt, SymbolNodes};
use crate::touching::{TooManyEdges, close_gaps, close_shape_gaps, joining_precision, may_leave_gaps};

mod clipped;
mod three_d;
pub(crate) use three_d::{
    art_members, draw_placed_three_d, drawn_mask_follows, draws_as_member, ends_paths_only, keeping_three_d_members, limiting_dropped_work,
    mask_shows_faces, measured_bounds, measuring_beside_members, source_member, stays, take_measured_art, taken_from_around,
    with_three_d_members_drawn,
};
pub use three_d::{
    counting_three_d_members, draw_three_d_on_page, drawing_three_d_members, draws_member_solids, evaluate_container_unprojected,
    has_paths_only_effects_around, holds_or_clips_members, keeps_members_three_d, measuring_three_d_members, only_holds_members,
    reshapes_three_d_members,
};

/// Effect ids of the Pathfinder submenu with their operation, in Illustrator's menu order.
pub const PATHFINDER_EFFECTS: [(&str, &str, PathfinderOp); 12] = [
    ("pathfinder.add", "Add", PathfinderOp::Unite),
    ("pathfinder.intersect", "Intersect", PathfinderOp::Intersect),
    ("pathfinder.exclude", "Exclude", PathfinderOp::Exclude),
    ("pathfinder.subtract", "Subtract", PathfinderOp::MinusFront),
    ("pathfinder.minusBack", "Minus Back", PathfinderOp::MinusBack),
    ("pathfinder.divide", "Divide", PathfinderOp::Divide),
    ("pathfinder.trim", "Trim", PathfinderOp::Trim),
    ("pathfinder.merge", "Merge", PathfinderOp::Merge),
    ("pathfinder.crop", "Crop", PathfinderOp::Crop),
    ("pathfinder.outline", "Outline", PathfinderOp::Outline),
    ("pathfinder.hardMix", "Hard Mix", PathfinderOp::HardMix),
    ("pathfinder.softMix", "Soft Mix", PathfinderOp::SoftMix),
];

/// Is `id` an Effect → Pathfinder effect?
pub fn is_pathfinder(id: &str) -> bool {
    id.starts_with("pathfinder.")
}

fn op_of(id: &str) -> Option<PathfinderOp> {
    PATHFINDER_EFFECTS.iter().find(|e| e.0 == id).map(|e| e.2)
}

/// Does effect `id` keep Pathfinder Options of its own ([`PathfinderEffectOptions`]): one of
/// [`PATHFINDER_EFFECTS`] (Trap has options of its own)?
pub fn takes_pathfinder_options(id: &str) -> bool {
    op_of(id).is_some()
}

/// The parameter of a Pathfinder effect that applies it after the group's fills and strokes
/// ([`applies_after_paint`]).
pub const PATHFINDER_AFTER_PAINT: &str = "afterPaint";

/// Does an effect `id` with [`PATHFINDER_AFTER_PAINT`] draw something else than without it? The other
/// operations draw the same either way.
pub fn after_paint_matters(id: &str) -> bool {
    use PathfinderOp::{Crop, Exclude, Intersect, MinusBack, MinusFront, Unite};
    matches!(op_of(id), Some(Unite | Intersect | Exclude | MinusFront | MinusBack | Crop))
}

/// Does Pathfinder effect `e` apply after the group's fills and strokes, where unpainted copies of the
/// members lie in front of them? The object that gives Add, Intersect and Exclude their paint is then
/// such a copy, so they draw nothing. Subtract and Minus Back leave the members as they are, and Crop
/// leaves the front object, or what it crops when it has no fill.
pub fn applies_after_paint(e: &Effect) -> bool {
    after_paint_matters(&e.id) && e.is_after_paint()
}

/// The effect list without Trap overlays that no visible Pathfinder operation takes as operands.
/// Returns `None` when there are no such Trap effects to remove.
pub(crate) fn without_trailing_traps(effects: &[Effect]) -> Option<Vec<Effect>> {
    let start = effects.iter().rposition(replaces_members).map_or(0, |i| i + 1);
    let (operated, trailing) = effects.split_at(start);
    let trap = |e: &Effect| e.id == crate::trap::TRAP;
    trailing.iter().any(trap).then(|| operated.iter().chain(trailing.iter().filter(|e| !trap(e))).cloned().collect())
}

/// The parameters holding a Pathfinder effect's Pathfinder Options.
pub const PATHFINDER_OPTION_KEYS: [&str; 3] = ["precision", "removeRedundantPoints", "removeUnpainted"];

/// The range of a Pathfinder effect's `precision` (pt), the Pathfinder panel's range.
pub const PATHFINDER_EFFECT_PRECISION: std::ops::RangeInclusive<f64> = 0.001..=10.0;

/// The documentation of [`PATHFINDER_OPTION_KEYS`], as a literal for `concat!`.
macro_rules! options_doc {
    () => {
        "precision?: pt 0.001..10 (effect.apply: Pathfinder Options › Precision; 0.01 when missing, and a stored value that is not a number evaluates as 0.01; results are refit to within it and pieces thinner than it are dropped; Unite, Exclude and Merge join edges with a gap of at most it, and at most 10 µm, between them; Outline treats crossings closer together than precision / 10000 as one point, or than the tolerance for the art's size when that is larger), removeRedundantPoints?: bool (effect.apply: Pathfinder Options › Remove Redundant Points; false when missing; results lose the anchors that don't change their shape to within precision), removeUnpainted?: bool (effect.apply: Pathfinder Options › Divide and Outline Will Remove Unpainted Artwork; false when missing; Divide and Outline leave out the pieces of members with no visible fill, a compound shape's area going by the shape's own fill, except that Divide keeps every piece when the group or compound shape has a visible fill of its own; the other operations ignore it)"
    };
}

/// The documentation of [`PATHFINDER_OPTION_KEYS`], shared by the Pathfinder effects' parameters.
pub const PATHFINDER_OPTIONS_DOC: &str = options_doc!();

/// What a Pathfinder effect combines, as a literal for `concat!`.
macro_rules! members_doc {
    () => {
        " (type: live Pathfinder over its letters, underlines and strikethroughs; groups and layers: over the members, each reshaped first by its own geometry effects and by those all its painted fills and strokes share, and a nested group with a Pathfinder effect, unless it is a clip group, as the shapes that effect leaves; a nested group's own fills and strokes take part where they paint: on its members' paths before the members' own effects; Add, Intersect, Exclude, Subtract, Minus Back and Trap take the members of a nested clip group whole, with its clipping path as a shape below them, and the other operations take what the clipping path shows of them; each result painted from inside it has its opacity, multiplied by the member's, and its blend mode when that is not Normal; the blend modes inside a member with Isolate Blending, those of its fills and strokes included, do not reach the art below the results, except those of its shadows and glows where a group around it also paints on its path)"
    };
}

/// The parameters of a Pathfinder effect other than Soft Mix.
pub const PATHFINDER_PARAMS_DOC: &str = concat!(
    "{",
    options_doc!(),
    ", afterPaint?: bool (false; true applies the operation after the group's fills and strokes, as a .ai file can hold it: Add, Intersect and Exclude then draw nothing, Subtract and Minus Back leave the members as they are, and Crop leaves the front object, or what it crops when it has no fill; the other operations ignore it)}",
    members_doc!()
);

/// The parameters of Effect › Pathfinder › Soft Mix.
pub const SOFT_MIX_PARAMS_DOC: &str = concat!(
    "{mixingRate?: 1..100 % (50), ",
    options_doc!(),
    ", afterPaint?: bool (false; kept as given, as for the other Pathfinder effects, but Soft Mix ignores it)} mix the fills of overlapping members: the front one counts in full, and each one behind it mixingRate times as much as the one in front of it, so 100 % gives their average; RGB fills mix as RGB, grays as gray, and others as CMYK",
    members_doc!()
);

/// The Pathfinder Options a Pathfinder effect evaluates with, read from its parameters. An effect
/// without them (saved before effects kept their own) evaluates as it did then: the default
/// precision, with no points or pieces removed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathfinderEffectOptions {
    /// Refit tolerance of the results, in points ([`PATHFINDER_EFFECT_PRECISION`]).
    pub precision: f64,
    /// Drop anchors that don't change a result's shape.
    pub remove_redundant_points: bool,
    /// Divide and Outline leave out the pieces of members with no visible fill.
    pub remove_unpainted: bool,
}

impl Default for PathfinderEffectOptions {
    fn default() -> Self {
        PathfinderEffectOptions { precision: po::DEFAULT_PRECISION, remove_redundant_points: false, remove_unpainted: false }
    }
}

/// The `precision` stored in a Pathfinder effect's parameters `p`, out of range or not, when it is a
/// JSON number. A value of another type (`true`, `"1 pt"`) is not a precision.
pub(crate) fn stored_precision(p: &Value) -> Option<f64> {
    p.get("precision").and_then(Value::as_f64).filter(|v| v.is_finite())
}

impl PathfinderEffectOptions {
    /// The options in `p`: a missing value, or one of the wrong type (a precision that is not a
    /// number), takes its default, and a precision out of range its nearest bound, so a live effect
    /// always evaluates.
    pub fn from_params(p: &Value) -> Self {
        let d = PathfinderEffectOptions::default();
        let (lo, hi) = (*PATHFINDER_EFFECT_PRECISION.start(), *PATHFINDER_EFFECT_PRECISION.end());
        PathfinderEffectOptions {
            precision: stored_precision(p).unwrap_or(d.precision).clamp(lo, hi),
            remove_redundant_points: crate::util::flag(p, "removeRedundantPoints", d.remove_redundant_points),
            remove_unpainted: crate::util::flag(p, "removeUnpainted", d.remove_unpainted),
        }
    }

    /// These options as the parameters [`PATHFINDER_OPTION_KEYS`] name.
    pub fn to_params(self) -> Value {
        serde_json::json!({
            "precision": self.precision,
            "removeRedundantPoints": self.remove_redundant_points,
            "removeUnpainted": self.remove_unpainted,
        })
    }
}

/// Whether `n` makes its art from its members, by their number and order, and does not draw each: it is a
/// live blend, a compound shape or a Shaper group, or has a Pathfinder effect ([`has_pathfinder`]).
pub fn combines_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. }) || n.extras().shaper.is_some() || has_pathfinder(n)
}

/// Does `n` (a group or layer) carry a visible Pathfinder effect, or is it a compound shape? Those
/// of a clip group itself do not count: no Pathfinder operation runs over its clipping path and the
/// art it clips. Nor do those of one object's flat pieces, which wait for the faces its 3D effect
/// builds ([`Node::awaits_faces`]). A clipping layer keeps clipping under an effect that leaves its
/// members as they are ([`Effect::leaves_members`]), so that one does not count there.
pub fn has_pathfinder(n: &Node) -> bool {
    let runs = |e: &Effect| e.visible && is_pathfinder(&e.id) && !(n.clips() && e.leaves_members());
    n.is_compound_shape()
        || (matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. })
            && !n.awaits_faces()
            && n.appearance.effects.iter().any(runs))
}

/// Is `n` a compound shape, or a group or layer with a Pathfinder effect, shown or hidden? The copies
/// of raised members in it keep their marks ([`settle_raised_copies`]), also while the effect is hidden.
pub fn holds_pathfinder(n: &Node) -> bool {
    vectorcraft_doc::intertwine::takes_shapes(n)
}

/// Does a Pathfinder operation replace the members of `n`: is it a compound shape, or a group or layer
/// with a Pathfinder effect that gives them other shapes ([`replaces_members`])? Its
/// hidden members, at any depth of its groups, are not among the art that replaces them.
pub fn cuts_members(n: &Node) -> bool {
    n.is_compound_shape() || (has_pathfinder(n) && n.appearance.effects.iter().any(replaces_members))
}

/// Does `n` draw other art in place of everything in it: that of a Pathfinder operation
/// ([`cuts_members`]), a 3D effect that takes its art ([`crate::takes_three_d_art`], with the symbols of
/// `doc`) or a Vector Halftone? None of it comes from the hidden objects in `n`.
/// An operation or a halftone past its limits that leaves the members as they are counts too.
pub fn remakes_members(doc: Option<&Document>, n: &Node) -> bool {
    cuts_members(n) || crate::addons::halftone::has_halftone(n) || crate::takes_three_d_art(doc, n)
}

/// [`remakes_members`] when the appearance of `n` is expanded. A raster effect of `n`, or of a fill or
/// stroke that it paints, makes one image of everything in it then, unless it paints below the art
/// ([`crate::RasterFx::is_below`]).
pub fn remakes_members_expanded(doc: Option<&Document>, n: &Node) -> bool {
    crate::raster_fx_below(n, n.appearance.items.len()).iter().any(|fx| !fx.is_below()) || remakes_members(doc, n)
}

/// Is `e` a visible Pathfinder effect whose operation gives the members other shapes? Trap does not, and
/// neither does a Subtract or Minus Back that applies after the paint ([`Effect::leaves_members`]).
pub fn replaces_members(e: &Effect) -> bool {
    e.visible && op_of(&e.id).is_some() && !e.leaves_members()
}

/// Make evaluated art `n` art of a document: the copies of raised members keep their marks where a
/// compound shape or a Pathfinder effect, Trap included, is around them, in `n` or, under
/// [`MarkRaised`], outside it, and lose them elsewhere
/// ([`vectorcraft_doc::intertwine::settle_raised_copies`]).
pub fn settle_raised_copies(n: &mut Node) {
    vectorcraft_doc::intertwine::settle_raised_copies(n, holds_pathfinder);
}

/// Converts objects that aren't paths (e.g. text) to outline art, if possible. The paths and
/// compound paths in that art, at every depth of its groups, take part in the Pathfinder operation
/// with the object's opacity and blend mode.
pub type OutlineHook<'a> = &'a dyn Fn(&Node) -> Option<Node>;

/// The paths and compound paths `n` takes part in a compound shape or a Pathfinder operation as,
/// back to front: a compound shape as its area, an Intertwine as its members, reshaped as one by its
/// own geometry effects, any other live object or an object with a warp as the art it draws, a group
/// or layer with a Pathfinder effect as the shapes the operation leaves, and type and symbol instances
/// as their art through `hook`. Each has the opacity of the groups and objects it is in, `n` included,
/// and their blend mode when one is not Normal. The fills and strokes of a group or layer take part
/// only inside a nested Pathfinder effect. A symbol instance in a clipping path, which draws nothing
/// and does not clip, adds nothing, and neither do further instances past
/// [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES) objects of symbol art, where an evaluation
/// that requires whole effects ([`crate::try_whole_effects`]) fails. A placed document takes part as
/// its art, and in a clipping path as its frame. A live object with geometry effects that is a
/// clipping path takes part as the one outline the canvas clips to ([`crate::clip_outline`]). The
/// swatches and patterns that live-effect plug-ins painting their pieces name are looked up in `doc`
/// ([`shape_art`]).
pub fn member_leaves(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Vec<Node> {
    member_leaves_in(doc, n, hook, &SymbolNodes::default())
}

/// [`member_leaves`], with the symbol art counted in `nodes`.
fn member_leaves_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Vec<Node> {
    let mut out = vec![];
    leaves(doc, n, hook, nodes, &mut out);
    if nodes.spent() {
        crate::note_incomplete_effect();
    }
    out.retain(|l| !is_empty_operand(l));
    out
}

/// Does `n` take part in a Pathfinder operation: does it give a shape ([`member_leaves`]), or show one
/// that the effects on it or in its art leave nothing of?
pub fn takes_part(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> bool {
    let mut out = vec![];
    leaves(doc, n, hook, &SymbolNodes::default(), &mut out);
    out.iter().any(shows_shape)
}

/// What an object whose Pathfinder operation or geometry effects leave nothing of it takes part as:
/// a shape without area. An object that has no points of its own takes no part.
fn empty_operand(n: &Node) -> Node {
    Node::group(n.id, vec![])
}

/// Is `l`, one of [`leaves`], a path or compound path without points, or an [`empty_operand`]?
pub(crate) fn has_no_points(l: &Node) -> bool {
    match &l.kind {
        NodeKind::Path { path, .. } => path.is_empty(),
        NodeKind::Compound { children, .. } => children.iter().all(|c| has_no_points(c)),
        _ => is_empty_operand(l),
    }
}

/// Does `l`, one of [`leaves`], take part: has it points, or is it an [`empty_operand`]?
fn shows_shape(l: &Node) -> bool {
    is_empty_operand(l) || !has_no_points(l)
}

/// Is `l`, one of [`leaves`], an [`empty_operand`]?
fn is_empty_operand(l: &Node) -> bool {
    is_container(l)
}

/// [`member_leaves`], with the symbol art given so far counted in `nodes`, and an
/// [`empty_operand`] for each object whose Pathfinder operation or geometry effects leave nothing
/// while the symbol art budget permits the check. `n` is inside the art of the symbols that it names
/// ([`vectorcraft_doc::NodeExtras::inside_symbols`]). An Intertwine in what `n` evaluates to is its
/// members too: its copies of raised members are marked and add nothing ([`MarkRaised`]).
fn leaves(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, out: &mut Vec<Node>) {
    operand_leaves(doc, n, hook, nodes, None, out);
}

/// [`leaves`]. With `paint`, the operands of a Pathfinder effect: the fills and strokes of the groups
/// and layers take part too ([`add_own_paint`]), and the clip groups and clipping layers as what they
/// show when the operation takes them so ([`OwnPaint::for_op`]). `paint` then also gets the areas where
/// members of an Intertwine are raised over each other ([`OwnPaint::weave`]).
fn operand_leaves(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, paint: Option<&OwnPaint>, out: &mut Vec<Node>) {
    let _operand = OperandArt::enter();
    let _shapes = crate::TypeOnOnePath::enter();
    let _refused = RefusedScope::enter(doc);
    let around = n.extras().inside_symbols.as_deref().unwrap_or_default();
    let _marks = MarkRaised::enter();
    nodes.for_leaves(|| in_symbols(around, || leaves_inside(doc, n, hook, nodes, paint, out)));
}

/// The [`operand_leaves`] of each of `members`, objects of one group, layer or Intertwine, and how many
/// each of them has. The marked copies of raised members among them, which add no shapes, give `paint` the
/// areas where those members are raised.
fn leaves_of_each(
    doc: Option<&Document>,
    members: &[Arc<Node>],
    hook: Option<OutlineHook>,
    nodes: &SymbolNodes,
    paint: Option<&OwnPaint>,
    out: &mut Vec<Node>,
) -> Vec<usize> {
    let first = out.len();
    let mut counts = Vec::with_capacity(members.len());
    for c in members {
        let at = out.len();
        operand_leaves(doc, c, hook, nodes, paint, out);
        counts.push(out.len() - at);
    }
    raise_members(paint, members.iter(), &counts, nodes, &mut out[first..]);
    counts
}

/// [`OwnPaint::raise_copies`] with `paint`, for `members` whose shapes in `out` are as many as `counts`
/// says, one member after the other.
fn raise_members<'a>(
    paint: Option<&OwnPaint>,
    members: impl Iterator<Item = &'a Arc<Node>>,
    counts: &[usize],
    nodes: &SymbolNodes,
    out: &mut [Node],
) {
    if let Some(paint) = paint {
        paint.raise_copies(members, &mut parts_of(out, counts), nodes);
    }
}

/// `out` as slices of as many shapes as `counts` says, one after the other.
fn parts_of<'a>(mut out: &'a mut [Node], counts: &[usize]) -> Vec<&'a mut [Node]> {
    counts.iter().map(|&count| out.split_off_mut(..count).unwrap_or_default()).collect()
}

/// The leaves of the `children` of an Intertwine without geometry effects ([`reshaped_art`]): its members
/// in their stacking order. The areas where it raises one over another change none of their shapes, only
/// which is in front.
fn intertwine_leaves(
    doc: Option<&Document>,
    children: &[Arc<Node>],
    hook: Option<OutlineHook>,
    nodes: &SymbolNodes,
    paint: Option<&OwnPaint>,
    out: &mut Vec<Node>,
) {
    let first = out.len();
    let counts = leaves_of_each(doc, children, hook, nodes, paint, out);
    let Some(paint) = paint else { return };
    let shown = children.iter().enumerate().filter(|(_, c)| c.visible);
    let mut areas: Vec<_> = shown.flat_map(|(i, c)| tier_areas(c).map(move |(tier, area)| (tier, i, area))).collect();
    areas.sort_by_key(|(tier, i, _)| (*tier, *i));
    let raised = areas.into_iter().map(|(_, part, area)| po::Raised { part, area: area.clone(), rule: FillRule::NonZero });
    paint.weave(&mut parts_of(&mut out[first..], &counts), raised.collect());
}

/// Give the leaves of group or layer `n`, those of `out` from `first` on, the fills and strokes of `n`
/// ([`add_own_paint`]). Not for a compound shape past the budget, whose members take part in its place.
/// The members and the group's paint are drawn together inside the opacity and blend mode of the group,
/// so the caller puts those on the paths ([`within`]) and not on each fill and stroke, which would show
/// the ones below through. Nothing changes without `paint` and for a group without fills and strokes
/// that paint.
fn stack_own_paint(doc: Option<&Document>, n: &Node, first: usize, nodes: &SymbolNodes, paint: Option<&OwnPaint>, out: &mut Vec<Node>) {
    let Some(paint) = paint.filter(|_| has_own_paint(n) && !n.is_compound_shape()) else { return };
    let mut order = paint.take_order(out.len());
    let members = order.split_off(first).into_iter().zip(out.split_off(first)).collect();
    for (at, l) in add_own_paint(doc, n, members, nodes, &paint.segments) {
        order.push(at);
        out.push(l);
    }
    paint.order.set(order);
}

/// Does `n` add no shape to an operation whatever it holds? It is hidden, or the copy of a raised
/// member, whose member is beside it, or it draws an image: one with its own effects, or a piece of one
/// that a Warp effect or an envelope bends ([`is_bare_warp_piece`]). In a clipping path the pieces are
/// part of the region.
fn adds_no_shape(n: &Node) -> bool {
    !n.visible || n.extras().raised_copy || crate::reshape::is_drawn_image(n) || (is_bare_warp_piece(n) && !makes_region())
}

/// Is `n` a mesh-warped image piece whose only visible children are its image, copied or cut into such
/// pieces by later effects or not, and its clipping path, and whose own fills and strokes and those of its
/// clipping path draw nothing?
fn is_bare_warp_piece(n: &Node) -> bool {
    if !n.extras().warp_piece || has_drawn_paint(n) {
        return false;
    }
    match &n.kind {
        NodeKind::Image(_) => true,
        NodeKind::Group { children, clip: true } => vectorcraft_doc::split_clipping_path(children).is_some_and(|(clip, members)| {
            let is_image = |c: &Node| matches!(c.kind, NodeKind::Image(_));
            let mut members = members.filter(|c| c.visible || is_image(c));
            let shows_image = |c: &Node| is_image(c) || is_bare_warp_piece(c);
            !has_drawn_paint(clip) && members.next().is_some_and(|c| holds_only(c, &shows_image)) && !members.any(|c| c.visible)
        }),
        _ => false,
    }
}

/// Is `n` a path, a compound path or type, or does it hold one? The clipping paths of the pieces of an
/// image that a Warp effect or an envelope bends ([`is_bare_warp_piece`]) and guides are none.
pub fn holds_shapes(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { guide, .. } => !guide,
        NodeKind::Compound { .. } | NodeKind::Text(_) => true,
        _ => !is_bare_warp_piece(n) && n.children().is_some_and(|members| members.iter().any(|c| holds_shapes(c))),
    }
}

/// Is `n` one of what `is` finds, or a group of nothing else without fills and strokes that draw, such as
/// the group that holds the copies of one that a Transform effect makes? A group without members is one,
/// such as the group for the pieces of an image where the limit on generated objects leaves room for none.
fn holds_only(n: &Node, is: &dyn Fn(&Node) -> bool) -> bool {
    is(n)
        || matches!(&n.kind, NodeKind::Group { children, clip: false }
            if !has_drawn_paint(n) && children.iter().all(|c| holds_only(c, is)))
}

/// Is `n` the art of a distorted image ([`vectorcraft_doc::image_quad::distorted_art_at`]), also after
/// geometry effects: a clip group of the image's corners around the pieces of the image, whose parts all
/// have the image's id and whose fills and strokes draw nothing? Its clipping path is the edge of an image
/// and no shape. A clip group in the document has members with ids of their own.
fn is_distorted_image_art(n: &Node) -> bool {
    let NodeKind::Group { children, clip: true } = &n.kind else { return false };
    let [edge, mesh] = children.as_slice() else { return false };
    let unpainted = !has_drawn_paint(n) && !has_drawn_paint(edge);
    unpainted && edge.id == n.id && mesh.id == n.id && edge.is_clipping_path() && holds_only(mesh, &is_bare_warp_piece)
}

/// Do the fills and strokes of `n` itself draw something?
fn has_drawn_paint(n: &Node) -> bool {
    n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke()
}

/// Is the art being made for the region of a clipping path: part of one, here or in an export
/// ([`instances_stay`]), or the shapes that an operation in one leaves ([`OnShapesOnly`])?
fn makes_region() -> bool {
    instances_stay() || ON_SHAPES_ONLY.get()
}

fn leaves_inside(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, paint: Option<&OwnPaint>, out: &mut Vec<Node>) {
    #[cfg(test)]
    OBJECTS_WALKED.with(|w| w.set(w.get() + 1));
    if adds_no_shape(n) {
        return;
    }
    // A blend, an envelope, an object with a warp or a group with a Pathfinder effect takes part as
    // the art it draws. The operations of groups in one another run in here, each inside the one around it,
    // so what follows is in functions of its own, which are not on the stack then.
    let refusals = generation_refusals();
    match shape_art_or_apart(doc, n, hook, nodes) {
        Ok(Some(art)) => leaves_of_shaped(doc, n, hook, nodes, paint, out, (art, refusals)),
        Ok(None) => leaves_as_it_is(doc, n, hook, nodes, paint, out),
        // The members of a refused operation take part by the rules of the operation around the group.
        Err(LeftApart(group)) => leaves_inside(doc, &group, hook, nodes, paint, out),
    }
}

/// Is `n` the art of a symbol instance, which is drawn inside the instance's opacity and blend mode?
fn is_instance_art(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. }) && n.extras().instance_art && !n.is_compound_shape()
}

/// The [`leaves_inside`] of `n`, which takes part as `art` ([`shape_art_or_apart`]). `refusals`: the
/// [`generation_refusals`] before that art was made.
#[inline(never)]
fn leaves_of_shaped(
    doc: Option<&Document>,
    n: &Node,
    hook: Option<OutlineHook>,
    nodes: &SymbolNodes,
    paint: Option<&OwnPaint>,
    out: &mut Vec<Node>,
    (mut art, refusals): (Node, u64),
) {
    let is_instance_art = is_instance_art(n);
    if is_instance_art {
        // The reshaped paths receive the instance's transparency below.
        art.extras_mut().instance_art = false;
    }
    // Is `art` the pieces that the live-effect plug-in of a path or compound shape paints? A compound
    // shape past the budget is still one, with its members.
    let one_path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || n.is_compound_shape();
    let pieces = one_path && matches!(art.kind, NodeKind::Group { .. }) && !art.is_compound_shape();
    // Every path of a live object's, type's or symbol instance's art, and every piece of a path
    // or compound shape whose live-effect plug-in paints its pieces, is drawn inside the object's
    // opacity and blend mode.
    let inside = crate::needs_outline(n) || pieces || is_instance_art;
    if inside {
        without_transparency(&mut art);
    }
    settle_graphics(paint, nodes, &mut art);
    let first = out.len();
    in_symbol_of(n, || operand_leaves(doc, &art, hook, nodes, paint, out));
    // Visible geometry that a Pathfinder or geometry effect removes still takes part, also when a
    // plug-in returns no pieces for it. A placement was charged for the art above, and is not charged
    // again for the look at it.
    let drawn = out.get(first..).unwrap_or_default();
    let supplies = || (pieces || !drawn.is_empty()) && has_visible_geometry(doc, n, hook, nodes, false);
    let takes_part = || supplies() || holds_operation(doc, n, hook, nodes);
    if !nodes.spent() && drawn.iter().all(has_no_points) && without_second_charge(refusals, takes_part) {
        out.truncate(first);
        if let Some(paint) = paint {
            paint.order.set(paint.take_order(first));
        }
        out.push(empty_operand(n));
    }
    if inside {
        for l in out.iter_mut().skip(first) {
            within(l, n);
        }
    }
}

/// The [`leaves_inside`] of `n`, which has no other art to take part as ([`shape_art_or_apart`]).
#[inline(never)]
fn leaves_as_it_is(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, paint: Option<&OwnPaint>, out: &mut Vec<Node>) {
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => out.push(n.clone()),
        // The art of a symbol instance is drawn as the instance's art below. One that clips is cut to
        // what it shows as a clip group is.
        NodeKind::Group { children, .. } if is_instance_art(n) && !(n.clips() && paint.is_some_and(|p| p.shown)) => {
            let first = out.len();
            leaves_of_each(doc, children, hook, nodes, paint, out);
            stack_own_paint(doc, n, first, nodes, paint, out);
            for l in out.iter_mut().skip(first) {
                within(l, n);
            }
        }
        // A compound shape takes part as the area it draws, styled like it, or as a shape without area
        // when its shape modes or its own Pathfinder effects leave nothing of its members.
        NodeKind::Group { .. } | NodeKind::Layer { .. } => match combined_members(doc, n, hook, nodes) {
            Ok((mut area, shapes)) => {
                let emptied = if area.is_empty() { shapes > 0 } else { !take_drawn_area(n, &mut area) };
                out.push(if emptied { empty_operand(n) } else { area_art(n, area) });
            }
            // When the area cannot be made, the gathered members take part without the compound
            // shape's own paint or effects.
            Err(Some(members)) => {
                note_left_out_operations(n);
                out.extend(members.into_iter().map(|mut l| {
                    within(&mut l, n);
                    l
                }));
            }
            Err(None) => {
                note_left_out_operations(n);
                let region = |m: &Node| region_art(hook, m);
                let start = out.len();
                let shown = paint.filter(|p| p.shown);
                let cropped_before = shown.filter(|_| n.clips()).and_then(|p| p.crop_to.take());
                // The clipping path takes part below the members it clips, wherever it lies.
                if let Some(c) = n.clipping_path() {
                    let shaped = crate::clip::with_live_clip_shapes(c);
                    let c: &Node = shaped.as_ref().unwrap_or(c);
                    let framed = c.with_placed_frames(Some(&crate::clip::glyph_runs));
                    let hook = hook.is_some().then_some(&region as OutlineHook);
                    in_region(true, || operand_leaves(doc, framed.as_ref().unwrap_or(c), hook, nodes, paint, out));
                    // The fills in a clipping path that is a group are not drawn.
                    if shown.is_some() {
                        clipped::charge_outline(&out[start..], nodes);
                        let drawn = c.clip_paint();
                        if drawn.fill.is_none() && drawn.background.is_none() {
                            out.iter_mut().skip(start).for_each(|l| l.appearance.items.clear());
                        }
                    }
                }
                let first = out.len();
                // The place of the topmost leaf of the clipping path.
                let clip_top = shown.filter(|_| n.clips()).map(|p| p.place_up_to(first));
                // The parts of a painted clipping type beside its clip group are of the clipping path too.
                let inner = shown.and_then(|_| crate::reshape::painted_clip_inner(n));
                // The original shapes of a Shaper group are not drawn, so they take no part.
                let mut counts = vec![];
                for c in art_members(n) {
                    let at = out.len();
                    operand_leaves(doc, c, hook, nodes, paint, out);
                    if let Some(p) = shown.filter(|_| inner.is_some_and(|inner| crate::reshape::paints_beside(inner, c))) {
                        p.retain_from(at, out, |_, l| clipped::is_filled(l));
                    }
                    counts.push(out.len() - at);
                }
                raise_members(paint, art_members(n), &counts, nodes, &mut out[first..]);
                // The art of a path or compound shape in a group with an effect, which its own effects
                // left no path in. An instance's art has the marks of the objects in it. In type's art it
                // stays one of the type's shapes.
                if out.len() == first && n.extras().drawn_object && !n.extras().drawn_instance && !nodes.spent() {
                    let mut emptied = empty_operand(n);
                    if let Some(source) = n.extras().shape_source {
                        emptied.extras_mut().shape_source = Some(source);
                    }
                    out.push(emptied);
                }
                stack_own_paint(doc, n, start, nodes, paint, out);
                if let (Some(paint), Some(clip_top)) = (shown, clip_top) {
                    clipped::keep_shown(doc, n, (start, clip_top), cropped_before, nodes, paint, out);
                }
                for l in out.iter_mut().skip(start) {
                    within(l, n);
                }
            }
        },
        // The members of an Intertwine are drawn inside its opacity and blend mode.
        NodeKind::Intertwine { children } => {
            let first = out.len();
            intertwine_leaves(doc, children, hook, nodes, paint, out);
            for l in out.iter_mut().skip(first) {
                within(l, n);
            }
        }
        _ => {
            // Every path of the outline art, at any depth, is drawn inside the object's opacity
            // and blend mode. A symbol's art has nothing left for `hook` to give.
            let art = |h: OutlineHook| match &n.kind {
                NodeKind::SymbolInstance { .. } => plain_instance_art(doc, n, h, nodes),
                _ => type_art(doc, n, h, nodes),
            };
            if let Some(mut art) = hook.and_then(art) {
                without_transparency(&mut art);
                settle_graphics(paint, nodes, &mut art);
                let first = out.len();
                in_symbol_of(n, || operand_leaves(doc, &art, None, nodes, paint, out));
                for l in out.iter_mut().skip(first) {
                    within(l, n);
                }
            }
        }
    }
}

/// The art that type or another object `n` takes part as: what `hook` gives, and for type with the art of
/// its inline graphics for [`leaves`], which [`settle_graphics`] counts in `nodes`. In a clipping path, which
/// clips to the letters, and past the limit of `nodes`, type is its letters alone.
fn type_art(doc: Option<&Document>, n: &Node, hook: OutlineHook, nodes: &SymbolNodes) -> Option<Node> {
    let whole = || {
        let NodeKind::Text(t) = &n.kind else { return None };
        let doc = doc?;
        // Symbols that `nodes` has no room for are not placed.
        if !graphics_fit(doc, t, nodes.left()) {
            nodes.spend();
            return None;
        }
        crate::reshape::outline_text_beside_graphics(doc, n)
    };
    let letters_alone = !nodes.are_for_leaves() || makes_region() || nodes.spent();
    let art = if letters_alone { None } else { whole() };
    art.or_else(|| hook(n))
}

/// The names of the symbols that the layout of type `t` places as inline graphics, one for each graphic. Those
/// that it hides, such as in overset text, are not placed.
fn placed_graphics(doc: &Document, t: &TextObject) -> Vec<String> {
    if t.runs.iter().all(|r| r.inline.is_none()) {
        return vec![];
    }
    let t = doc.inline_resolved(t);
    let layout = vectorcraft_text::laid_out(&t);
    layout.inlines.iter().filter_map(|i| Some(t.runs.get(i.run)?.inline.as_ref()?.symbol.clone())).collect()
}

/// Do the symbols that type `t` places as inline graphics have at most `most` objects together? Each symbol is
/// counted once, and none after the first that does not fit.
fn graphics_fit(doc: &Document, t: &TextObject, most: u64) -> bool {
    let mut sizes: HashMap<String, u64> = HashMap::new();
    let mut left = most;
    placed_graphics(doc, t).into_iter().all(|name| {
        let Some(symbol) = doc.symbol(&name) else { return true };
        let size = *sizes.entry(name).or_insert_with(|| symbol.art.count_with_masks() as u64);
        let fits = size <= left;
        left = left.saturating_sub(size);
        fits
    })
}

/// Count the art of the inline graphics in `art`, the art of an object for [`leaves`], in `nodes`. Past its
/// limit and in a clipping path they are left out. Where the operation joins the shapes of an object
/// ([`OwnPaint::joins`]) they go below the letters of their type: the shape then has the style of the type,
/// which is in front.
fn settle_graphics(paint: Option<&OwnPaint>, nodes: &SymbolNodes, art: &mut Node) {
    /// Call `change` on the members of each group in `n` that does not clip and is not in a graphic.
    fn each_group(n: &mut Node, change: fn(&mut Vec<Arc<Node>>)) {
        let clips = n.clips();
        let Some(children) = n.children_mut() else { return };
        if !clips {
            change(children);
        }
        for c in children.iter_mut().filter(|c| is_container(c) && !c.extras().inline_art) {
            each_group(Arc::make_mut(c), change);
        }
    }
    let mut objects = 0;
    crate::reshape::each_inline(art, &mut |graphic| objects += graphic.count_with_masks() as u64);
    if objects == 0 {
        return;
    }
    if makes_region() || !nodes.charge_count(objects) {
        each_group(art, |members| members.retain(|c| !c.extras().inline_art));
    } else if paint.is_some_and(|p| p.joins) {
        each_group(art, |members| members.sort_by_key(|c| !c.extras().inline_art));
    }
    crate::reshape::unmark_inlines(art);
}

/// `art`, a group or layer whose paths [`leaves`] draws inside the object it is the art of
/// ([`within`]), without the opacity and blend mode it has from that object, which its paths would
/// take twice. Any other art keeps its own.
fn without_transparency(art: &mut Node) {
    if is_container(art) {
        (art.opacity, art.blend) = (1.0, BlendMode::Normal);
    }
}

/// Has a fill or stroke of `items` a visible geometry effect?
fn reshapes(items: &[AppearanceItem]) -> bool {
    items.iter().any(|i| i.effects().iter().any(|e| e.visible && crate::is_geometry(&e.id)))
}

/// The visible geometry effects of the fill or stroke `item`.
fn item_geometry(item: &AppearanceItem) -> Vec<Effect> {
    item.effects().iter().filter(|e| e.visible && crate::is_geometry(&e.id)).cloned().collect()
}

/// What [`leaves`] keeps while it gives the paths of one member of an operation the own fills and
/// strokes of the groups they are in, and how the operation takes clip groups.
#[derive(Default)]
struct OwnPaint {
    /// Does the operation take only what the clipping paths of clip groups and clipping layers show of
    /// their members ([`clipped::keep_shown`])? Otherwise it takes the members whole and the clipping path
    /// as a shape below them.
    shown: bool,
    /// Does the operation cut along the open contours that no fill gives an area, as Divide does, instead of
    /// closing them all?
    lines: bool,
    /// Does the operation crop to the object in front, as Crop does?
    crops: bool,
    /// For an operation that `crops`, the region of the frontmost clip group so far that shows something,
    /// as a path without paint, and the largest place given to the leaves up to it.
    crop_to: Cell<Option<(usize, Node)>>,
    /// The places of the clipping paths that no fill painted so far ([`clipped::drop_unfilled`]).
    unfilled: Cell<HashSet<usize>>,
    /// What is left of the work of finding where the members' lines cross the clipping paths.
    crossings: Cell<craft_pathops::addons::pathtools::Work>,
    /// The segments of the shapes that [`add_own_paint`] reshapes.
    segments: Cell<usize>,
    /// For each leaf up to the last group that [`add_own_paint`] stacked, its place in the order of
    /// the objects, whatever paints them: larger is further to the front, and 0 is a path that
    /// `add_own_paint` added.
    order: Cell<Vec<usize>>,
    /// The largest place given so far.
    last: Cell<usize>,
    /// The areas where members of an Intertwine are raised over each other, back to front, for each group
    /// of members that pass over each other: one inside a member of another group comes before that group.
    /// The leaves say which of these members they are part of ([`WovenPart::weave`]), so the leaves that
    /// the operation adds, takes out or stacks in another order change nothing here.
    raised: RefCell<Vec<Vec<po::Raised>>>,
    /// Have the areas of some marked copies been left out of `raised` for a limit
    /// ([`SymbolNodes::refused_copies`])?
    unraised: Cell<bool>,
    /// The segments of the areas of marked copies so far. Past [`PATHFINDER_MAX_SEGMENTS`] no operation
    /// takes them.
    area_segments: Cell<usize>,
    /// Does the operation give the same whichever member is in front ([`paints_by_order`])?
    unordered: bool,
    /// Does the operation join the shapes of each member to one, in the style of the one in front
    /// ([`is_shape_mode`])?
    joins: bool,
}

impl OwnPaint {
    /// For the operands of `op`. The shape modes take the members of a clip group whole. The other
    /// operations keep the pieces of each member apart, and take what the clip group shows.
    fn for_op(op: PathfinderOp) -> Self {
        OwnPaint {
            shown: !is_shape_mode(op),
            lines: op == PathfinderOp::Divide,
            crops: op == PathfinderOp::Crop,
            unordered: !paints_by_order(op),
            joins: is_shape_mode(op),
            ..Default::default()
        }
    }

    /// The region of the clip group in front of `leaves`, those of one member with their places `order`
    /// ([`Self::crop_to`]). `None` when an object that is not in it is in front.
    fn take_crop_region(&self, leaves: &[Node], order: &[usize]) -> Option<Node> {
        let (top, region) = self.crop_to.take()?;
        let in_front = order.iter().zip(leaves).any(|(&at, l)| at > top && shows_shape(l));
        (!in_front).then_some(region)
    }

    /// The places of `len` leaves in the order of the objects ([`Self::order`]). Those past the last
    /// stacked group are in that order themselves.
    fn take_order(&self, len: usize) -> Vec<usize> {
        let mut order = self.order.take();
        order.truncate(len);
        let last = self.last.get();
        order.extend(last + 1..=last + (len - order.len()));
        self.last.set(order.last().map_or(last, |&at| at.max(last)));
        order
    }

    /// The largest place of the first `len` leaves and all before them.
    fn place_up_to(&self, len: usize) -> usize {
        self.order.set(self.take_order(len));
        self.last.get()
    }

    /// Keep the leaves of `out` from `at` on that `keep`, given the place and the leaf, says to.
    fn retain_from(&self, at: usize, out: &mut Vec<Node>, mut keep: impl FnMut(usize, &mut Node) -> bool) {
        let mut order = self.take_order(out.len());
        let places = order.split_off(at);
        for (place, mut l) in places.into_iter().zip(out.split_off(at)) {
            if keep(place, &mut l) {
                order.push(place);
                out.push(l);
            }
        }
        self.order.set(order);
    }

    /// Mark the leaves of members that pass over each other, those of each member in one of `parts`, unless
    /// nothing is `raised`. The part of a raised area is the index of its member in `parts`.
    fn weave(&self, parts: &mut [&mut [Node]], raised: Vec<po::Raised>) {
        if raised.is_empty() {
            return;
        }
        let mut weaves = self.raised.borrow_mut();
        let weave = weaves.len();
        for (part, leaves) in parts.iter_mut().enumerate() {
            for l in leaves.iter_mut() {
                l.extras_mut().woven.push(WovenPart { weave, part, level: 0 });
            }
        }
        weaves.push(raised);
    }

    /// Add the areas where the marked copies among `members` raise some of them, whose leaves are in
    /// `parts`. The search for the member of each copy counts in `nodes`. Once `nodes` refuses some copies,
    /// none of `members` is raised: without some of the copies, a member could be raised over one that is
    /// raised higher. No more areas are made once those of the copies are more than an operation takes
    /// ([`Self::area_segments`]), nor for one that [has no use](Self::unordered) for them.
    fn raise_copies<'a>(&self, members: impl Iterator<Item = &'a Arc<Node>>, parts: &mut [&mut [Node]], nodes: &SymbolNodes) {
        if self.unordered {
            return;
        }
        let members: Vec<Arc<Node>> = members.cloned().collect();
        if !members.iter().any(|c| c.visible && c.extras().raised_copy) {
            return;
        }
        let runs = vectorcraft_doc::intertwine::raised_runs(&members, &nodes.compared);
        if nodes.refused_copies() {
            self.unraised.set(true);
            return;
        }
        for run in runs {
            let first = run.members.start;
            let parts = parts.get_mut(run.members).unwrap_or_default();
            // A member with no other one to pass over needs no areas.
            if parts.iter().filter(|leaves| !leaves.is_empty()).count() < 2 {
                continue;
            }
            let mut raised = vec![];
            for (copy, member) in run.copies {
                if self.area_segments.get() > PATHFINDER_MAX_SEGMENTS {
                    return;
                }
                let area = members.get(copy).and_then(|c| clipped_area(c.clipping_path()?));
                if let Some((area, rule)) = area {
                    let segments = area.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>();
                    self.area_segments.set(self.area_segments.get() + segments);
                    raised.push(po::Raised { part: member - first, area, rule });
                }
            }
            self.weave(parts, raised);
        }
    }

    /// The areas where members are raised, for an operation that uses them. It is reported as incomplete
    /// when some are missing, and gets none when those of the copies are too many ([`Self::area_segments`]).
    fn take_raised(&self) -> Vec<Vec<po::Raised>> {
        let too_many = self.area_segments.get() > PATHFINDER_MAX_SEGMENTS;
        if self.unraised.get() || too_many {
            crate::note_incomplete_effect();
        }
        if too_many { vec![] } else { self.raised.take() }
    }
}

/// The area that `clip`, the clipping path of a marked copy, shows of it. An edit can have given that path
/// effects, which reshape the area as on the canvas ([`crate::clip::clip_outline`]).
pub fn clipped_area(clip: &Node) -> Option<(PathData, FillRule)> {
    if clip.appearance.effects.is_empty() && clip.appearance.items.is_empty() {
        return geometry(clip);
    }
    crate::clip::clip_outline(clip).map(|(path, rule)| (PathData::from_bezpath(&path), rule))
}

/// Is `op` one of the shape modes, which make one shape of each member and one result of them all?
fn is_shape_mode(op: PathfinderOp) -> bool {
    matches!(op, PathfinderOp::Unite | PathfinderOp::MinusFront | PathfinderOp::Intersect | PathfinderOp::Exclude | PathfinderOp::MinusBack)
}

/// One of the shapes that the own fills and strokes of a group paint, for [`add_own_paint`]: how many
/// times the group has it, and the indices of the leaves that are this shape.
struct OwnShape {
    path: PathData,
    rule: FillRule,
    times: usize,
    leaves: Vec<usize>,
}

/// A hash of every anchor and handle of `p`, by which [`add_own_paint`] looks a path up: equal paths
/// have equal keys, and different ones rarely do.
fn shape_key(p: &PathData) -> u64 {
    let mut h = DefaultHasher::new();
    for sp in &p.subpaths {
        (sp.anchors.len(), sp.closed).hash(&mut h);
        for a in sp.anchors.iter() {
            for v in [a.p, a.h_in, a.h_out].iter().flat_map(|q| [q.x, q.y]) {
                // Adding 0 makes a negative zero positive.
                (v + 0.0).to_bits().hash(&mut h);
            }
        }
    }
    h.finish()
}

/// `members`, the [`leaves`] of the members of `n`, a group or layer with fills and strokes of its
/// own, with those fills and strokes, back to front. They paint the shapes that the canvas paints
/// with them ([`member_shapes`]): the members' own paths, before the members' geometry and
/// Pathfinder effects. A leaf that is one of those shapes takes them, below and above its own paint
/// as the contents slot says ([`add_paint`]). A shape that no leaf is, because an effect gives the
/// member another shape, takes part as a path of its own with a fill of `n`, and so does every shape
/// when a fill of `n` has geometry effects itself: such a fill takes part where they draw it.
/// The strokes of `n` are only on leaves and with its fills: without either they add no area, which
/// would hide the fill of an object behind it. A stroke that would hold back the effects of a fill
/// or a leaf is left out there: a stroke is with a fill that has effects only when it has the same
/// ones, and a stroke with effects is only on leaves that have a fill without any. When `n` has no
/// fill, a stroke with effects takes no part.
///
/// The operation shows one style where shapes overlap, that of the front one, so the shapes are
/// stacked by what they show: those where nothing draws ([`draws`]) are at the back, then those that only
/// strokes draw on, then those with a fill. The strokes and the fills are each in the order of the canvas:
/// those of `n` below the contents, the leaves' own, and those of `n` above the contents.
///
/// Each shape comes with its place in the order of the objects ([`OwnPaint::order`]). `segments`
/// counts the segments of the leaves that the effects of their own fills and strokes reshape here, up
/// to [`PATHFINDER_MAX_SEGMENTS`], and `nodes` the objects of the compound shapes that they paint.
/// For the region of a clipping path ([`OnShapesOnly`]), the leaves with a fill of `n` are only marked.
fn add_own_paint(doc: Option<&Document>, n: &Node, members: Vec<(usize, Node)>, nodes: &SymbolNodes, segments: &Cell<usize>) -> Vec<(usize, Node)> {
    /// A shape and its place in the stack: whether it has a fill, and where its top fill comes from,
    /// or its top stroke without one. `None` when nothing paints it.
    struct Stacked {
        place: Option<(bool, u8)>,
        order: usize,
        shape: Node,
    }
    const BELOW: u8 = 0;
    const CONTENTS: u8 = 1;
    const ABOVE: u8 = 2;
    let mut own = Appearance { items: n.appearance.items.clone(), contents_index: n.appearance.contents_index, ..Default::default() };
    if let Some(b) = crate::reshape::clip_bounds(doc, n) {
        own.pin_gradients(b);
    }
    let on_shapes_only = ON_SHAPES_ONLY.get();
    let painting = |items: &[AppearanceItem]| -> Vec<AppearanceItem> {
        let mut items: Vec<AppearanceItem> = items.iter().filter(|i| draws(i)).cloned().collect();
        if on_shapes_only {
            items.retain(|i| i.is_fill() && item_geometry(i).is_empty());
        }
        items
    };
    let (below, above) = own.split_contents();
    let (below, above) = (painting(below), painting(above));
    if on_shapes_only && below.is_empty() && above.is_empty() {
        return members;
    }

    let mut shapes: Vec<OwnShape> = vec![];
    let mut by_key: HashMap<u64, Vec<usize>> = HashMap::new();
    for (path, rule) in shapes_in(doc, n, Some(nodes)) {
        if path.is_empty() {
            continue;
        }
        let same = by_key.entry(shape_key(&path)).or_default();
        match same.iter().copied().find(|&i| shapes[i].rule == rule && shapes[i].path == path) {
            Some(i) => shapes[i].times += 1,
            None => {
                same.push(shapes.len());
                shapes.push(OwnShape { path, rule, times: 1, leaves: vec![] });
            }
        }
    }
    let shape_of = |shapes: &[OwnShape], l: &Node| -> Option<usize> {
        let (path, rule) = geometry(l)?;
        by_key.get(&shape_key(&path))?.iter().copied().find(|&i| shapes[i].rule == rule && shapes[i].path == path)
    };
    let mut stack: Vec<Stacked> = Vec::with_capacity(members.len());
    for (order, mut l) in members {
        let mut shape = shape_of(&shapes, &l);
        // The effects that its own fills and strokes share reshape it, and not the group's paint.
        if shape.is_some() && reshapes(&l.appearance.items) {
            let mut count = segments.get();
            l = shaped_leaf(doc, l, &mut count);
            segments.set(count);
            shape = shape_of(&shapes, &l);
        }
        if let Some(i) = shape {
            shapes[i].leaves.push(stack.len());
        }
        let place = l.appearance.items.iter().any(draws).then(|| (top_painting_fill(&l.appearance).is_some(), CONTENTS));
        stack.push(Stacked { place, order, shape: l });
    }
    // Each fill and stroke of `n`, bottom to top, with its side and its geometry effects.
    let rows: Vec<(&AppearanceItem, u8, Vec<Effect>)> =
        below.iter().map(|i| (i, BELOW)).chain(above.iter().map(|i| (i, ABOVE))).map(|(i, side)| (i, side, item_geometry(i))).collect();
    let fills_of = |side: u8| rows.iter().filter(move |(i, at, _)| i.is_fill() && *at == side).map(|(_, _, fx)| fx);
    // The fills of a side are together on leaves, or on paths of their own when one has effects.
    let on_leaves = |side: u8| fills_of(side).all(Vec::is_empty);
    // The effects that make one shape of the fills of a side: these take part as that shape.
    let shared = |side: u8| fills_of(side).next().filter(|fx| !fx.is_empty() && fills_of(side).all(|f| f == *fx));
    // The side of the fills that a stroke with the effects `fx` goes with: its own side first, and the
    // first one whose fills it does not hold back, if any.
    let goes_with = |side: u8, fx: &Vec<Effect>| {
        let sides = || [side, ABOVE - side].into_iter().filter(|&at| fills_of(at).next().is_some());
        sides().find(|&at| shared(at).is_none_or(|f| f == fx)).or_else(|| sides().next())
    };
    for s in shapes {
        // With more leaves of the shape than the group has, the items below the contents go on the
        // backmost ones and those above them on the frontmost ones.
        let pick = |mut from: Vec<usize>, side: u8| {
            let taken = s.times.min(from.len());
            if side == ABOVE {
                from.drain(..from.len() - taken);
            } else {
                from.truncate(taken);
            }
            from
        };
        // The leaves that each row is on, in order: first the fills, since a stroke with effects is only
        // on a leaf that has a fill without any. It would hold back the effects of another
        // ([`shaped_by_paint`]).
        let has = |on: &Vec<usize>, l: usize| on.binary_search(&l).is_ok();
        let mut on: Vec<Vec<usize>> =
            rows.iter().map(|(i, side, _)| if i.is_fill() && on_leaves(*side) { pick(s.leaves.clone(), *side) } else { vec![] }).collect();
        let plain = |i: &AppearanceItem| i.is_fill() && paints(i) && !reshapes(std::slice::from_ref(i));
        let held: Vec<usize> =
            s.leaves.iter().copied().filter(|&l| on.iter().any(|on| has(on, l)) || stack[l].shape.appearance.items.iter().any(plain)).collect();
        for ((_, side, fx), on) in rows.iter().zip(&mut on).filter(|((i, ..), _)| !i.is_fill()) {
            *on = match goes_with(*side, fx) {
                _ if fx.is_empty() => pick(s.leaves.clone(), *side),
                // It makes one shape with the fills.
                Some(fill) if shared(fill) != Some(fx) => pick(held.clone(), *side),
                _ => vec![],
            };
        }
        for &l in &s.leaves {
            let of = |side: u8| -> Vec<AppearanceItem> {
                rows.iter().zip(&on).filter(|((_, at, _), on)| *at == side && has(on, l)).map(|((i, ..), _)| (*i).clone()).collect()
            };
            let (below, above) = (of(BELOW), of(ABOVE));
            let place = |items: &[AppearanceItem], side: u8| (!items.is_empty()).then(|| (items.iter().any(AppearanceItem::is_fill), side));
            let l = &mut stack[l];
            l.place = l.place.max(place(&below, BELOW)).max(place(&above, ABOVE));
            if on_shapes_only {
                // The leaf's own fills and strokes give its part of the region, so they stay as they are.
                if let Some(fill) = above.last().or(below.last()) {
                    l.shape.appearance.items.push(region_mark(fill));
                }
            } else if !below.is_empty() || !above.is_empty() {
                add_group_paint(&mut l.shape, &below, &above);
            }
        }
        for side in [BELOW, ABOVE].into_iter().filter(|&side| !on_shapes_only && fills_of(side).next().is_some()) {
            // The fills on paths of their own, with the strokes that no leaf has. A stroke without the
            // effects that the fills share would hold them back.
            let outlined = s.leaves.iter().any(|&l| stack[l].shape.extras().open_outline);
            for at in if on_leaves(side) { s.times.min(s.leaves.len()) } else { 0 }..s.times {
                let strokes = |of: u8, fx: &Vec<Effect>, on: &[usize]| {
                    at >= on.len() && goes_with(of, fx) == Some(side) && shared(side).is_none_or(|f| f == fx)
                };
                let items: Vec<AppearanceItem> = rows
                    .iter()
                    .zip(&on)
                    .filter(|((i, of, fx), on)| if i.is_fill() { *of == side } else { strokes(*of, fx, on) })
                    .map(|((i, ..), _)| (*i).clone())
                    .collect();
                let mut shape = shape_node(n.id, s.path.clone(), s.rule, Appearance { items, ..Default::default() });
                if outlined {
                    shape.extras_mut().open_outline = true;
                }
                stack.push(Stacked { place: Some((true, side)), order: 0, shape });
            }
        }
    }
    stack.sort_by_key(|s| s.place);
    split_levels(stack.iter_mut().map(|s| (s.place, &mut s.shape)));
    stack.into_iter().map(|s| (s.order, s.shape)).collect()
}

/// Note in `leaves`, each with its place in the stack of [`add_own_paint`], that the members of an
/// Intertwine in the group pass over each other only among the leaves with the same place
/// ([`WovenPart::level`]): one that nothing paints does not hide the fill of another where it is raised.
fn split_levels<'a>(leaves: impl Iterator<Item = (Option<(bool, u8)>, &'a mut Node)>) {
    let mut woven: Vec<_> = leaves.filter(|(_, l)| !l.extras().woven.is_empty()).collect();
    let places: BTreeSet<_> = woven.iter().flat_map(|(place, l)| l.extras().woven.iter().map(|w| (*place, w.level))).collect();
    let levels: HashMap<_, usize> = places.into_iter().zip(0..).collect();
    for (place, l) in &mut woven {
        for w in &mut l.extras_mut().woven {
            w.level = levels.get(&(*place, w.level)).copied().unwrap_or_default();
        }
    }
}

/// `art`, the art given for `n`, marked as that of a symbol instance when `n` is one
/// ([`vectorcraft_doc::NodeExtras::operand_instance`]).
fn marked_art(mut art: Node, n: &Node) -> Node {
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        art.extras_mut().operand_instance = true;
    }
    art
}

/// One total of placed art ([`PlacedTotal`]) for the art made of `n`, an object given to a Pathfinder
/// operation or to a group's own fills and strokes. `None` where a total goes on already, and for a
/// placed document that counts the art of its own live objects apart ([`crate::reshape::counts_apart`]).
fn art_total(n: &Node) -> Option<PlacedTotal> {
    if crate::reshape::counts_apart(n) { None } else { PlacedTotal::enter() }
}

/// The art `hook` gives `m` in a clipping path: none for a symbol instance, which adds nothing there.
fn region_art(hook: Option<OutlineHook>, m: &Node) -> Option<Node> {
    if matches!(m.kind, NodeKind::SymbolInstance { .. }) { None } else { hook?(m) }
}

/// The art `hook` gives symbol instance `n`, with the live objects and the instances of other symbols
/// inside it given as their art ([`crate::reshape::symbol_art_with`]). The art of each of those
/// instances carries the geometry effects of its own active fill and stroke, and one with geometry
/// effects of its own or in perspective is drawn with them, as it is outside a symbol
/// ([`instance_as_drawn`]). That art is marked ([`marked_art`]), since the fills and strokes of the
/// groups around the instance do not paint it. An instance that [`stays_with_effects`] stays in the art, for
/// [`draw_left_instances`], with the names of the symbols around it
/// ([`vectorcraft_doc::NodeExtras::inside_symbols`]). `None` when `n` is inside the art of its own symbol
/// or [`vectorcraft_doc::depth::MAX_DEPTH`] symbols deep ([`SHOWN`]), and when `nodes` has no room
/// for the art, its opacity masks included.
fn instance_art(doc: Option<&Document>, n: &Node, hook: OutlineHook, nodes: &SymbolNodes) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let mut shown = SHOWN.with_borrow(Vec::clone);
    if nodes.spent() || shown.len() >= vectorcraft_doc::depth::MAX_DEPTH || shown.contains(symbol) {
        return None;
    }
    let art = hook(n).filter(|art| nodes.charge_with_masks(art))?;
    shown.push(symbol.clone());
    let masked = RefCell::new(HashMap::new());
    let around: RefCell<Option<Arc<[String]>>> = RefCell::new(None);
    let draw = |m: &Node| {
        // An instance inside the art of its own symbol ends here.
        let cycle = matches!(&m.kind, NodeKind::SymbolInstance { symbol, .. } if SHOWN.with_borrow(|shown| shown.contains(symbol)));
        if cycle || nodes.spent() || !stays_with_effects(doc, m, &mut masked.borrow_mut()) {
            return instance_as_drawn(doc, m, hook, nodes).map(|art| marked_art(art, m));
        }
        // Instances beside each other share the names.
        let names = SHOWN.with_borrow(|shown| match &*around.borrow() {
            Some(names) if **names == **shown => names.clone(),
            _ => shown.as_slice().into(),
        });
        *around.borrow_mut() = Some(names.clone());
        let mut left = m.clone();
        left.extras_mut().inside_symbols = Some(names);
        Some(left)
    };
    let marked = |m: &Node| hook(m).map(|art| marked_art(art, m));
    Some(crate::reshape::symbol_art_with(doc, &art, &marked, &draw, nodes, &shown))
}

/// The art of symbol instance `n` before its own geometry effects ([`instance_art`]), with the type
/// inside it outlined, projected onto the plane of `n` when it is in perspective, and the opacity and
/// blend mode of its groups moved onto the objects they hold. Its fills and strokes carry the geometry
/// effects of the instance's active fill and stroke, as the canvas draws them.
fn plain_instance_art(doc: Option<&Document>, n: &Node, hook: OutlineHook, nodes: &SymbolNodes) -> Option<Node> {
    // As in `shape_art_in`: an envelope in the art takes part as its paths.
    let _paths = crate::reshape::PathShapes::enter();
    // Held until the instances left in the art are drawn.
    let _total = art_total(n);
    let mut art = placed_instance_art(doc, n, hook, nodes)?;
    in_symbol_of(n, || draw_left_instances(doc, &mut art, hook, nodes));
    if !nodes.are_for_leaves() {
        transparency_into_members(&mut art);
    }
    Some(art)
}

/// [`plain_instance_art`] before the instances left in the art are drawn and the groups inside it pass
/// on their transparency. The effects of the members of an instance in perspective run before its plane
/// takes them, except the 3D ones. A nested instance that `nodes` has no room for is left out of it. `None`
/// when `nodes` has no room for the art added by its members' effects or by the Transform effects of
/// its fills and strokes on its plane.
fn placed_instance_art(doc: Option<&Document>, n: &Node, hook: OutlineHook, nodes: &SymbolNodes) -> Option<Node> {
    let marks = MarkedCharacterStrokes::for_instance(n);
    let pending = crate::PendingRowEffects::enter(n);
    let mut art = instance_art(doc, n, hook, nodes)?;
    if n.projection().is_some() {
        let left = nodes.left();
        if crate::reshape::shown_copies(&art) > left {
            // The operation around the instance then knows that art was left out.
            nodes.spend();
            return None;
        }
        let before = art.count_with_masks() as u64;
        counted_in(nodes, || instance_members_as_drawn(doc, n, &mut art));
        let counted = left.saturating_sub(nodes.left());
        let added = (art.count_with_masks() as u64).saturating_sub(before).saturating_sub(counted);
        if added > 0 && !nodes.charge_count(added) {
            return None;
        }
    }
    drop(pending);
    let rows = crate::reshape::add_instance_row_effects(doc, n, &mut art);
    crate::reshape::outline_type_with_rows(doc, &mut art, rows);
    MarkedCharacterStrokes::finish(marks, &mut art);
    let before = art.count_with_masks() as u64;
    crate::reshape::transform_items_on_plane(&mut art, n, doc);
    let added = (art.count_with_masks() as u64).saturating_sub(before);
    if added > 0 && !nodes.charge_count(added) {
        return None;
    }
    crate::reshape::project_onto_plane(&mut art, n, doc);
    Some(art)
}

/// The art symbol instance `n` takes part in a Pathfinder operation as, its own geometry effects
/// applied ([`shape_art_in`]).
fn instance_as_drawn(doc: Option<&Document>, n: &Node, hook: OutlineHook, nodes: &SymbolNodes) -> Option<Node> {
    if crate::reshape::geometry_effects(n).is_empty() { plain_instance_art(doc, n, hook, nodes) } else { shape_art_in(doc, n, Some(hook), nodes) }
}

/// The art of symbol instance `n`, on its plane when it is in perspective, with its own geometry effects
/// applied, as [`instance_as_drawn`] gives it, except that the nested instances left for a mask stay in it for
/// [`draw_left_instances`]: their effects run after those of the objects around `n`. The copies that the
/// Transform effects of `n` make count toward `nodes` too. `None` when that has no room for them, when
/// the instance has no art, and when it [`stays_with_effects`] itself.
pub(crate) fn instance_on_plane(doc: Option<&Document>, n: &Node, hook: OutlineHook, nodes: &SymbolNodes) -> Option<Node> {
    if stays_with_effects(doc, n, &mut HashMap::new()) {
        return None;
    }
    let _paths = crate::reshape::PathShapes::enter();
    let _total = art_total(n);
    let left = nodes.left();
    let art = if crate::reshape::geometry_effects(n).is_empty() {
        placed_instance_art(doc, n, hook, nodes)?
    } else {
        reshaped_art(doc, n, Some(hook), nodes)?
    };
    let counted = left.saturating_sub(nodes.left());
    nodes.charge_count((art.count_with_masks() as u64).saturating_sub(counted));
    (!nodes.spent()).then_some(art)
}

/// Replace the visible symbol instances with geometry effects of their own that evaluation left in the
/// groups and layers of `n` by the art they draw ([`instance_as_drawn`]): those whose effects run
/// after the ones of the group or instance around them. Each is drawn inside the art of the symbols
/// that it names ([`vectorcraft_doc::NodeExtras::inside_symbols`]), and one without art draws nothing.
/// A group or layer with geometry effects that holds one is reshaped by them first. Those in a
/// clipping path stay: they add nothing to the region, which their art would widen. The marked copies of
/// raised members that hold such an instance take the art of their members ([`share_drawn_art`]).
fn draw_left_instances(doc: Option<&Document>, n: &mut Node, hook: OutlineHook, nodes: &SymbolNodes) {
    fn holds_left(n: &Node) -> bool {
        let clip = n.clipping_path_index();
        let mut members = n.children().into_iter().flatten().enumerate().filter(|(i, c)| Some(*i) != clip && c.visible).map(|(_, c)| c);
        is_container(n) && members.any(|c| crate::reshape::has_instance_geometry(c) || holds_left(c))
    }
    if !is_container(n) {
        return;
    }
    let clip = n.clipping_path_index();
    let members = n.children().map(Vec::as_slice).unwrap_or_default();
    let is_left = |c: &Arc<Node>| !c.extras().raised_copy && (crate::reshape::has_instance_geometry(c) || holds_left(c));
    let left: Vec<bool> = members.iter().enumerate().map(|(i, c)| Some(i) != clip && is_left(c)).collect();
    let mut copies = vec![];
    // Art without such an instance leaves the count of comparisons to `OwnPaint::raise_copies`.
    if left.contains(&true) {
        let runs = vectorcraft_doc::intertwine::raised_runs(members, &nodes.compared);
        copies.extend(runs.into_iter().flat_map(|r| r.copies).filter(|&(_, member)| left.get(member) == Some(&true)));
    }
    let drawn = |(i, c): &(usize, &mut Arc<Node>)| Some(*i) != clip && c.visible && !c.extras().raised_copy;
    for (_, c) in n.children_mut().into_iter().flatten().enumerate().filter(drawn) {
        if is_container(c)
            && !c.is_compound_shape()
            && !crate::reshape::geometry_effects(c).is_empty()
            && holds_left(c)
            && let Ok(Some(art)) = operated_art(doc, c, None, nodes)
        {
            *c = Arc::new(art);
        }
        if crate::reshape::has_instance_geometry(c) {
            let around = c.extras().inside_symbols.clone().unwrap_or_default();
            let art = in_symbols(&around, || instance_as_drawn(doc, c, hook, nodes));
            let mut art = marked_art(crate::reshape::in_place_of(art.unwrap_or_else(|| Node::group(c.id, vec![])), c), c);
            if !nodes.are_for_leaves() {
                transparency_onto_objects(&mut art);
            }
            *c = Arc::new(art);
        } else if is_container(c) {
            draw_left_instances(doc, Arc::make_mut(c), hook, nodes);
        }
    }
    share_drawn_art(n, &copies, nodes);
}

/// Give each of `copies`, the place of a marked copy among the members of `n` and that of its member, the
/// art drawn for the member. That art counts once in `nodes` as symbol art, and for each copy in
/// [`SymbolNodes::charge_copies`], as the transparency and the effects around it change every copy apart.
/// When that has no room, these copies keep the art they have, and [`OwnPaint::raise_copies`] raises
/// nothing.
fn share_drawn_art(n: &mut Node, copies: &[(usize, usize)], nodes: &SymbolNodes) {
    if copies.is_empty() {
        return;
    }
    let Some(children) = n.children_mut() else { return };
    let mut sizes = HashMap::new();
    let mut size_of = |member: usize| *sizes.entry(member).or_insert_with(|| children.get(member).map_or(0, |m| objects_and_anchors(m)));
    let size = copies.iter().fold(0u64, |total, &(_, member)| total.saturating_add(size_of(member)));
    if !nodes.charge_copies(size) {
        return;
    }
    for &(copy, member) in copies {
        let Some(drawn) = children.get(member).cloned() else { continue };
        let Some(copy) = children.get_mut(copy) else { continue };
        let Some(at) = vectorcraft_doc::intertwine::raised_art_index(copy) else { continue };
        if let Some(art) = Arc::make_mut(copy).children_mut().and_then(|art| art.get_mut(at)) {
            *art = drawn;
        }
    }
}

/// The objects and the path anchors that `n` holds, opacity masks included.
pub(crate) fn objects_and_anchors(n: &Node) -> u64 {
    let mut size = 0u64;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
        size = size.saturating_add(1).saturating_add(c.path_data().map_or(0, |p| p.anchor_count() as u64));
    });
    size
}

/// Does [`members_as_drawn`] leave symbol instance `n` with its own geometry effects for a mask: its
/// own ([`has_placed_mask`]), or one in the art of its symbol in `doc`
/// ([`crate::reshape::holds_placed_mask`])? `masked` keeps the answer for each symbol looked at.
fn stays_with_effects(doc: Option<&Document>, n: &Node, masked: &mut HashMap<String, bool>) -> bool {
    let (Some(doc), NodeKind::SymbolInstance { symbol, .. }) = (doc, &n.kind) else { return false };
    if !crate::reshape::has_own_effects_art(n) {
        return false;
    }
    if has_placed_mask(n) {
        return true;
    }
    if let Some(masked) = masked.get(symbol) {
        return *masked;
    }
    let holds = doc.symbols.iter().find(|s| s.name == *symbol).is_some_and(|s| crate::reshape::holds_placed_mask(&s.art));
    masked.insert(symbol.clone(), holds);
    holds
}

/// `l`, a path drawn inside `n`: its opacity multiplied by `n`'s, and `n`'s blend mode when it is
/// not Normal. When `n` isolates its blending, that of `l`, of its fills and strokes and of their
/// shadows and glows does not reach the art below `n`.
pub(crate) fn within(l: &mut Node, n: &Node) {
    if n.isolate {
        l.blend = BlendMode::Normal;
        l.isolate |= blends_inside(l);
    }
    drawn_in(l, n.opacity, n.blend);
}

/// Does path `l` have a blend mode other than Normal on a fill, a stroke, or a shadow or glow of one?
fn blends_inside(l: &Node) -> bool {
    l.blends_through() || l.appearance.items.iter().any(shades)
}

/// Does `item` draw ([`draws`]) with a shadow or glow in a blend mode other than Normal?
fn shades(item: &AppearanceItem) -> bool {
    draws(item) && crate::raster_effects(item.effects()).iter().any(|fx| fx.mode().is_some_and(|m| m != BlendMode::Normal))
}

/// `l` drawn inside a group of `opacity` and `blend`: its opacity multiplied by `opacity`, and
/// `blend` when it is not Normal.
fn drawn_in(l: &mut Node, opacity: f32, blend: BlendMode) {
    l.opacity *= opacity;
    if blend != BlendMode::Normal {
        l.blend = blend;
    }
}

/// [`drawn_in`] for the fill or stroke `item`.
fn item_drawn_in(item: &mut AppearanceItem, opacity: f32, blend: BlendMode) {
    let (o, b) = match item {
        AppearanceItem::Fill(f) => (&mut f.opacity, &mut f.blend),
        AppearanceItem::Stroke(s) => (&mut s.opacity, &mut s.blend),
    };
    *o *= opacity;
    if blend != BlendMode::Normal {
        *b = blend;
    }
}

/// Give `l`, one of the shapes a group or compound shape takes part as, the group's fills and
/// strokes `below` and `above` the ones `l` has of its own that draw ([`draws`]). The opacity and blend mode of
/// `l` move onto its own fills and strokes, since the group's are not drawn with them: a path has one
/// opacity over all its fills and strokes. A fill that one in front of it hides
/// ([`hides_fills_below`]) is left out then, or it would show through. A fill under the inner half of
/// a stroke stays, and shows through that stroke. When `l` isolates its blending, its own get Normal
/// mode where art below `l` can show through, since one path cannot isolate them alone: only a fill
/// above an opaque solid fill, both without visible effects, keeps its mode, when `l` is opaque in
/// Normal mode. Their raster effects keep the blend modes of their own. A stroke of no weight is left out
/// when `l` is transparent or has another blend mode: these would not reach the background that its
/// Rasterize draws.
fn add_paint(l: &mut Node, below: &[AppearanceItem], above: &[AppearanceItem]) {
    let mut own = std::mem::take(&mut l.appearance.items);
    let plain = (l.opacity, l.blend) == (1.0, BlendMode::Normal);
    own.retain(|i| paints(i) || (plain && draws(i)));
    if std::mem::take(&mut l.isolate) {
        let mut covered = false;
        for i in &mut own {
            if !(covered && is_plain_fill(i)) {
                in_normal_mode(i);
            }
            covered |= (l.opacity, l.blend) == (1.0, BlendMode::Normal) && hides_fills_below(i);
        }
    }
    // After the modes above: a fill that is in Normal mode now hides those below it.
    if (l.opacity, l.blend) != (1.0, BlendMode::Normal)
        && let Some(front) = own.iter().rposition(hides_fills_below)
    {
        own = own.into_iter().enumerate().filter(|(at, i)| *at >= front || !is_plain_fill(i)).map(|(_, i)| i).collect();
    }
    for i in &mut own {
        item_drawn_in(i, l.opacity, l.blend);
    }
    (l.opacity, l.blend) = (1.0, BlendMode::Normal);
    l.appearance.items = below.iter().cloned().chain(own).chain(above.iter().cloned()).collect();
}

/// Is `item` a fill without visible effects, which paints just the inside of its path?
fn is_plain_fill(item: &AppearanceItem) -> bool {
    item.is_fill() && item.effects().iter().all(|e| !e.visible)
}

/// Is `item` a fill that covers the plain fills ([`is_plain_fill`]) behind it on the same path: one of
/// an opaque solid color in Normal mode, without visible effects or overprint?
fn hides_fills_below(item: &AppearanceItem) -> bool {
    let AppearanceItem::Fill(f) = item else { return false };
    is_plain_fill(item) && !f.overprint && f.opacity == 1.0 && f.blend == BlendMode::Normal && matches!(f.paint, Paint::Solid { .. })
}

/// [`add_paint`] with the fills and strokes `below` and `above` of a nested group. For a mix
/// ([`Mixing`]), the opacity and blend mode of `l` stay on `l`: they are those of the faces it is in
/// front of.
fn add_group_paint(l: &mut Node, below: &[AppearanceItem], above: &[AppearanceItem]) {
    let kept = MIXING.get().then(|| (std::mem::replace(&mut l.opacity, 1.0), std::mem::take(&mut l.blend)));
    add_paint(l, below, above);
    if let Some(kept) = kept {
        (l.opacity, l.blend) = kept;
    }
}

/// Is `n` a group or layer whose Pathfinder operation gives its members other shapes when it takes
/// part in an operation around it? A compound shape takes part as its area instead
/// ([`combined_members`]), and so do the members of a group with only a Trap effect as they are.
fn operates(n: &Node) -> bool {
    !n.is_compound_shape() && cuts_members(n)
}

/// The art `hook` gives symbol instance `n`, counted in `nodes`, with the instances inside it left as
/// they are. `None` when `n` is inside the art of its own symbol or
/// [`vectorcraft_doc::depth::MAX_DEPTH`] symbols deep ([`SHOWN`]), and when `nodes` has no room for it.
fn source_symbol_art(n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    if SHOWN.with_borrow(|shown| shown.len() >= vectorcraft_doc::depth::MAX_DEPTH || shown.contains(symbol)) {
        return None;
    }
    hook?(n).filter(|art| nodes.charge_with_masks(art))
}

/// Does `n` contain visible geometry of a kind that can supply operands to [`leaves`], given `hook`?
/// Symbol art examined by the check counts against the evaluation's budget in `nodes`.
/// `outlined` means that the enclosing art evaluation outlines type even without a hook.
fn has_visible_geometry(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, outlined: bool) -> bool {
    #[cfg(test)]
    OBJECTS_WALKED.with(|w| w.set(w.get() + 1));
    if nodes.spent() || adds_no_shape(n) {
        return false;
    }
    match &n.kind {
        NodeKind::Path { guide: false, path, .. } => !path.is_empty(),
        NodeKind::Compound { children, .. } => children.iter().any(|c| c.path_data().is_some_and(|p| !p.is_empty())),
        // The letters before a Pathfinder effect of the type, which can leave nothing of them.
        NodeKind::Text(t) if (hook.is_some() || outlined) && n.combines_letters() && crate::type_combine::has_letters(t) => true,
        NodeKind::Text(_) => {
            let art = match hook {
                Some(h) => type_art(doc, n, h, nodes),
                None if outlined || crate::has_geometry(&n.appearance.effects) => crate::outline_text(n),
                None => None,
            };
            art.is_some_and(|a| has_visible_geometry(doc, &a, None, nodes, false))
        }
        // The art before the effects of the instances in it: they can leave nothing of it.
        NodeKind::SymbolInstance { .. } => {
            let art = source_symbol_art(n, hook, nodes);
            art.is_some_and(|art| in_symbol_of(n, || has_visible_geometry(doc, &art, hook, nodes, true)))
        }
        // It takes part as its members, and type in it as it does beside it, unless its effects outline it.
        NodeKind::Intertwine { children } => {
            let outlined = outlined || crate::has_geometry(&n.appearance.effects);
            children.iter().any(|c| has_visible_geometry(doc, c, hook, nodes, outlined))
        }
        NodeKind::Mesh(_) | NodeKind::PlacedDocument(_) => {
            let art = crate::reshape::outlined_members_with(None, doc, n, hook.unwrap_or(&crate::outline_text), nodes);
            // One that a limit leaves as it is has no paths.
            !matches!(art.kind, NodeKind::Mesh(_) | NodeKind::PlacedDocument(_)) && has_visible_geometry(doc, &art, None, nodes, true)
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            let outlined = outlined || (!operates(n) && crate::has_geometry(&n.appearance.effects));
            let region = |m: &Node| region_art(hook, m);
            let supplies = |c: &Arc<Node>| {
                let hook = hook.is_some().then_some(&region as OutlineHook);
                in_region(true, || has_visible_geometry(doc, c, hook, nodes, outlined))
            };
            // The original shapes of a Shaper group are not drawn.
            n.clipping_path().is_some_and(supplies) || art_members(n).any(|c| has_visible_geometry(doc, c, hook, nodes, outlined))
        }
        NodeKind::Blend { children, .. } | NodeKind::Envelope { content: children, .. } => {
            children.iter().any(|c| has_visible_geometry(doc, c, hook, nodes, true))
        }
        NodeKind::Repeat(r) => r.source.iter().any(|c| has_visible_geometry(doc, c, hook, nodes, true)),
        NodeKind::Image(_) | NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => false,
    }
}

/// Does `n` or a descendant visible through `n` hold a Pathfinder operation on visible geometry?
/// Symbol art that the check of that geometry examines counts against the evaluation's budget in
/// `nodes`. The objects of a symbol instance or placed document examined for operations are counted
/// on their own.
fn holds_operation(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> bool {
    #[cfg(test)]
    OBJECTS_WALKED.with(|w| w.set(w.get() + 1));
    if !n.visible || n.extras().raised_copy || nodes.spent() {
        return false;
    }
    // The check covers the descendants too: an operation inside `n` on visible geometry gives `n` that geometry.
    if operates(n) {
        return has_visible_geometry(doc, n, hook, nodes, false);
    }
    match &n.kind {
        NodeKind::Group { .. }
        | NodeKind::Layer { .. }
        | NodeKind::Intertwine { .. }
        | NodeKind::Blend { .. }
        | NodeKind::Envelope { .. }
        | NodeKind::Repeat(_) => {
            let region = |m: &Node| region_art(hook, m);
            let holds = |c: &Arc<Node>| {
                let hook = hook.is_some().then_some(&region as OutlineHook);
                in_region(true, || holds_operation(doc, c, hook, nodes))
            };
            // The original shapes of a Shaper group are not drawn.
            n.clipping_path().is_some_and(holds) || art_members(n).any(|c| holds_operation(doc, c, hook, nodes))
        }
        NodeKind::SymbolInstance { .. } => {
            // The evaluation has counted this art in `nodes`: the count here only bounds the look at it.
            let own = SymbolNodes::default();
            let art = source_symbol_art(n, hook, &own);
            art.is_some_and(|art| in_symbol_of(n, || holds_operation(doc, &art, hook, &own)))
        }
        NodeKind::PlacedDocument(_) => {
            let own = SymbolNodes::default();
            let art = crate::reshape::outlined_members_with(None, doc, n, hook.unwrap_or(&crate::outline_text), &own);
            // One that a limit leaves as it is has no operations to find.
            !matches!(art.kind, NodeKind::PlacedDocument(_)) && holds_operation(doc, &art, None, &own)
        }
        NodeKind::Text(_) => n.combines_letters() && has_visible_geometry(doc, n, hook, nodes, false),
        _ => false,
    }
}

/// `n`, a group or layer with visible Pathfinder effects, with its members replaced by the shapes
/// those effects leave and without the effects: how it takes part in the operation around it. Trap
/// effects are left out, since traps are laid over the members and are no shapes of theirs. Past the
/// budget of a live Pathfinder ([`pathfinder_children`]), it is the group with its members as they are.
/// `None` for any other object ([`operates`]). The symbol art, and the work of cutting clip groups to what
/// they show, are counted in `nodes`. Those of an operation past that budget do not count, as the operation
/// around it gathers the members again by its own rules, which can need less.
fn operated(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<Result<Node, LeftApart>> {
    if !operates(n) {
        return None;
    }
    let mut m = n.clone();
    drop_shaper_sources(&mut m);
    m.appearance.effects.retain(|e| e.id != crate::trap::TRAP);
    let (count, charged) = (nodes.count(), Charged::now());
    let (generated, placement, repeaters) = (generation_left(), PlacementCharges::now(), RepeaterCharges::now());
    // Once the steps for 3D geometry are spent no operation runs, so no members are gathered for one.
    let refused = refused_before(&m, Some(&m.appearance.effects), hook.is_some(), nodes);
    let pieces = if refused || !spend_geometry_work(0) {
        // An operation refused for its symbol art marks that budget as spent.
        nodes.restore(count);
        crate::note_incomplete_effect();
        None
    } else {
        let pieces = pathfinder_pieces(doc, &m, hook, Some(nodes));
        if pieces.is_none() {
            // The members are gathered again, so what they were counted as here does not count. A
            // placement limit that has refused art goes on refusing it ([`DrawnFrame::cut_short`]).
            restore_generation(generated);
            placement.take_back_unrefused();
            repeaters.take_back();
            nodes.restore_refused(count);
            charged.restore_counts();
        }
        pieces
    };
    let apart = pieces.is_none();
    let members = pieces.unwrap_or_else(|| m.children_over_clipping_path().cloned().collect());
    m.appearance.effects.retain(|e| !is_pathfinder(&e.id));
    *m.children_mut()? = members;
    // The clipping path of a clipping layer was one of the shapes combined, and does not clip the result.
    // It does not clip the members past the budget either ([`combine_members`]).
    if m.clips() {
        m.set_clips(false);
    }
    combine_measured_pieces(doc, &mut m);
    Some(if apart { Err(LeftApart(Box::new(m))) } else { Ok(m) })
}

/// A group or layer whose Pathfinder operation was refused ([`operated`]), without its Pathfinder effects
/// and with its members as they are: the operation around it takes them as those of any other group.
struct LeftApart(Box<Node>);

/// The art that [`operated`] and then the geometry effects of `n` ([`reshaped_art`]) make of it. It fails
/// for a group without geometry effects whose operation was refused, which has no art but its members.
fn operated_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Result<Option<Node>, LeftApart> {
    let bare = crate::reshape::geometry_effects(n).is_empty();
    match operated(doc, n, hook, nodes) {
        None => Ok(reshaped_art(doc, n, hook, nodes)),
        Some(Ok(m)) if bare => Ok(Some(m)),
        Some(Err(apart)) if bare => Err(apart),
        // The operation runs before the geometry effects of its group, as on the canvas.
        Some(Ok(m)) => Ok(reshaped_art(doc, &m, hook, nodes)),
        Some(Err(LeftApart(m))) => Ok(reshaped_art(doc, &m, hook, nodes)),
    }
}

/// `l`, a path or compound path from [`leaves`], as the shape its paint draws: when all its fills and
/// strokes that draw have the same visible geometry effects and those make one shape of them, the
/// effects are applied to its geometry and removed from them. Otherwise (an inset fill in a plain
/// stroke) its fills and strokes draw different shapes around its path: `l` stays as it is, and the
/// shapes the operation leaves keep the effects. So it does with a live-effect plug-in that paints
/// its pieces.
pub(crate) fn shaped_by_paint(doc: Option<&Document>, mut l: Node) -> Node {
    let items = &l.appearance.items;
    let mut painting = items.iter().filter(|i| draws(i));
    let Some(fx) = painting.next().map(item_geometry).filter(|fx| !fx.is_empty()) else { return l };
    if painting.any(|i| item_geometry(i) != fx) || crate::has_painted_effects(&l) {
        return l;
    }
    let Some((path, rule)) = geometry(&l) else { return l };
    let ctx = crate::GeomContext { doc, ..crate::GeomContext::of(&l) };
    let mut shape: Option<PathData> = None;
    let mut shaped = vec![];
    for i in items {
        if !draws(i) {
            shaped.push(i.clone());
            continue;
        }
        let Some((g, item)) = shaped_item(doc, i, (&path, rule), &ctx) else { return l };
        // The same effect can draw another shape for each: Outline Stroke follows a stroke's weight.
        if shape.as_ref().is_some_and(|s| *s != g) {
            return l;
        }
        shape = Some(g);
        shaped.push(item);
    }
    let Some(shape) = shape else { return l };
    if shape.is_empty() && !path.is_empty() {
        let mut emptied = empty_operand(&l);
        if let Some(source) = l.extras().shape_source {
            emptied.extras_mut().shape_source = Some(source);
        }
        return emptied;
    }
    let path = shape;
    l.appearance.items = shaped;
    l.kind = NodeKind::Path { path, rule, live: None, clipping: false, guide: false };
    l
}

/// The geometry `path` with the geometry effects of `item`, a fill or stroke of the object `ctx` is
/// the context of, applied, and `item` without them. Its gradient moves with the outline, its raster
/// effects follow the Transform effects, and a Transform effect scales its stroke and moves its
/// pattern as its options say. An empty path when the effects leave no points. `None` when a
/// Transform makes separate art that one item cannot paint, including copies with their own raster
/// effects, or when separate art requires the context of the object's other appearance items.
fn shaped_item(
    doc: Option<&Document>,
    item: &AppearanceItem,
    (path, rule): (&PathData, FillRule),
    ctx: &crate::GeomContext,
) -> Option<(PathData, AppearanceItem)> {
    let alone = shape_node(NodeId(ctx.seed), path.clone(), rule, Appearance { items: vec![item.clone()], ..Default::default() });
    if crate::has_transform_options(&alone) || crate::has_copied_row_raster(&alone) {
        if (item.is_fill() && item.effects().iter().any(|e| e.visible && e.id == "path.outlineStroke")) || crate::has_plugin_effect(&alone) {
            return None;
        }
        let art = crate::reshape(doc, &alone, None)?;
        let mut pieces = vec![];
        leaves(doc, &art, None, &SymbolNodes::default(), &mut pieces);
        if !path.is_empty() && pieces.iter().all(has_no_points) {
            let mut it = item.clone();
            crate::bake::clear_item_effects(&mut it, ctx.seed);
            return Some((PathData::default(), it));
        }
        let [one] = pieces.as_slice() else { return None };
        let [it] = one.appearance.items.as_slice() else { return None };
        let (g, _) = geometry(one).filter(|_| !crate::has_geometry(it.effects()))?;
        return Some((g, it.clone()));
    }
    let (g, mut it) = crate::bake::apply_item(item, item, path, ctx);
    crate::bake::clear_item_effects(&mut it, ctx.seed);
    Some((g, it))
}

/// `lv`, the [`leaves`] of a member of a Pathfinder operation, each as the shape its paint draws
/// ([`shaped_leaf`]).
fn shaped_leaves(doc: Option<&Document>, lv: Vec<Node>, segments: &mut usize) -> Vec<Node> {
    lv.into_iter().map(|l| shaped_leaf(doc, l, segments)).collect()
}

/// [`shaped_leaves`] of one member. A shape mode (`shape_mode`) makes one shape of them with the paint of
/// the last that still has points, which removes the strokes of the others.
fn shaped_operand(doc: Option<&Document>, lv: Vec<Node>, shape_mode: bool, segments: &mut usize) -> Vec<Node> {
    let end = (shape_mode && crate::PendingRowEffects::on_weightless()).then_some(PaintingEnd::Front);
    from_painting_end(end, lv.into_iter(), |l| shaped_leaf(doc, l, segments), |l| !has_no_points(l))
}

/// `l`, one of [`leaves`], as the shape its paint draws ([`shaped_by_paint`]), with its segments
/// added to `segments`. Once those pass [`PATHFINDER_MAX_SEGMENTS`], the operation does not run and
/// `l` stays as it is.
fn shaped_leaf(doc: Option<&Document>, l: Node, segments: &mut usize) -> Node {
    if *segments > PATHFINDER_MAX_SEGMENTS {
        return l;
    }
    let woven = l.extras().woven.clone();
    let mut l = shaped_by_paint(doc, l);
    *segments += segment_count(&l);
    // The shape is of the same members, also when it is a path made anew.
    if l.extras().woven != woven {
        l.extras_mut().woven = woven;
    }
    l
}

/// The segments of path or compound path `n`, 0 for any other object.
fn segment_count(n: &Node) -> usize {
    match &n.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().map(|sp| sp.segment_count()).sum(),
        NodeKind::Compound { children, .. } => children.iter().map(|c| segment_count(c)).sum(),
        _ => 0,
    }
}

/// Move the opacity and blend mode of every group and layer inside `n` (not `n` itself, and not
/// compound shapes, which take part with their own) onto the objects it holds ([`drawn_in`]) and its
/// own fills and strokes, so that each path of `n` carries the transparency it is drawn with.
fn transparency_into_members(n: &mut Node) {
    let Some(ch) = n.children_mut() else { return };
    for c in ch.iter_mut() {
        if !is_container(c) || c.is_compound_shape() {
            continue;
        }
        let c = Arc::make_mut(c);
        if has_own_paint(c) {
            let (opacity, blend) = (c.opacity, c.blend);
            c.appearance.items.iter_mut().for_each(|i| item_drawn_in(i, opacity, blend));
        }
        transparency_onto_members(c);
        transparency_into_members(c);
    }
}

/// Move the opacity and blend mode of group or layer `n`, and of the groups and layers inside it, onto
/// the objects they hold, however many groups deep: a Pathfinder operation around `n` gives its result
/// the transparency of the objects and not that of the groups between.
pub(crate) fn transparency_onto_objects(n: &mut Node) {
    transparency_onto_members(n);
    transparency_into_members(n);
}

/// Move the opacity and blend mode of group or layer `n` onto its members ([`drawn_in`]). A compound
/// shape takes part with its own.
pub(crate) fn transparency_onto_members(n: &mut Node) {
    if !is_container(n) || n.is_compound_shape() {
        return;
    }
    let (opacity, blend) = (n.opacity, n.blend);
    for c in n.children_mut().into_iter().flatten() {
        drawn_in(Arc::make_mut(c), opacity, blend);
    }
    (n.opacity, n.blend) = (1.0, BlendMode::Normal);
}

/// `n` as the art its visible geometry gives a compound shape or a Pathfinder operation, where that
/// is not its own paths: a live object evaluated (a blend's steps, an envelope's distorted art,
/// type inside it outlined), and a path, compound path, group, compound shape, live object, type or
/// symbol instance with visible geometry effects (such as a warp) reshaped by them, as the renderer
/// draws it. A group or layer with a Pathfinder effect holds the shapes the operation leaves, which
/// its geometry effects then reshape; a Trap effect adds nothing. Type and symbol instances inside
/// the art are given as their art by `hook` (without one, type is outlined and symbol instances stay
/// as they are); [`outline_object`](crate::outline_object) gives a symbol instance its symbol's art. The art
/// keeps the effects of `n` other than its geometry effects and, for a symbol instance, its visible
/// Pathfinder effects ([`vectorcraft_doc::symbol_overrides::art_effects`]). The groups inside it pass
/// their opacity and blend mode to the objects they hold. `None` when `n` is none of these, for a group or
/// layer without geometry effects that draws its members as they are ([`leaves_members_apart`]), for images,
/// for symbol instances without geometry effects, and for one without art from `hook`. A
/// live-effect plug-in that paints its pieces makes a path, a compound shape's area (from the shape's
/// own effect list, without a visible Pathfinder effect there other than Trap), and each path of a
/// group's or symbol's art, a group of its pieces, whose swatches and patterns must be in `doc`
/// (without one, pieces that name one are refused and the path stays as it is).
pub fn shape_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Option<Node> {
    let art = shape_art_with_raised_copies(doc, n, hook, &SymbolArtBudget::default())?;
    Some(without_raised_copies(&art).into_owned())
}

/// A count of the symbol art that several [`shape_art_with_raised_copies`] calls make, toward one limit
/// of [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES) objects.
#[derive(Debug, Default)]
pub struct SymbolArtBudget(SymbolNodes);

impl SymbolArtBudget {
    /// Has some symbol art been left out for passing the limit?
    pub fn spent(&self) -> bool {
        self.0.spent()
    }
}

/// [`shape_art`] with the marked copies of raised members ([`vectorcraft_doc::NodeExtras::raised_copy`]),
/// which are no shapes and tell where a member is raised, and its symbol art counted in `budget`. An
/// empty group in `n` with the mark of an object's art ([`vectorcraft_doc::NodeExtras::drawn_object`])
/// stands for an object that its own effects leave nothing of, and stays empty.
pub fn shape_art_with_raised_copies(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, budget: &SymbolArtBudget) -> Option<Node> {
    let _operand = OperandArt::enter();
    let _marks = MarkRaised::enter();
    shape_art_in(doc, n, hook, &budget.0)
}

/// [`shape_art`], with the symbol art given so far counted in `nodes`. The effects measure the marked
/// copies of raised members as the canvas does, and the art keeps those copies, which tell where a
/// member is raised ([`OwnPaint::raise_copies`]). For [`leaves`] ([`SymbolNodes::for_leaves`]), the groups
/// inside the art keep their opacity and blend mode, which it puts on the paths in them.
fn shape_art_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<Node> {
    shape_art_or_apart(doc, n, hook, nodes).ok().flatten()
}

/// [`shape_art_in`], or what [`operated_art`] fails with.
fn shape_art_or_apart(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Result<Option<Node>, LeftApart> {
    let _paths = crate::reshape::PathShapes::enter();
    let _refused = RefusedScope::enter(doc);
    // Held until the instances left in the art are drawn.
    let total = art_total(n);
    let Some(art) = operated_art(doc, n, hook, nodes)? else { return Ok(None) };
    Ok(Some(finished_art(doc, n, hook, nodes, &art, total)))
}

/// [`shape_art_or_apart`] of `art`, which [`operated_art`] made of `n`: the instances left in it are drawn, and the
/// groups inside it pass on their transparency. `total` is the total of placed art that goes on.
#[inline(never)]
fn finished_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, art: &Node, total: Option<PlacedTotal>) -> Node {
    // The crop marks that copies among the members carry take no part in the operation.
    let mut art = crate::without_carried_marks(art).into_owned();
    // The instances left in the art of a placed document share a total too.
    let _total = total.or_else(PlacedTotal::enter);
    if let Some(h) = hook {
        in_symbol_of(n, || draw_left_instances(doc, &mut art, h, nodes));
    }
    if !nodes.are_for_leaves() {
        transparency_into_members(&mut art);
    }
    art
}

/// [`shape_art_in`] of an object without a Pathfinder operation of its own ([`operated_art`]), before the
/// instances left in the art are drawn and the groups inside it pass on their transparency. The caller
/// holds the total of placed art ([`art_total`]).
fn reshaped_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<Node> {
    let fx = crate::reshape::geometry_effects(n);
    // The geometry effects of a Shaper group work about what it draws, without its original shapes.
    let mut shown = std::borrow::Cow::Borrowed(n);
    if !fx.is_empty() && n.extras().shaper.is_some() {
        drop_shaper_sources(shown.to_mut());
    }
    let combines_letters = n.combines_letters();
    if combines_letters && let Some(effects) = without_trailing_traps(&n.appearance.effects) {
        shown.to_mut().appearance.effects = effects;
    }
    let n: &Node = &shown;
    let marked = |m: &Node| hook.unwrap_or(&crate::outline_text)(m).map(|art| marked_art(art, m));
    let outline: OutlineHook = &marked;
    match &n.kind {
        // The outline supplies the operand even when the effect removes every letter.
        NodeKind::Text(_) if fx.is_empty() && combines_letters => type_art(doc, n, hook?, nodes),
        // A path with a live-effect plug-in that paints its pieces: the group of its pieces, each
        // with its own paints, as the renderer draws it.
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } if !fx.is_empty() => {
            let painted = crate::reshape::has_painted_effects(n).then(|| crate::reshape::reshape(doc, n, None)).flatten();
            Some(painted.unwrap_or_else(|| reshaped(n, n, doc)))
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } if !fx.is_empty() => {
            let (placed, nested, charges) = (PlacedTotal::placed(), crate::bake::nested_counts(), RepeaterCharges::now());
            if let Ok((area, _)) = combined_members(doc, n, hook, nodes) {
                let mut area = area_art(n, area);
                // An empty area adds nothing, whatever a plug-in makes of an empty path.
                if let Some(path) = area.path_data_mut()
                    && (path.is_empty() || !take_drawn_area(n, path))
                {
                    *path = PathData::default();
                    return Some(area);
                }
                // With a plug-in in its own list that paints its pieces, as a path takes part (above). One
                // that only its fills or strokes have stays on them.
                let painted = gives_pieces(n).then(|| own_effects_of_area(n)).and_then(|effects| {
                    let mut path = area.clone();
                    path.appearance = Appearance { effects, ..(*area.appearance).clone() }.into();
                    crate::reshape::reshape(doc, &path, None)
                });
                return Some(painted.unwrap_or_else(|| reshaped(&area, n, doc)));
            }
            // The members are drawn again, so what a refused area made of them does not count.
            charges.take_back();
            PlacedTotal::restore(placed);
            crate::bake::restore_nested(nested);
            let mut shown = std::borrow::Cow::Borrowed(n);
            if n.extras().shaper.is_some() {
                drop_shaper_sources(shown.to_mut());
            }
            // The members' raster effects then follow the group's own Transform effects as well.
            let later = crate::raster::LaterGroups::enter(n);
            let mut m = crate::reshape::outlined_members_with(None, doc, &shown, outline, nodes);
            crate::reshape::restore_clip_appearance(&mut m);
            // The members' own effects run first, as on the canvas.
            three_d::keeping_three_d_members(|| counted_in(nodes, || members_as_drawn(doc, &mut m)));
            drop(later);
            let carry = crate::reshape::reshape_leaves_carrying(&mut m, &fx, &n.appearance.effects, ArtOf::group(n), doc);
            // The group's own fills and strokes follow the effects as its members do.
            if carry.moves(&m.appearance) {
                carry.apply(&mut m.appearance);
            }
            carry.hide_skipped(&mut m.appearance.effects);
            without_geometry_effects(&mut m, n.id.0);
            Some(m)
        }
        // A symbol instance with a warp: its symbol's art placed by the instance, with the type
        // inside it outlined, reshaped as one piece, as the renderer draws it. The fills and strokes
        // of the art then carry the geometry effects of the instance's active fill and stroke. In the
        // art of another symbol, where copies multiply at each level, those that its Transform
        // effects ask for are counted before they are made.
        NodeKind::SymbolInstance { .. } if !fx.is_empty() => {
            // The raster effects in the art then follow the instance's own Transform effects as well.
            let later = crate::raster::LaterGroups::enter(n);
            let marks = MarkedCharacterStrokes::for_instance(n);
            let pending = crate::PendingRowEffects::enter(n);
            let mut art = instance_art(doc, n, hook?, nodes)?;
            crate::reshape::outline_nested_text(doc, &mut art, false);
            three_d::keeping_three_d_members(|| counted_in(nodes, || instance_members_as_drawn(doc, n, &mut art)));
            drop(pending);
            crate::reshape::add_instance_row_effects(doc, n, &mut art);
            MarkedCharacterStrokes::finish(marks, &mut art);
            drop(later);
            let nested = SHOWN.with_borrow(|shown| !shown.is_empty());
            let copied = nested.then(|| {
                let count = art.count_with_masks() as u64;
                let copied = crate::reshape::copied_art_nodes(n, &art, count);
                nodes.charge_count(copied.saturating_sub(count));
                copied
            });
            if nested && nodes.spent() {
                return None;
            }
            let carry = crate::reshape::reshape_leaves_carrying(&mut art, &fx, &n.appearance.effects, ArtOf::MEMBERS, doc);
            crate::reshape::transform_items_on_plane(&mut art, n, doc);
            if let Some(copied) = copied {
                nodes.charge_count((art.count_with_masks() as u64).saturating_sub(copied));
            }
            crate::reshape::project_onto_plane(&mut art, n, doc);
            // The art's own fills and strokes follow the effects as its members do.
            if carry.moves(&art.appearance) {
                carry.apply(&mut art.appearance);
            }
            (art.opacity, art.blend, art.isolate) = (n.opacity, n.blend, n.isolate);
            // The effects left out are known by their places in `n`'s whole list.
            art.appearance.effects = n.appearance.effects.clone();
            carry.hide_skipped(&mut art.appearance.effects);
            vectorcraft_doc::symbol_overrides::drop_instance_pathfinder(n, &mut art.appearance.effects);
            without_geometry_effects(&mut art, n.id.0);
            Some(art)
        }
        NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => None,
        // An Intertwine without geometry effects takes part as its members ([`leaves_inside`]).
        NodeKind::Intertwine { .. } if fx.is_empty() => None,
        _ if crate::needs_outline(n) && (vectorcraft_doc::live::is_live(n) || !fx.is_empty()) => {
            crate::reshape::as_art_with(None, doc, n, None, outline, nodes)
        }
        _ => None,
    }
}

/// `src`, a path, compound path or compound shape's area, as one path reshaped by the visible
/// geometry effects of `n`, without those effects. The swatches and patterns a live-effect plug-in
/// that paints its pieces names are looked up in `doc`.
fn reshaped(src: &Node, n: &Node, doc: Option<&Document>) -> Node {
    let mut m = src.clone();
    if let Some((path, rule)) = geometry(src) {
        let bounds = path.bounds().unwrap_or_default();
        let (g, carry) =
            crate::apply_geometry_carrying(&n.appearance.effects, &path, bounds, &crate::GeomContext { doc, ..crate::GeomContext::of(n) });
        m.kind = NodeKind::Path { path: g, rule, live: None, clipping: false, guide: false };
        // A fill that paints only the closed subpaths goes by those the path had before its effects.
        if geometry(n).is_some() {
            crate::keep_parts(n, &mut m, doc);
        }
        // Its gradients move with the outline, as the canvas paints them.
        if carry.moves(&m.appearance) {
            carry.apply(&mut m.appearance);
        }
        // So do the raster effects of its fills and strokes, by `n`'s Transform effects
        // ([`crate::follow_items`]) that moved the outline.
        let mut owner = std::borrow::Cow::Borrowed(n.appearance.effects.as_slice());
        if carry.skipped() {
            carry.hide_skipped(owner.to_mut());
            if m.appearance.effects == n.appearance.effects {
                let mut ap = (*m.appearance).clone();
                ap.effects = owner.to_vec();
                m.appearance = ap.into();
            }
        }
        crate::raster::follow_items_of(&mut m, &owner, n.id.0);
    }
    without_geometry_effects(&mut m, n.id.0);
    m
}

/// Leave `n`, the art of the object `seed` names with that object's effects applied to it, its other
/// effects ([`crate::without_geometry`]).
fn without_geometry_effects(n: &mut Node, seed: u64) {
    if n.appearance.effects.iter().any(|e| crate::is_geometry(&e.id)) {
        let mut ap = (*n.appearance).clone();
        ap.effects = crate::raster::without_geometry(&ap.effects, seed);
        n.appearance = ap.into();
    }
}

fn geometry(n: &Node) -> Option<(PathData, FillRule)> {
    match &n.kind {
        NodeKind::Path { path, rule, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            Some((PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect()), *rule))
        }
        _ => None,
    }
}

/// Does a visible fill of `n` paint its open subpaths too, and not only its closed ones?
fn fills_open_subpaths(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| i.is_fill() && paints(i) && !open_fills::fills_only_closed(i))
}

/// The [`geometry`] of leaf `l` as an operand of `op`. Divide cuts along open subpaths, so those that a
/// fill gives an area are closed for it ([`close_filled`]). The other operations close them all themselves.
/// The flag says whether `l` is closed for Divide alone ([`close_for_divide`]).
fn operand_geometry(op: PathfinderOp, l: &Node) -> Option<(PathData, FillRule, bool)> {
    let (mut path, rule) = geometry(l)?;
    let closed_by_operation = op == PathfinderOp::Divide && fills_open_subpaths(l) && close_for_divide(&mut path, rule);
    Some((path, rule, closed_by_operation))
}

/// [`close_filled`] of the shape `path` of a leaf. Whether that closes a contour of a leaf without any closed
/// contours of its own, which the fills that paint only closed contours then leave unpainted
/// ([`discard_closed_fills`]).
fn close_for_divide(path: &mut PathData, rule: FillRule) -> bool {
    let has_closed = |path: &PathData| path.subpaths.iter().any(|sp| sp.closed);
    let had_closed = has_closed(path);
    close_filled(path, rule);
    !had_closed && has_closed(path)
}

/// Keep fills that paint only closed contours off a leaf closed solely by the operation.
fn discard_closed_fills(l: &mut Node, closed_by_operation: bool) {
    if closed_by_operation {
        l.appearance.items.retain(|i| !open_fills::fills_only_closed(i));
    }
}

/// Do the `leaves` that `op` takes stay within [`PATHFINDER_MAX_SEGMENTS`] with the edges that
/// [`operand_geometry`] can add to close them? Past it Divide would leave out its cutting lines.
fn closing_edges_fit<'a>(op: PathfinderOp, leaves: impl Iterator<Item = &'a Node> + Clone) -> bool {
    if op != PathfinderOp::Divide {
        return true;
    }
    let segments = |path: &PathData| path.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>();
    let open = |path: &PathData| path.subpaths.iter().filter(|sp| !sp.closed).count();
    // The paths are only measured when an edge for each open subpath would pass the limit.
    let most: usize = leaves.clone().filter_map(geometry).map(|(path, _)| segments(&path) + open(&path)).sum();
    most <= PATHFINDER_MAX_SEGMENTS
        || leaves.filter_map(|l| operand_geometry(op, l)).map(|(path, ..)| segments(&path)).sum::<usize>() <= PATHFINDER_MAX_SEGMENTS
}

/// Check an empty Divide result for refusal. Open paths use Divide's cutting map at the effect's
/// precision. Closed paths use the boolean probe.
fn refused_divide(op: PathfinderOp, shapes: &[po::Shape], faces: &[po::Shape], precision: f64) -> bool {
    if op != PathfinderOp::Divide || faces.iter().any(|f| !f.path.is_empty()) {
        return false;
    }
    if po::has_open_path(shapes) {
        return po::try_pathfinder_with(op, shapes, precision).is_err();
    }
    let paths: Vec<(&PathData, FillRule)> = shapes.iter().map(|s| (&s.path, s.rule)).collect();
    matches!(po::try_boolean_n(&paths, |_| false), Err(po::PathOpsError::TooComplex))
}

/// The operation that combines a compound shape's member in `mode` with the area below it.
fn shape_op(mode: ShapeMode) -> po::BoolOp {
    match mode {
        ShapeMode::Add => po::BoolOp::Union,
        ShapeMode::Subtract => po::BoolOp::Difference,
        ShapeMode::Intersect => po::BoolOp::Intersect,
        ShapeMode::Exclude => po::BoolOp::Xor,
    }
}

/// The area compound shape `n` draws: each visible member's shape (a group's leaves together, type
/// as its outlines through `hook`, open paths closed) combined with the area of the members below
/// it by the member's shape mode; the backmost member starts the area. `None` when `n` is not a
/// compound shape, its members are past a live Pathfinder's budget ([`PATHFINDER_MAX_SEGMENTS`],
/// [`PATHFINDER_MAX_OVERLAPS`], [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES)), combining
/// them takes more steps than a check of a 3D effect has left ([`spend_union_work`]), or the path
/// operations refuse to combine them.
pub fn compound_shape_area(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Option<PathData> {
    let charges = RepeaterCharges::now();
    // The caller takes the members as they are, or evaluates them again.
    compound_shape_area_in(doc, n, hook, &SymbolNodes::default()).inspect_err(|_| charges.take_back()).ok()
}

thread_local! {
    /// Whether the path operations found the members too complex to combine in the last compound shape
    /// whose gathered members gave no area ([`combined_members`]).
    static AREA_TOO_COMPLEX: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Is `n` a compound shape without an area ([`compound_shape_area`]) because its members' edges cross
/// too often for the path operations? `false` for one past a live Pathfinder's budget, whose members
/// an operation can still take one by one.
pub fn compound_shape_too_complex(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> bool {
    AREA_TOO_COMPLEX.set(false);
    // The compound shapes in `n` are combined before `n`, so the answer for `n` is the last one.
    compound_shape_area(doc, n, hook).is_none() && AREA_TOO_COMPLEX.get()
}

/// [`compound_shape_area`], with the symbol art given so far counted in `nodes`. Where that gives
/// `None`, this gives what [`leaves`] gives for the members one after another, without the paths of a
/// member that takes no part because they have no points, which the caller then uses or takes the
/// charges for back ([`RepeaterCharges::take_back`]). It gives nothing, and charges nothing, where the
/// members were not all gathered here as they take part: for an object that is not a compound shape, for
/// one refused before ([`refused_before`]), once the steps left for 3D geometry are spent
/// ([`spend_geometry_work`]), once `nodes` has refused symbol art, which it then does for all the
/// members, and for a Shaper group, whose original shapes take no part.
fn compound_shape_area_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Result<PathData, Option<Vec<Node>>> {
    combined_members(doc, n, hook, nodes).map(|(area, _)| area)
}

/// [`compound_shape_area`] with the art [`member_art`] gives, for a caller with a limit on its work: its
/// members take at most `room` objects of symbol art, and a symbol of more is not placed. With the area,
/// how many objects of symbol art and shapes were made for it. `None` also when the members can't be
/// combined, or when placing the art or combining them takes more steps than are left for 3D geometry.
pub(crate) fn compound_shape_area_within(doc: Option<&Document>, n: &Node, room: usize) -> Option<(PathData, usize)> {
    let nodes = SymbolNodes::default();
    nodes.restart_with(room as u64);
    let before = nodes.left();
    // Charging a count past the room marks it spent, which refuses the whole area.
    let fits = |count: u64| count <= nodes.left() || nodes.charge_count(count);
    let hook = |m: &Node| {
        let refuse = || {
            nodes.charge_count(u64::MAX);
            None
        };
        if !crate::solids::spend_symbol_anchors(doc, m) {
            return refuse();
        }
        let placed = member_art_within(doc, m, Some(&fits))?;
        if crate::solids::spend_sliced_anchors(doc, m, &placed) { Some(placed) } else { refuse() }
    };
    if !spend_inline_anchors(doc, n) {
        return None;
    }
    let charges = RepeaterCharges::now();
    let (area, shapes) = combined_members(doc, n, Some(&hook), &nodes).inspect_err(|_| charges.take_back()).ok()?;
    let placed = usize::try_from(before.saturating_sub(nodes.left())).unwrap_or(usize::MAX);
    Some((area, placed.saturating_add(shapes)))
}

/// Count the anchors of the inline graphics that [`type_art`] places for the type in `n` among the steps left
/// for 3D geometry. `false` when they do not fit. Those of hidden type and of type in a clipping path are not
/// placed, and neither are those that the layout hides, so they count nothing.
fn spend_inline_anchors(doc: Option<&Document>, n: &Node) -> bool {
    if makes_region() || adds_no_shape(n) {
        return true;
    }
    match &n.kind {
        NodeKind::Text(t) => {
            let placed = doc.map(|doc| placed_graphics(doc, t)).unwrap_or_default();
            placed.iter().all(|symbol| crate::solids::spend_art_anchors(doc, symbol))
        }
        _ => art_members(n).all(|c| spend_inline_anchors(doc, c)),
    }
}

/// The area of [`compound_shape_area_in`] and how many shapes its members gave, or what that gives
/// without an area. Members that the path operations refuse to combine give no area, as members past
/// the budget do, and an evaluation that requires whole effects fails ([`crate::try_whole_effects`]).
fn combined_members(
    doc: Option<&Document>,
    n: &Node,
    hook: Option<OutlineHook>,
    nodes: &SymbolNodes,
) -> Result<(PathData, usize), Option<Vec<Node>>> {
    let _refused = RefusedScope::enter(doc);
    let Some(children) = n.children().filter(|_| n.is_compound_shape() && !nodes.spent()) else { return Err(None) };
    // Once the steps for 3D geometry are spent no members are combined, so none are gathered for it.
    if refused_before(n, None, hook.is_some(), nodes) || !spend_geometry_work(0) {
        return Err(None);
    }
    let (counted, charges) = (CountedArt::now(nodes), RepeaterCharges::now());
    // The area has the paint of the compound shape and none of the members' strokes.
    let _removed = crate::PendingRowEffects::strokes_removed();
    let mut all: Vec<Node> = vec![];
    // Each member that has a shape: its operation and how many of the leaves are its.
    let mut members: Vec<(po::BoolOp, usize)> = vec![];
    for c in children {
        let (before, refusals) = (all.len(), generation_refusals());
        leaves(doc, c, hook, nodes, &mut all);
        // A member that only gives paths without points takes no part ([`takes_part`]). A compound shape whose
        // members leave no area has points, and takes part without area. `leaves` has counted the member's
        // symbol art in `nodes` and charged a placement for it: the count here only bounds the look at it.
        // Once `nodes` is spent, no area is made and nothing more is looked at.
        let own = SymbolNodes::default();
        let supplies = || nodes.spent() || has_visible_geometry(doc, c, hook, &own, false);
        if all.iter().skip(before).all(|l| has_no_points(l) && !is_empty_operand(l)) && !without_second_charge(refusals, supplies) {
            all.truncate(before);
        } else {
            members.push((shape_op(c.extras().shape_mode), all.len() - before));
        }
    }
    let refused = |all: Vec<Node>, too_complex: bool| {
        AREA_TOO_COMPLEX.set(too_complex);
        note_refused(n, PastBudget::Area, hook.is_some(), nodes, counted);
        if nodes.spent() || n.extras().shaper.is_some() {
            charges.take_back();
            return Err(None);
        }
        Err(Some(all))
    };
    if nodes.spent() || !within_budget(&all) || !spend_leaves(&all, &[]) {
        return refused(all, false);
    }
    if all.is_empty() {
        return Ok((PathData::default(), 0));
    }
    let mut parts: Vec<(PathData, FillRule)> = all.iter().map(|l| geometry(l).unwrap_or_default()).collect();
    // Combine the original leaves if gap closing stops, and report the effect as incomplete.
    if close_member_gaps(&members, &mut parts).is_err() {
        crate::note_incomplete_effect();
    }
    match member_area(&members, &parts) {
        Ok(area) => Ok((area, all.len())),
        Err(e) => {
            crate::note_incomplete_effect();
            refused(all, matches!(e, po::PathOpsError::TooComplex))
        }
    }
}

/// The area that `members`, back to front, make of their leaves `parts`. Each has its operation, which the
/// backmost one does not use, and how many of the leaves are its.
fn member_area(members: &[(po::BoolOp, usize)], parts: &[(PathData, FillRule)]) -> Result<PathData, po::PathOpsError> {
    let refs: Vec<(&PathData, FillRule)> = parts.iter().map(|(p, r)| (p, *r)).collect();
    let covers = |inside: &[usize]| {
        let (mut start, mut area) = (0, false);
        for (k, (op, count)) in members.iter().enumerate() {
            // `inside` is ascending: the first leaf at or after `start` tells whether one of this member's is in it.
            let here = inside.get(inside.partition_point(|&i| i < start)).is_some_and(|&i| i < start + count);
            start += count;
            area = if k == 0 { here } else { op.apply(area, here) };
        }
        area
    };
    po::try_boolean_n(&refs, covers)
}

/// Close thin gaps between added or excluded leaves and the art behind them, using the remaining area
/// after a cut. Keep the original leaves if the search stops. Areas use at most
/// [`PATHFINDER_MAX_SEGMENTS`] segments in total. Past that, it is an error
/// only when one of the leaves that are left may have a gap ([`may_leave_gaps`]).
fn close_member_gaps(members: &[(po::BoolOp, usize)], parts: &mut [(PathData, FillRule)]) -> Result<(), TooManyEdges> {
    let leaves = |members: &[(po::BoolOp, usize)]| members.iter().map(|(_, count)| count).sum::<usize>();
    let mut segments_left = PATHFINDER_MAX_SEGMENTS;
    let mut so_far: Vec<(po::BoolOp, usize)> = vec![];
    let mut behind: Vec<(PathData, FillRule)> = vec![];
    let mut rest = &*parts;
    let mut closed = vec![];
    // Each run is a member that cuts, or the backmost one, and those in front of it that are added or excluded.
    for run in members.chunk_by(|_, (op, _)| matches!(op, po::BoolOp::Union | po::BoolOp::Xor)) {
        let (cut, joined) = run.split_at(usize::from(!so_far.is_empty()));
        let (cutting, touching);
        (cutting, rest) = rest.split_at(leaves(cut));
        (touching, rest) = rest.split_at(leaves(joined));
        so_far.extend(cut);
        behind.extend_from_slice(cutting);
        if joined.is_empty() {
            continue;
        }
        if !cut.is_empty() {
            let segments = behind.iter().flat_map(|(p, _)| &p.subpaths).map(|sp| sp.segment_count()).sum();
            let Some(left) = segments_left.checked_sub(segments) else {
                // One look at all the leaves from here on.
                let from = parts.len() - rest.len() - touching.len();
                let joins = members.iter().flat_map(|(op, count)| std::iter::repeat_n(matches!(op, po::BoolOp::Union | po::BoolOp::Xor), *count));
                let joined: Vec<bool> = joins.enumerate().map(|(i, joins)| joins && i >= from).collect();
                if may_leave_gaps(parts, &joined, po::DEFAULT_PRECISION)? {
                    return Err(TooManyEdges);
                }
                break;
            };
            segments_left = left;
            if !spend_union_work(&behind.iter().map(|(p, _)| p).collect::<Vec<_>>()) {
                return Err(TooManyEdges);
            }
            let area = member_area(&so_far, &behind).map_err(|_| TooManyEdges)?;
            (so_far, behind) = (vec![(po::BoolOp::Union, 1)], vec![(area, FillRule::NonZero)]);
        }
        let first = behind.len();
        let start = parts.len() - rest.len() - touching.len();
        so_far.extend(joined);
        behind.extend_from_slice(touching);
        let refs: Vec<(&PathData, FillRule)> = behind.iter().map(|(p, r)| (p, *r)).collect();
        for (i, path) in close_gaps(&refs, po::DEFAULT_PRECISION)? {
            if let Some(k) = i.checked_sub(first) {
                closed.push((start + k, path.clone()));
            }
            behind[i].0 = path;
        }
    }
    for (i, path) in closed {
        parts[i].0 = path;
    }
    Ok(())
}

/// Compound shape `n` as one path of its area ([`compound_shape_area`]) with its appearance,
/// opacity, blend mode and Isolate Blending: how it takes part in a Pathfinder operation.
pub fn compound_shape_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Option<Node> {
    Some(area_art(n, compound_shape_area(doc, n, hook)?))
}

/// `area`, that of compound shape `n`, as one path with its appearance, opacity and blend mode.
fn area_art(n: &Node, area: PathData) -> Node {
    let mut art = Node::path(n.id, area, Appearance { items: n.appearance.items.clone(), ..Default::default() });
    (art.opacity, art.blend, art.isolate) = (n.opacity, n.blend, n.isolate);
    art
}

/// A compound shape, or a group or layer with Pathfinder effects, past the budget of a live
/// Pathfinder, with what its answer depends on.
struct RefusedShape {
    members: Vec<Arc<Node>>,
    past: PastBudget,
    /// Were type and symbol instances given as art?
    hooked: bool,
    /// Was it found while art was drawn ([`RefusedScope::enter_drawing`])?
    drawing: bool,
    /// Was it in the art that an envelope maps ([`SymbolNodes::in_envelope`])?
    in_envelope: bool,
    /// Was it part of a clipping path, to which symbol instances add nothing ([`instances_stay`])?
    in_region: bool,
    /// The symbols around it ([`SHOWN`]).
    around: Vec<String>,
    /// The art counted before its members were gathered.
    counted: CountedArt,
    /// Did its symbol art pass [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES)?
    spent: bool,
    /// Had a limit stopped the drawing of members by then ([`DrawnFrame::cut_short`])?
    cut_short: bool,
    /// How many [`members_as_drawn`] calls were running when members nested too deep were left as they
    /// are, and 0 when none were.
    frames: usize,
}

/// What of a [`RefusedShape`] is past the budget.
enum PastBudget {
    /// The shapes that the area of a compound shape is made of, or the path operations refuse to combine
    /// them ([`combined_members`]).
    Area,
    /// The members of a group or layer as the first of its Pathfinder effects takes them in, whichever
    /// that is.
    Members,
    /// What a later one of these effects of a group or layer takes in, and whether that had a visible
    /// fill of its own, which keeps unpainted pieces.
    Later(Vec<Effect>, bool),
}

impl PastBudget {
    /// Is the area of `n` past the budget, or with `effects`, the result of those?
    fn stops(&self, n: &Node, effects: Option<&[Effect]>) -> bool {
        match (self, effects) {
            (Self::Area, None) | (Self::Members, Some(_)) => true,
            (Self::Later(list, own_fill), Some(effects)) => list == effects && *own_fill == has_visible_fill(n),
            _ => false,
        }
    }
}

/// How much of the room for symbol art is taken at one moment, and how the 3D effects of members are
/// drawn then.
#[derive(Clone, Copy)]
struct CountedArt {
    /// Counted in the [`SymbolNodes`] of the operation.
    nodes: u64,
    /// How many refused operations had their room in these [`SymbolNodes`] back ([`SymbolNodes::given_back`]).
    given_back: u32,
    /// Counted by the [`members_as_drawn`] calls around it ([`DrawnPlaced::around`]).
    placed: u64,
    /// How many [`members_as_drawn`] calls had been refused by then ([`FRAMES_REFUSED`]).
    frames_refused: u64,
    /// How the 3D effects of members were drawn ([`with_three_d_members_drawn`]).
    three_d: three_d::MembersArt,
}

impl CountedArt {
    fn now(nodes: &SymbolNodes) -> Self {
        Self {
            nodes: crate::SYMBOL_ART_MAX_NODES.saturating_sub(nodes.left()),
            given_back: nodes.given_back(),
            placed: DrawnPlaced::around(),
            frames_refused: FRAMES_REFUSED.get(),
            three_d: three_d::MembersArt::now(),
        }
    }

    /// Is a shape refused with `self` counted refused with `now` counted too? One whose symbol art did
    /// not fit (`spent`) is when no more room is left now and no more operations can get theirs back. A
    /// total that is past the limit leaves symbol art out without refusing the shape ([`counted_in`]), so
    /// it needs an answer found with one. The 3D art of members can have more shapes than the members, so
    /// it needs one found with the same art.
    fn refuses(self, now: Self, spent: bool) -> bool {
        self.three_d == now.three_d
            && (now.placed != u64::MAX || self.placed == u64::MAX)
            && (!spent || self.nodes <= now.nodes && self.given_back <= now.given_back && self.placed <= now.placed)
    }
}

/// The [`RefusedShape`]s of one evaluation with `doc`, by their [`refused_key`].
pub(crate) struct RefusedShapes {
    doc: Option<*const Document>,
    /// Is art being drawn now ([`RefusedScope::enter_drawing`])?
    drawing: bool,
    shapes: HashMap<RefusedKey, Vec<RefusedShape>>,
}

thread_local! {
    /// The shapes past the budget found by the evaluation that is running ([`RefusedScope`]).
    static REFUSED: RefCell<Option<RefusedShapes>> = const { RefCell::new(None) };
}

/// Until it is dropped, a shape found past the budget is not gathered again to find the same
/// ([`refused_before`]). The members of such a shape are evaluated once more, for their art, and what is
/// nested in them would be gathered twice at each level without this.
pub(crate) enum RefusedScope {
    /// An evaluation of its own, and the one around it, which goes on after it.
    Own(Option<RefusedShapes>),
    /// A part of the evaluation that is running, and whether that was drawing before it.
    Part { drawing: bool },
}

impl RefusedScope {
    /// Start an evaluation with `doc`, or go on with the one running when it has the same document.
    fn enter(doc: Option<&Document>) -> Self {
        Self::enter_as(doc, false)
    }

    /// [`Self::enter`] to draw art: type and symbol instances are then given as [`crate::outline_object`]
    /// gives them, which the hook of the caller of [`member_leaves`] and the like can do in another way.
    fn enter_drawing(doc: Option<&Document>) -> Self {
        Self::enter_as(doc, true)
    }

    fn enter_as(doc: Option<&Document>, drawing: bool) -> Self {
        let part = REFUSED.with_borrow_mut(|refused| {
            let running = refused.as_mut().filter(|r| r.doc == doc.map(std::ptr::from_ref))?;
            let before = running.drawing;
            running.drawing |= drawing;
            Some(Self::Part { drawing: before })
        });
        part.unwrap_or_else(|| Self::start(doc, drawing))
    }

    fn start(doc: Option<&Document>, drawing: bool) -> Self {
        Self::Own(REFUSED.replace(Some(RefusedShapes { doc: doc.map(std::ptr::from_ref), drawing, shapes: HashMap::new() })))
    }

    /// Start an evaluation without a document and with an outline hook of its own, also inside another.
    pub(crate) fn with_own_hook() -> Self {
        Self::start(None, false)
    }
}

impl Drop for RefusedScope {
    fn drop(&mut self) {
        match self {
            Self::Own(outer) => drop(REFUSED.replace(outer.take())),
            Self::Part { drawing } => REFUSED.with_borrow_mut(|refused| {
                if let Some(running) = refused {
                    running.drawing = *drawing;
                }
            }),
        }
    }
}

/// The key of a shape in [`RefusedShapes`]: its id, how many objects it holds and a hash of where they lie.
/// The hash tells apart the placements of a symbol, whose art keeps its ids.
type RefusedKey = (NodeId, usize, u64);

/// The key of `n` in [`RefusedShapes`]. Shapes with the same members have the same one.
fn refused_key(n: &Node) -> RefusedKey {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    // Adding zero makes -0 the 0 that it equals.
    let mut place = |at: &[f64]| at.iter().for_each(|v| hash.write_u64((v + 0.0).to_bits()));
    let mut objects = 0;
    n.walk(&mut |c| {
        objects += 1;
        match &c.kind {
            NodeKind::SymbolInstance { xf, .. } => place(&xf.as_coeffs()),
            NodeKind::Text(t) => place(&t.xf.as_coeffs()),
            _ => {
                let anchors = c.path_data().and_then(|path| path.subpaths.first()).map(|s| (s.anchors.first(), s.anchors.last()));
                if let Some((Some(first), Some(last))) = anchors {
                    place(&[first.p.x, first.p.y, last.p.x, last.p.y]);
                }
            }
        }
    });
    (n.id, objects, hash.finish())
}

/// Did the evaluation that is running find `n`, with the same members, past the budget already: its area
/// as a compound shape, or with `effects`, the result of its Pathfinder effects? Counts in `nodes` that
/// its symbol art passed the limit, as gathering its members does. An answer found where a limit can
/// have left members without their own effects does not count where they still get them
/// ([`DrawnFrame::cut_short`], [`RefusedShape::frames`]).
fn refused_before(n: &Node, effects: Option<&[Effect]>, hooked: bool, nodes: &SymbolNodes) -> bool {
    let found = REFUSED.with_borrow(|refused| {
        let RefusedShapes { drawing, shapes, .. } = refused.as_ref().filter(|r| !r.shapes.is_empty())?;
        let members = n.children()?;
        let counted = CountedArt::now(nodes);
        let same = |r: &&RefusedShape| {
            r.counted.refuses(counted, r.spent)
                && (!r.cut_short || DrawnFrame::cut_short())
                && r.frames <= DRAWN.get().0
                && r.past.stops(n, effects)
                && (r.hooked, r.drawing) == (hooked, *drawing)
                && (r.in_envelope, r.in_region) == (nodes.in_envelope(), instances_stay())
                && SHOWN.with_borrow(|shown| r.around == *shown)
                && r.members == *members
        };
        shapes.get(&refused_key(n))?.iter().find(same).map(|r| (r.spent, r.frames > 0))
    });
    let Some((spent, too_deep)) = found else { return false };
    if spent {
        nodes.charge_count(u64::MAX);
    }
    if too_deep {
        // What is gathered with this answer depends on the depth too.
        FRAMES_REFUSED.set(FRAMES_REFUSED.get().saturating_add(1));
    }
    true
}

/// Keep `n` for [`refused_before`], with `past` past the budget. `nodes` counted the symbol art of its
/// members, starting with `counted`. Once the steps left for 3D geometry are spent
/// ([`spend_geometry_work`]) nothing is kept: they can have refused `n` or changed what its members gave,
/// and an evaluation inside this one can run without that limit.
fn note_refused(n: &Node, past: PastBudget, hooked: bool, nodes: &SymbolNodes, counted: CountedArt) {
    if !spend_geometry_work(0) {
        return;
    }
    let Some(members) = n.children().cloned() else { return };
    let shape = RefusedShape {
        members,
        past,
        hooked,
        drawing: false,
        in_envelope: nodes.in_envelope(),
        in_region: instances_stay(),
        around: SHOWN.with_borrow(Vec::clone),
        counted,
        spent: nodes.spent(),
        cut_short: DrawnFrame::cut_short(),
        frames: if FRAMES_REFUSED.get() == counted.frames_refused { 0 } else { DRAWN.get().0 },
    };
    REFUSED.with_borrow_mut(|refused| {
        if let Some(refused) = refused {
            let drawing = refused.drawing;
            refused.shapes.entry(refused_key(n)).or_default().push(RefusedShape { drawing, ..shape });
        }
    });
}

#[cfg(test)]
thread_local! {
    /// How many objects [`leaves`], [`members_as_drawn`], [`has_visible_geometry`] and
    /// [`holds_operation`] have looked at on this thread.
    static OBJECTS_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The shapes that [`item_art`] has painted on this thread, one for each fill or stroke.
    pub(crate) static SHAPES_PAINTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

thread_local! {
    /// Is the art being made what an object takes part in a Pathfinder operation or a compound shape
    /// as ([`OperandArt`])?
    static OPERAND_ART: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// Is the art being made what a 3D effect around it builds from ([`SolidShapes`])?
    static SOLID_SHAPES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Until it is dropped, [`members_as_drawn`] gives a compound shape as the one path it takes part in
/// an operation as ([`compound_shape_operand`]), not as the art it draws. [`leaves`] and [`shape_art`]
/// hold it for all the art they make, the inline graphics of type and the live objects in a symbol
/// included. The art of an opacity mask is no operand ([`as_painted`]). Neither of them holds the shapes
/// of a solid ([`SolidShapes`]).
struct OperandArt {
    operand: bool,
    solid: bool,
}

impl OperandArt {
    fn enter() -> Self {
        Self { operand: OPERAND_ART.replace(true), solid: SOLID_SHAPES.replace(false) }
    }

    /// The other way round: until it is dropped, a compound shape is given as the art it draws.
    fn leave() -> Self {
        Self { operand: OPERAND_ART.replace(false), solid: SOLID_SHAPES.replace(false) }
    }
}

impl Drop for OperandArt {
    fn drop(&mut self) {
        OPERAND_ART.set(self.operand);
        SOLID_SHAPES.set(self.solid);
    }
}

/// Until it is dropped, [`members_as_drawn`] gives the shapes that a 3D effect around them builds from.
/// That effect builds from each object once, in all its fills and strokes and without the geometry effects
/// on those, and builds nothing from the own fills and strokes of a group. So a path stays one path under
/// its own effects ([`crate::reshape::own_effects_art`]), and the effects of a group or layer make no art
/// of its fills and strokes ([`evaluate_for_solid`]). The fills and strokes stay on their object with the
/// effects they have, and draw where no solid can be built. A compound shape with paint of its own is the
/// one path of its area ([`compound_shape_operand`]).
struct SolidShapes(bool);

impl SolidShapes {
    fn enter() -> Self {
        Self(SOLID_SHAPES.replace(true))
    }

    /// The other way round: until it is dropped, members are given as the art they draw.
    fn leave() -> Self {
        Self(SOLID_SHAPES.replace(false))
    }
}

impl Drop for SolidShapes {
    fn drop(&mut self) {
        SOLID_SHAPES.set(self.0);
    }
}

/// What `make` makes as the shapes of a solid ([`SolidShapes`]).
pub(crate) fn in_solid_shapes<R>(make: impl FnOnce() -> R) -> R {
    let _shapes = SolidShapes::enter();
    make()
}

/// Is the art being made what a 3D effect around it builds from ([`SolidShapes`])?
pub(crate) fn makes_solid_shapes() -> bool {
    SOLID_SHAPES.get()
}

/// Do the distorted images in the art being made stay images? They do in what an object takes part in a
/// Pathfinder operation or a compound shape as, where an image adds nothing. In a clipping path they
/// are drawn as paths, which are part of the region ([`makes_region`]).
pub(crate) fn keeps_distorted_images() -> bool {
    OPERAND_ART.get() && !makes_region()
}

/// The effects in compound shape `n`'s own list for the path of its area to take part with, each at
/// its place in the list, by which a deferred live-effect plug-in is listed. The Pathfinder effects
/// are hidden: the area takes part as one path, which they do not divide or combine.
fn own_effects_of_area(n: &Node) -> Vec<vectorcraft_doc::Effect> {
    let mut effects = n.appearance.effects.clone();
    for e in effects.iter_mut().filter(|e| is_pathfinder(&e.id)) {
        e.visible = false;
    }
    effects
}

/// Does compound shape `n` take part as the pieces that a live-effect plug-in in its own effect list
/// paints ([`crate::reshape::paints_pieces`])? A Pathfinder effect that replaces members limits the
/// plug-in to reshaping the path of its area.
fn gives_pieces(n: &Node) -> bool {
    let effects = &n.appearance.effects;
    crate::reshape::paints_pieces(effects) && !effects.iter().any(replaces_members)
}

/// The members take part in place of the compound shape's area, so operations that change it are left out.
fn note_left_out_operations(n: &Node) {
    if n.is_compound_shape() && n.appearance.effects.iter().any(replaces_members) {
        crate::note_incomplete_effect();
    }
}

/// Make `path`, the area of compound shape `n`, the area that `n` draws with the visible Pathfinder
/// effects in its own list. False, with `path` as it was, when they leave nothing of it, as Crop does,
/// and Divide with Remove Unpainted Artwork when the shape has no fill: the compound shape then draws
/// nothing and takes part without an area. Outline leaves the open outlines of the area, and a fill that
/// paints open paths fills each of them, so a hole in the area is filled too. Without such a fill it is
/// the area that Outline took. Past the budget of the effects it is the whole area, and the evaluation
/// is incomplete.
fn take_drawn_area(n: &Node, path: &mut PathData) -> bool {
    if !n.appearance.effects.iter().any(replaces_members) {
        return true;
    }
    let mut shape = n.clone();
    shape.kind = NodeKind::Group { children: vec![Arc::new(Node::path(n.id, path.clone(), Appearance::default()))], clip: false };
    // Traps are laid over the area and are no part of it.
    shape.appearance.effects.retain(|e| e.id != crate::trap::TRAP);
    let Some(left) = pathfinder_children(None, &shape, None) else { return true };
    if left.is_empty() {
        return false;
    }
    let fills_open = fills_open_subpaths(n);
    let closed = |p: &PathData| p.subpaths.iter().all(|sp| sp.closed);
    let mut parts: Vec<(PathData, FillRule)> = left.iter().filter_map(|l| geometry(l)).filter(|(p, _)| fills_open || closed(p)).collect();
    if parts.is_empty() {
        // Only the outlines are left: the area is the one before the last Outline.
        let effects = &mut shape.appearance.effects;
        let Some(last) = effects.iter().rposition(|e| e.visible && op_of(&e.id) == Some(PathfinderOp::Outline)) else { return true };
        effects.truncate(last);
        return take_drawn_area(&shape, path);
    }
    if let [(part, FillRule::NonZero)] = parts.as_mut_slice()
        && closed(part)
    {
        *path = std::mem::take(part);
        return true;
    }
    let refs: Vec<(&PathData, FillRule)> = parts.iter().map(|(p, r)| (p, *r)).collect();
    match po::try_unite_all(&refs) {
        Ok(drawn) if !drawn.is_empty() => *path = drawn,
        Ok(_) => {}
        Err(_) => crate::note_incomplete_effect(),
    }
    true
}

/// While the art of an operand is made ([`OperandArt`]), and for one with paint of its own while the shapes
/// of a solid are ([`SolidShapes`]): compound shape `n` as one path of its area, reshaped by its own
/// geometry effects, with its fills and strokes, its opacity mask and its other attributes, for the
/// effects around it to reshape. [`evaluate_container`] gives the area without
/// paint and a path for each fill and stroke instead, and each of them would be a shape of its own in
/// the operation. A live-effect plug-in in its own effect list that paints its pieces gives a group of
/// them ([`gives_pieces`], [`crate::reshape::own_effects_art`]); one on a fill or stroke stays on it.
/// Its own Pathfinder effects do not divide that path ([`own_effects_of_area`]), as they do not where
/// the compound shape is a member of the operation itself: the path is the area they draw
/// ([`take_drawn_area`]). An empty area, and one that they leave nothing of, gives a group without
/// objects, which the effects
/// around it leave empty. When a member of the compound shape has visible geometry, that group has the
/// mark of an object's art
/// ([`vectorcraft_doc::NodeExtras::drawn_object`]), and [`leaves`] gives a shape without area for it.
/// Past the budget ([`compound_shape_area`]), the members of an operand take part as those of a group do,
/// without the fills and strokes of the compound shape, and the shapes of a solid keep it as it is.
fn compound_shape_operand(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let one_path = OPERAND_ART.get() || makes_solid_shapes() && n.appearance.items.iter().any(paints);
    if !one_path || !n.is_compound_shape() {
        return None;
    }
    let effects = own_effects_of_area(n);
    // The members are combined as they are drawn, also when the area is the shape of a solid.
    let hook = |c: &Node| {
        let _drawn = SolidShapes::leave();
        member_art(doc, c)
    };
    let (placed, nested, refusals) = (PlacedTotal::placed(), crate::bake::nested_counts(), generation_refusals());
    // Members that the path operations refuse to combine have no area either.
    let charges = RepeaterCharges::now();
    let area = combined_members(doc, n, Some(&hook), &SymbolNodes::default()).inspect_err(|_| charges.take_back()).ok();
    let mut m = n.clone();
    m.extras_mut().compound_shape = false;
    m.appearance.effects = effects;
    // Neither a path nor the members alone have contents between the fills and strokes.
    m.appearance.contents_index = None;
    let Some((mut path, _)) = area else {
        crate::note_incomplete_effect();
        // The members are drawn again, so what the refused area made of them does not count.
        PlacedTotal::restore(placed);
        crate::bake::restore_nested(nested);
        if makes_solid_shapes() {
            // The 3D effect refuses a compound shape whose members it can't combine.
            return Some(n.clone());
        }
        m.appearance.items.clear();
        return Some(evaluate_container(doc, &m).unwrap_or_else(|| {
            members_as_drawn(doc, &mut m);
            m
        }));
    };
    if path.is_empty() || !take_drawn_area(n, &mut path) {
        let mut emptied = Node::group(n.id, vec![]);
        // As where the compound shape is a member itself, one whose members have no shape is not
        // marked. A placement was charged for the area, and is not charged again.
        let nodes = SymbolNodes::default();
        let visible = || has_visible_geometry(doc, n, Some(&hook), &nodes, false);
        emptied.extras_mut().drawn_object = !path.is_empty() || without_second_charge(refusals, visible);
        return Some(emptied);
    }
    m.kind = NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false };
    if crate::reshape::geometry_effects(&m).is_empty() {
        return Some(m);
    }
    if gives_pieces(n) {
        return crate::reshape::own_effects_art(doc, &m);
    }
    Some(reshaped(&m, &m, doc))
}

/// Outline draws its edges in the paint of a stroke and not with the brush of that stroke. Where the paint is a
/// white that Discard White Overprint knocks out, the edges of `sources` cover what is below them, also when the
/// art of the brush shows overprinting ([`StrokeLayer::darkened`]). Where only some plates show, that is the paint
/// the stroke had before they changed it ([`StrokeLayer::plate_source`]).
fn cover_with_white_edges(op: PathfinderOp, doc: Option<&Document>, sources: &mut [Node]) {
    let Some(doc) = doc.filter(|_| op == PathfinderOp::Outline) else { return };
    for item in sources.iter_mut().flat_map(|source| &mut source.appearance.items) {
        let AppearanceItem::Stroke(s) = item else { continue };
        let own = s.plate_source.as_deref().unwrap_or(&s.paint);
        if s.darkened && s.brush.is_some() && is_white(own) && DiscardWhite::of(doc).discards(own) {
            (s.blend, s.darkened) = (BlendMode::Normal, false);
        }
    }
}

/// A result path with the fills and strokes of `look` and the opacity, blend mode and Isolate Blending of `src`.
fn styled(src: &Node, look: &Appearance, path: PathData, outline: bool) -> Node {
    let mut appearance = Appearance { items: look.items.clone(), ..Default::default() };
    if outline {
        // The edges are hairlines with the paint, opacity, blend mode and overprint of the top fill
        // that paints, or of the top stroke that paints when no fill does.
        let layer = shown_item(&appearance);
        let mut stroke = StrokeLayer::new(layer.map_or(Paint::None, |i| i.paint().clone()), HAIRLINE);
        if let Some(i) = layer {
            (stroke.opacity, stroke.blend) = (i.opacity(), i.blend());
            (stroke.overprint, stroke.darkened) = (i.overprint(), i.darkened());
        }
        appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
    }
    let mut n = Node::path(src.id, path, appearance);
    crate::marks::keep_letter_mark(src, &mut n);
    // An outline has no effects of `src` to isolate.
    (n.opacity, n.blend, n.isolate) = (src.opacity, src.blend, src.isolate && (!outline || n.blends_through()));
    if n.isolate {
        isolate_in_paint(&mut n);
    }
    if outline && OPERAND_ART.get() && n.path_data().is_some_and(is_open) {
        n.extras_mut().open_outline = true;
    }
    n
}

/// Has `path` an open contour?
fn is_open(path: &PathData) -> bool {
    path.subpaths.iter().any(|sp| !sp.closed)
}

/// Give the fill or stroke of `n`, a path that isolates its blending, Normal mode in place of the
/// isolation when it is the only one that draws ([`draws`]) and has no visible effects, overprint or brush.
/// Nothing inside `n` is below it, so it looks the same, and the canvas draws no offscreen picture
/// for each piece of an operation.
fn isolate_in_paint(n: &mut Node) {
    let mut painting = n.appearance.items.iter_mut().filter(|i| draws(i));
    let (Some(item), None) = (painting.next(), painting.next()) else { return };
    let brush = matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some());
    if brush || item.overprint() || item.effects().iter().any(|e| e.visible) {
        return;
    }
    in_normal_mode(item);
    n.isolate = false;
}

/// Set the blend mode of the fill or stroke `item` to Normal.
fn in_normal_mode(item: &mut AppearanceItem) {
    match item {
        AppearanceItem::Fill(f) => f.blend = BlendMode::Normal,
        AppearanceItem::Stroke(s) => s.blend = BlendMode::Normal,
    }
}

/// Does `op` remove the strokes of its members?
fn removes_strokes(op: PathfinderOp) -> bool {
    matches!(op, PathfinderOp::Trim | PathfinderOp::Merge | PathfinderOp::Crop)
}

/// How the members of `group` take the effects that a symbol instance around it adds later, when one of its
/// Pathfinder effects does not keep their strokes: Trim, Merge, Crop, Hard Mix and Soft Mix remove them,
/// and Outline makes its own ([`crate::PendingRowEffects`]).
fn pending_in_operations(group: &Node) -> Option<crate::PendingRowEffects> {
    let ops = || group.appearance.effects.iter().filter(|e| e.visible).filter_map(|e| op_of(&e.id));
    if ops().any(|op| op == PathfinderOp::Outline) {
        return Some(crate::PendingRowEffects::outlined());
    }
    if ops().any(|op| removes_strokes(op) || matches!(op, PathfinderOp::HardMix | PathfinderOp::SoftMix)) {
        return crate::PendingRowEffects::strokes_removed();
    }
    None
}

/// The end of a stack of objects whose paint one shape made of them has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PaintingEnd {
    Back,
    Front,
}

/// The end of the members of shape mode `op` whose paint its result has: the back one for Minus Front, and
/// the front one for the others. `None` for an operation that is no shape mode, and when no effects are
/// pending for strokes of no weight, as the members then give the same shapes whichever paints.
fn painting_end(op: PathfinderOp) -> Option<PaintingEnd> {
    let end = if op == PathfinderOp::MinusFront { PaintingEnd::Back } else { PaintingEnd::Front };
    (is_shape_mode(op) && crate::PendingRowEffects::on_weightless()).then_some(end)
}

/// What `make` gives for each of `items`, back to front, in that order. With `end`, they are made from that
/// end on, and the first one that `has_shape` once its effects have run gives the result its paint. The
/// strokes of those after it are removed ([`crate::PendingRowEffects::strokes_removed`]).
fn from_painting_end<T, R>(
    end: Option<PaintingEnd>,
    items: impl DoubleEndedIterator<Item = T>,
    mut make: impl FnMut(T) -> R,
    has_shape: impl Fn(&R) -> bool,
) -> Vec<R> {
    let mut painted = false;
    let one = |item: T| {
        let _removed = painted.then(crate::PendingRowEffects::strokes_removed);
        let made = make(item);
        painted = painted || (end.is_some() && has_shape(&made));
        made
    };
    if end != Some(PaintingEnd::Front) {
        return items.map(one).collect();
    }
    let mut out: Vec<R> = items.rev().map(one).collect();
    out.reverse();
    out
}

/// The one shape that a shape mode makes of `leaves`, the shapes of one member. It is empty when they have no
/// area together. With the index of the leaf whose look it takes: the last one, or the last one in it when
/// paths in front of that are left out. Thin gaps between them are closed at the precision `joining`
/// ([`close_gaps`]). If the search stops, unite the original leaves and report the effect as incomplete.
/// Fails when the leaves cannot be united ([`unite_usable`]).
fn united_leaves(leaves: &[Node], joining: f64, precision: f64) -> Result<(PathData, usize), po::PathOpsError> {
    let (at, mut parts): (Vec<usize>, Vec<_>) = leaves.iter().enumerate().filter_map(|(i, l)| Some((i, geometry(l)?))).unzip();
    let refs: Vec<(&PathData, FillRule)> = parts.iter().map(|(p, r)| (p, *r)).collect();
    match close_gaps(&refs, joining) {
        Ok(closed) => {
            for (i, path) in closed {
                parts[i].0 = path;
            }
        }
        Err(_) => crate::note_incomplete_effect(),
    }
    let (united, front) = unite_parts(&parts, precision)?;
    let left_out_front = front.filter(|i| i + 1 < parts.len());
    Ok((united, left_out_front.map_or(leaves.len().saturating_sub(1), |i| at[i])))
}

/// Does a shape mode take a shape from `leaves`, those of one member? One leaf with points is that shape, also
/// without area. Several are one shape that needs an area ([`united_leaves`]). Leaves past the budget and those
/// that cannot be united count as a shape, as the operation does not run then.
fn gives_shape(leaves: &[Node], precision: f64) -> bool {
    match leaves.iter().filter(|l| !has_no_points(l)).count() {
        0 => false,
        1 => true,
        // The operation counts the steps of this union when it makes it for the result.
        // Closing gaps between shapes does not change whether they have an area.
        _ => !within_budget(leaves) || !united_leaves(leaves, 0.0, precision).is_ok_and(|(united, _)| united.is_empty()),
    }
}

/// `leaves`, the shapes Trim, Merge or Crop takes from one member, without their strokes: these three
/// remove any strokes, as the public Pathfinder documentation describes and the Pathfinder panel
/// does. The shapes that draw only strokes of an object with other shapes go too
/// ([`crate::reshape::ShapeSources`]), as they would hide those shapes and the art behind them: the
/// outlines of the character strokes of stretched or sheared type, and the shapes for the strokes of
/// a type object, of its frame, of a nested group, and of a path whose fills and strokes have effects
/// of their own. So do the strokes that an envelope with Distort Appearance outlines in the art of a
/// placed document, also those of a path without a fill.
fn remove_strokes(leaves: &mut Vec<Node>) {
    leaves.retain(|l| !l.extras().shape_source.is_some_and(|s| s.stroke));
    for l in leaves.iter_mut().filter(|l| !l.appearance.items.iter().all(AppearanceItem::is_fill)) {
        l.appearance.items.retain(AppearanceItem::is_fill);
    }
}

/// The index in `leaves` of the first shape of the object in front: of all the shapes with its number
/// ([`vectorcraft_doc::ShapeSource::object`]), or of the last shape alone when that has none.
fn front_shapes_at(leaves: &[Node]) -> usize {
    let object = |l: &Node| l.extras().shape_source.and_then(|s| s.object);
    match leaves.last().and_then(object) {
        Some(front) => leaves.iter().rposition(|l| object(l) != Some(front)).map_or(0, |i| i + 1),
        None => leaves.len().saturating_sub(1),
    }
}

/// The filled shapes of the object in front of `leaves`, each with its own paint and its path as `tidy`
/// makes it: what Crop leaves when it applies after the paint ([`applies_after_paint`]). `style_of`
/// gives the paint of a compound shape's area, which has none of its own. Empty when the object has
/// no fill.
fn filled_front_object(leaves: &[Node], style_of: impl Fn(&Node) -> Option<Node>, tidy: impl Fn(PathData) -> PathData) -> Vec<Arc<Node>> {
    let stroke = |l: &Node| l.extras().shape_source.is_some_and(|s| s.stroke);
    let filled = |l: &Node| style_of(l).map_or_else(|| has_visible_fill(l), |style| has_visible_fill(&style));
    let shapes = leaves.iter().skip(front_shapes_at(leaves)).filter(|l| filled(l) && !stroke(l));
    let kept = shapes.filter_map(|l| {
        let (path, path_rule) = geometry(l)?;
        let mut shape = styled(l, &l.appearance, tidy(path), false);
        if let NodeKind::Path { rule, .. } = &mut shape.kind {
            *rule = path_rule;
        }
        Some(Arc::new(shape))
    });
    kept.collect()
}

/// The shapes that Crop crops to when the object in front of `leaves` draws only strokes that are
/// shapes, which [`remove_strokes`] removes: that object's shapes. Empty when it draws other shapes
/// too, which stay. Strokes apart from the shapes of their object lie over those, so they are passed
/// over, unless `leaves` has nothing else: then the last one is the cropping shape.
fn front_strokes(leaves: &[Node]) -> Vec<Node> {
    let mut behind = leaves;
    while !behind.is_empty() {
        let (rest, shapes) = behind.split_at(front_shapes_at(behind));
        if !shapes.iter().all(|l| l.extras().shape_source.is_some_and(|s| s.stroke)) {
            return vec![];
        }
        if shapes.iter().any(|l| l.extras().shape_source.is_some_and(|s| s.object.is_some())) {
            return shapes.to_vec();
        }
        behind = rest;
    }
    leaves.last().cloned().into_iter().collect()
}

/// Put the leaves of each member of `all` in the order of the objects, back to front, which `orders`
/// has their places in ([`OwnPaint::order`]), unless they stay stacked `by_paint` ([`add_own_paint`]).
fn put_in_object_order(all: &mut [Vec<Node>], orders: &mut [Vec<usize>], by_paint: bool) {
    if by_paint {
        return;
    }
    for (lv, order) in all.iter_mut().zip(orders) {
        let mut stacked: Vec<(usize, Node)> = std::mem::take(order).into_iter().zip(std::mem::take(lv)).collect();
        stacked.sort_by_key(|(at, _)| *at);
        (*order, *lv) = stacked.into_iter().unzip();
    }
}

/// Crop cuts to the frontmost object, whatever paints it, and to nothing when its effects leave nothing
/// of that object. Where the fills and strokes of a group have stacked the leaves of the members `all`
/// by what they show ([`add_own_paint`]), put the shapes of that object after them, as a member of
/// their own. `orders` has the places of the leaves in the order of the objects ([`OwnPaint::order`]);
/// the paths that `add_own_paint` added are no objects.
fn put_crop_object_last(all: &mut Vec<Vec<Node>>, orders: &[Vec<usize>]) {
    // The leaves of each member that are objects, back to front.
    let objects_of = |lv: &[Node], order: &[usize]| -> Vec<usize> {
        let mut objects: Vec<(usize, usize)> =
            order.iter().zip(lv).enumerate().filter(|(_, (at, l))| **at > 0 && shows_shape(l)).map(|(i, (at, _))| (*at, i)).collect();
        objects.sort_unstable();
        objects.into_iter().map(|(_, i)| i).collect()
    };
    let found = all.iter().zip(orders).enumerate().rev().find_map(|(k, (lv, order))| {
        let objects = objects_of(lv, order);
        (!objects.is_empty()).then_some((k, objects))
    });
    let Some((k, mut objects)) = found else { return };
    let shown = |lv: &[Node]| lv.iter().filter(|l| shows_shape(l)).count();
    if objects.is_sorted() && objects.len() == shown(&all[k]) && all[k + 1..].iter().all(|lv| shown(lv) == 0) {
        return;
    }
    let lv = &mut all[k];
    let nodes = |at: &[usize]| -> Vec<Node> { at.iter().filter_map(|&i| lv.get(i).cloned()).collect() };
    // The strokes themselves go with the others ([`remove_strokes`]).
    let mut cropping = front_strokes(&nodes(&objects));
    if cropping.is_empty() {
        objects.retain(|&i| !lv[i].extras().shape_source.is_some_and(|s| s.stroke));
        let front = objects.split_off(front_shapes_at(&nodes(&objects)));
        cropping = nodes(&front);
        let mut at = 0..;
        lv.retain(|_| at.next().is_none_or(|i| !front.contains(&i)));
    }
    all.push(cropping);
}

/// Remove the strokes of the members' shapes `all` ([`remove_strokes`]). Member `front`, the one Crop
/// crops to, keeps those that make its cropping shape ([`front_strokes`]).
fn remove_member_strokes(all: &mut [Vec<Node>], front: Option<usize>) {
    for (i, lv) in all.iter_mut().enumerate() {
        let cropping = if front == Some(i) { front_strokes(lv) } else { vec![] };
        remove_strokes(lv);
        lv.extend(cropping);
    }
}

/// Make the shapes of the object in front of `leaves` one shape, so that Crop takes the whole object
/// as its cropping shape: type gives one for each run of its characters and more for its own fills
/// and its frame, and a path without a fill one for each of its strokes that becomes a shape. Returns
/// false when they have no area left at `precision`.
fn unite_front_shapes(leaves: &mut Vec<Node>, precision: f64) -> Result<bool, po::PathOpsError> {
    let at = front_shapes_at(leaves);
    let Some(id) = leaves.last().map(|l| l.id).filter(|_| leaves.len() - at > 1) else { return Ok(true) };
    let parts: Vec<(PathData, FillRule)> = leaves.drain(at..).filter_map(|l| geometry(&l)).collect();
    let (united, _) = unite_parts(&parts, precision)?;
    let has_area = !united.is_empty();
    leaves.push(Node::path(id, united, Appearance::default()));
    Ok(has_area)
}

/// The union of `parts`, and the index of the last one in it, `None` when it has none. A path that no
/// operation takes, such as one with coordinates that are not finite or too large, is left out of it. Fails
/// when the others cannot be united, and when a path is too complex.
fn unite_usable(parts: &[(&PathData, FillRule)], precision: f64) -> Result<(PathData, Option<usize>), po::PathOpsError> {
    let unusable = |e: &po::PathOpsError| *e != po::PathOpsError::TooComplex;
    let united = po::try_unite_all_with(parts, precision);
    if !united.as_ref().is_err_and(unusable) {
        return united.map(|path| (path, parts.len().checked_sub(1)));
    }
    let alone = |part: &(&PathData, FillRule)| po::try_unite_all_with(std::slice::from_ref(part), precision);
    let (at, usable): (Vec<usize>, Vec<(&PathData, FillRule)>) =
        parts.iter().copied().enumerate().filter(|(_, part)| !alone(part).as_ref().is_err_and(unusable)).unzip();
    let united = if usable.len() == parts.len() { united } else { po::try_unite_all_with(&usable, precision) };
    united.map(|path| (path, at.last().copied()))
}

/// [`unite_usable`] of the shapes `parts` of one object.
fn unite_parts(parts: &[(PathData, FillRule)], precision: f64) -> Result<(PathData, Option<usize>), po::PathOpsError> {
    unite_usable(&parts.iter().map(|(p, r)| (p, *r)).collect::<Vec<_>>(), precision)
}

/// The shapes that a Pathfinder effect combines.
struct OperandShapes {
    /// The shapes, back to front. Their keys index `sources`.
    shapes: Vec<po::Shape>,
    /// The object that each shape takes its look from.
    sources: Vec<Node>,
}

/// The shapes that `op` combines of the members' shapes `all`. `front` is the member that Crop crops to.
/// `None` when an operand without area leaves nothing of the others, or there are no shapes. Fails when
/// the shapes of a member that takes part as one shape cannot be united.
fn operand_shapes(
    op: PathfinderOp,
    mut all: Vec<Vec<Node>>,
    front: Option<usize>,
    precision: f64,
) -> Result<Option<OperandShapes>, po::PathOpsError> {
    if let Some(front) = front.and_then(|i| all.get_mut(i))
        && !unite_front_shapes(front, precision)?
    {
        return Ok(None);
    }
    let shape_mode = is_shape_mode(op);
    let (mut shapes, mut sources): (Vec<po::Shape>, Vec<Node>) = (vec![], vec![]);
    // Keys of the group operands whose art has no area left at the precision, and of the operands
    // that their own effects left nothing of.
    let mut collapsed: Vec<u64> = vec![];
    for mut lv in all {
        let emptied = lv.iter().find(|l| is_empty_operand(l)).cloned();
        // Each path of a member is a shape of its own to Crop, one without area too: the front one crops.
        lv.retain(|l| !has_no_points(l) || (op == PathfinderOp::Crop && is_empty_operand(l)));
        if let Some(l) = emptied.filter(|_| shape_mode && lv.is_empty()) {
            let key = sources.len() as u64;
            collapsed.push(key);
            shapes.push(po::Shape::new(PathData::default(), FillRule::NonZero, key));
            sources.push(l);
            continue;
        }
        if shape_mode && lv.len() > 1 {
            let (united, top) = united_leaves(&lv, joining_precision(op, precision), precision)?;
            let key = sources.len() as u64;
            let mark = lv.iter().flat_map(|l| l.appearance.items.iter()).find(|i| is_region_mark(i)).cloned();
            let mut top = lv.swap_remove(top);
            let mark = mark.filter(|_| !has_visible_fill(&top));
            top.appearance.items.extend(mark);
            if united.is_empty() {
                collapsed.push(key);
            }
            shapes.push(po::Shape::new(united, FillRule::NonZero, key));
            sources.push(top);
        } else {
            for mut l in lv {
                if is_empty_operand(&l) {
                    let key = sources.len() as u64;
                    collapsed.push(key);
                    shapes.push(po::Shape::new(PathData::default(), FillRule::NonZero, key));
                    sources.push(l);
                } else if let Some((p, r, closed)) = operand_geometry(op, &l) {
                    discard_closed_fills(&mut l, closed);
                    shapes.push(po::Shape::new(p, r, sources.len() as u64));
                    sources.push(l);
                }
            }
        }
    }
    // An operand with no area still takes part: Intersect, Minus Front or Minus Back when it is
    // the shape the others are cut from, and Crop when it is the cropping shape, then leave nothing.
    let is_collapsed = |s: &po::Shape| collapsed.contains(&s.key);
    let nothing_left = match op {
        PathfinderOp::Intersect => shapes.iter().any(is_collapsed),
        PathfinderOp::MinusFront => shapes.first().is_some_and(is_collapsed),
        PathfinderOp::MinusBack | PathfinderOp::Crop => shapes.last().is_some_and(is_collapsed),
        _ => false,
    };
    if nothing_left {
        return Ok(None);
    }
    shapes.retain(|s| !s.path.is_empty() && clipped::is_finite(&s.path, op == PathfinderOp::Divide));
    Ok((!shapes.is_empty()).then_some(OperandShapes { shapes, sources }))
}

/// What `op` leaves of `shapes`. The shape that Unite makes has the key of the front shape in it. Fails when
/// the path operations refuse `op`. A refused Divide leaves nothing instead ([`refused_divide`]). When the
/// sweep cannot outline some of the pieces, the others stand and the effect is incomplete.
fn combine_shapes(op: PathfinderOp, shapes: &[po::Shape], weaves: &[po::Weave], precision: f64) -> Result<Vec<po::Shape>, po::PathOpsError> {
    if op == PathfinderOp::Divide {
        return Ok(po::pathfinder_woven(op, shapes, weaves, precision));
    }
    let Some(front) = shapes.last().filter(|_| op == PathfinderOp::Unite) else {
        let pieces = po::try_pathfinder_woven(op, shapes, weaves, precision);
        if matches!(pieces, Err(po::PathOpsError::Degenerate)) {
            let found = po::pathfinder_woven(op, shapes, weaves, precision);
            if !found.is_empty() {
                crate::note_incomplete_effect();
                return Ok(found);
            }
        }
        return pieces;
    };
    let refs: Vec<(&PathData, FillRule)> = shapes.iter().map(|s| (&s.path, s.rule)).collect();
    let (united, used) = unite_usable(&refs, precision)?;
    let key = used.map_or(front.key, |i| shapes[i].key);
    Ok(vec![po::Shape::new(united, FillRule::NonZero, key)])
}

/// Does `op` give each place the paint of what is in front there, or mix the paint of what lies there
/// in its order? The others take each member as one shape, or give only outlines.
fn paints_by_order(op: PathfinderOp) -> bool {
    use PathfinderOp::{Crop, Divide, HardMix, Merge, SoftMix, Trim};
    matches!(op, Divide | Trim | Merge | Crop | HardMix | SoftMix)
}

/// Does what `op` gives of `leaves` depend on which of them is in front in a place? Hard Mix mixes the same
/// color in any order, and the shape in front gives only its transparency.
fn depends_on_order<'a>(op: PathfinderOp, leaves: impl Iterator<Item = &'a Node>) -> bool {
    if op != PathfinderOp::HardMix {
        return paints_by_order(op);
    }
    let mut looks = leaves.map(|l| (l.opacity, l.blend));
    let first = looks.next();
    looks.any(|look| Some(look) != first)
}

/// Where the areas `raised` ([`OwnPaint::raised`]) raise some of the shapes of `stack`, back to front, over
/// others. Each shape is found by the members it is part of ([`vectorcraft_doc::NodeExtras::woven`]), not
/// by its place, so `stack` can have other shapes between them and lack some. With `by_paint`, `stack` is in
/// the order of [`add_own_paint`], and shapes that it stacks apart do not pass over each other.
fn weaves_of<'a>(raised: &[Vec<po::Raised>], by_paint: bool, stack: impl Iterator<Item = &'a Node>) -> Vec<po::Weave> {
    weaves_among(raised, by_paint, stack.map(|l| l.extras().woven.as_slice()))
}

/// Where the areas `raised` raise some shapes of a stack over others. `woven` has, for each shape, back to
/// front, the members it is part of ([`vectorcraft_doc::NodeExtras::woven`]): `raised[weave]` holds the areas
/// of the group of members `weave`, and the part of each area is the member it raises.
pub fn raised_weaves(raised: &[Vec<po::Raised>], woven: &[Vec<WovenPart>]) -> Vec<po::Weave> {
    weaves_among(raised, false, woven.iter().map(Vec::as_slice))
}

/// [`weaves_of`] a stack given by the [`vectorcraft_doc::NodeExtras::woven`] of each shape.
fn weaves_among<'a>(raised: &[Vec<po::Raised>], by_paint: bool, stack: impl Iterator<Item = &'a [WovenPart]>) -> Vec<po::Weave> {
    /// The shapes of a group of members that pass over each other: runs of the stack, and the member that
    /// each run is of.
    #[derive(Default)]
    struct Runs {
        members: Vec<usize>,
        parts: Vec<Range<usize>>,
    }
    if raised.is_empty() {
        return vec![];
    }
    let mut found: BTreeMap<(usize, usize), Runs> = BTreeMap::new();
    for (i, woven) in stack.enumerate() {
        for w in woven {
            let runs = found.entry((w.weave, if by_paint { w.level } else { 0 })).or_default();
            match runs.parts.last_mut() {
                Some(last) if last.end == i && runs.members.last() == Some(&w.part) => last.end = i + 1,
                _ => {
                    runs.members.push(w.part);
                    runs.parts.push(i..i + 1);
                }
            }
        }
    }
    let weave = |((weave, _), runs): ((usize, usize), Runs)| {
        let mut runs_of: HashMap<usize, Vec<usize>> = HashMap::new();
        for (run, member) in runs.members.into_iter().enumerate() {
            runs_of.entry(member).or_default().push(run);
        }
        let areas = raised.get(weave)?.iter();
        let raised: Vec<po::Raised> =
            areas.flat_map(|r| runs_of.get(&r.part).into_iter().flatten().map(|&part| po::Raised { part, ..r.clone() })).collect();
        (runs_of.len() > 1 && !raised.is_empty()).then_some(po::Weave { parts: runs.parts, raised })
    };
    found.into_iter().filter_map(weave).collect()
}

/// [`weaves_of`] the stack `shapes`, which `op` takes and whose keys index `sources`. None when nothing that
/// `op` gives depends on which shape is in front ([`depends_on_order`]).
fn weaves_of_shapes(op: PathfinderOp, raised: &[Vec<po::Raised>], by_paint: bool, shapes: &[po::Shape], sources: &[Node]) -> Vec<po::Weave> {
    let taken: Vec<&Node> = shapes.iter().filter_map(|s| sources.get(s.key as usize)).collect();
    if !depends_on_order(op, taken.iter().copied()) {
        return vec![];
    }
    // Crop cuts the others to its last shape and gives nothing of that one, wherever it is raised.
    let shown = taken.len() - usize::from(op == PathfinderOp::Crop && !taken.is_empty());
    weaves_of(raised, by_paint, taken.into_iter().take(shown))
}

/// A shape that Merge joins with others: its bounds, its path to test points against and its source.
struct Joined {
    bounds: Rect,
    path: kurbo::BezPath,
    rule: FillRule,
    source: usize,
}

/// Do `a` and `b` paint the same? What Don't Fill Open Paths did with a fill
/// ([`open_fills::OpenFill`]) does not change what the fill paints.
fn same_items(a: &[AppearanceItem], b: &[AppearanceItem]) -> bool {
    let same = |a: &AppearanceItem, b: &AppearanceItem| match (a, b) {
        (AppearanceItem::Fill(a), AppearanceItem::Fill(b)) if a.open != b.open => {
            let mut b = b.clone();
            b.open = a.open;
            *a == b
        }
        _ => a == b,
    };
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}

/// Give the shapes whose sources look the same (fills, opacity and blend mode) one key, that of the
/// backmost one, so that Merge joins them. `shapes[i].key` is the index of a shape's source. Returns
/// the shapes that share a key, back to front, by that key.
fn join_alike(shapes: &mut [po::Shape], sources: &[Node]) -> HashMap<u64, Vec<Joined>> {
    // Sources that look the same have the same fill color, opacity and blend mode, so only those that
    // share all three are compared.
    type Look = (Option<[u32; 4]>, u32, BlendMode);
    let mut looks: HashMap<Look, Vec<usize>> = HashMap::new();
    let mut alike_shapes: HashMap<u64, Vec<(usize, usize)>> = HashMap::new();
    for (at, shape) in shapes.iter_mut().enumerate() {
        let i = shape.key as usize;
        let Some(src) = sources.get(i) else { continue };
        // Adding 0 makes a negative zero positive.
        let bits = |v: f32| (v + 0.0).to_bits();
        let candidates = looks.entry((fill_cmyk(src).map(|c| c.map(bits)), bits(src.opacity), src.blend)).or_default();
        // One that isolates its blend modes shows them only on its own fills.
        let isolates = |o: &Node| o.isolate && blends_inside(o);
        let alike = |o: &Node| same_items(&o.appearance.items, &src.appearance.items) && o.opacity == src.opacity && isolates(o) == isolates(src);
        match candidates.iter().copied().find(|&k| sources.get(k).is_some_and(alike)) {
            Some(k) => shape.key = k as u64,
            None => candidates.push(i),
        }
        alike_shapes.entry(shape.key).or_default().push((at, i));
    }
    let joined = |(at, source): (usize, usize)| {
        let s = shapes.get(at)?;
        Some(Joined { bounds: path_outline::control_bounds(&s.path)?, path: s.path.to_bezpath(), rule: s.rule, source })
    };
    alike_shapes.into_iter().filter(|(_, v)| v.len() > 1).map(|(k, v)| (k, v.into_iter().filter_map(joined).collect())).collect()
}

/// The source of the shape that shows at a point inside `piece`, a result of Merge: the frontmost of
/// the shapes `joined` there.
fn shown_source(piece: &PathData, joined: &[Joined]) -> Option<usize> {
    let p = po::interior_point(piece)?;
    joined.iter().rev().find(|j| j.bounds.contains(p) && craft_geom::hit::fill_contains(&j.path, j.rule, p)).map(|j| j.source)
}

/// The places in `shapes` of those that show in each of `pieces`, which Merge leaves of them with `weaves` and
/// `precision`, in ascending order. A shape with the key of the piece that lies under others there, or beside it,
/// is not among them. A strip thinner than `craft_pathops::DEFAULT_PRECISION` does not count as showing.
/// Fails for a precision that is not finite, when the path operations can't tell where one of the shapes shows, and
/// when finding the pieces takes too many steps, which [`spend_geometry_work`] counts.
pub fn merged_from(shapes: &[po::Shape], weaves: &[po::Weave], precision: f64, pieces: &[po::Shape]) -> Result<Vec<Vec<usize>>, po::PathOpsError> {
    if !precision.is_finite() {
        return Err(po::PathOpsError::NonFinite);
    }
    // Merge joins the shapes of one key. With a key of its own, each shape gives the areas where it shows, also those
    // that are thinner than the precision of Merge, which are a part of a piece when others adjoin them.
    let apart: Vec<po::Shape> = shapes.iter().zip(0..).map(|(s, key)| po::Shape { key, ..s.clone() }).collect();
    let areas = po::try_pathfinder_woven(PathfinderOp::Merge, &apart, weaves, precision.min(po::DEFAULT_PRECISION))?;
    let points = areas.iter().filter_map(|a| Some((a.key as usize, po::interior_point(&a.path)?))).collect();
    contributors_at(shapes, pieces, points, MAX_CONTRIBUTOR_SCAN)
}

/// Most steps that [`merged_from`] takes to find the pieces that hold its points. A step is one edge compared with
/// one point.
const MAX_CONTRIBUTOR_SCAN: usize = 1 << 24;

/// For each of `pieces`, the places in `shapes` of those with a point in it, in ascending order. `points` has the
/// place of a shape with each point, which only counts for pieces with the key of that shape. The points and the
/// edges of the pieces are gone through together, from top to bottom or from left to right, whichever has fewer
/// edges beside each other. Returns an error if the scan exceeds `limit` edge visits.
fn contributors_at(
    shapes: &[po::Shape],
    pieces: &[po::Shape],
    mut points: Vec<(usize, kurbo::Point)>,
    limit: usize,
) -> Result<Vec<Vec<usize>>, po::PathOpsError> {
    use kurbo::{Affine, BezPath, ParamCurve as _, PathEl, Shape as _};

    let mut edges = vec![];
    for (at, piece) in pieces.iter().enumerate() {
        let mut outline = BezPath::new();
        for part in &piece.path.subpaths {
            if part.closed {
                part.to_bezpath_into(&mut outline);
            } else {
                part.closed_for_fill().to_bezpath_into(&mut outline);
            }
        }
        edges.extend(outline.segments().map(|seg| (at, seg.bounding_box(), seg)));
    }
    let all = edges.iter().map(|(_, b, _)| *b).reduce(|a, b| a.union(b)).unwrap_or_default();
    let beside = |length: fn(&Rect) -> f64| edges.iter().map(|(_, b, _)| length(b)).sum::<f64>() / length(&all).max(f64::MIN_POSITIVE);
    if beside(Rect::width) < beside(Rect::height) {
        // Swapping the axes reverses each winding number and preserves both fill rules.
        let swap = Affine::new([0.0, 1.0, 1.0, 0.0, 0.0, 0.0]);
        for (_, bounds, seg) in &mut edges {
            *bounds = swap.transform_rect_bbox(*bounds);
            *seg = swap * *seg;
        }
        for (_, p) in &mut points {
            *p = swap * *p;
        }
    }

    edges.sort_by(|a, b| a.1.y0.total_cmp(&b.1.y0));
    points.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
    let mut found = vec![BTreeSet::new(); pieces.len()];
    let (mut pending, mut active, mut left) = (edges.as_slice(), Vec::new(), limit);
    for (source, p) in points {
        let reached = pending.partition_point(|(_, b, _)| b.y0 <= p.y);
        let visits = active.len() + reached;
        left = left.checked_sub(visits).ok_or(po::PathOpsError::TooComplex)?;
        if !spend_geometry_work(visits) {
            return Err(po::PathOpsError::TooComplex);
        }
        let (new, rest) = pending.split_at(reached);
        pending = rest;
        active.extend_from_slice(new);
        active.retain(|(_, b, _)| b.y1 >= p.y);

        let key = shapes[source].key;
        let mut winding = BTreeMap::new();
        for &(at, bounds, seg) in &active {
            if pieces[at].key == key && bounds.x0 <= p.x {
                let w = [PathEl::MoveTo(seg.start()), seg.as_path_el()].winding(p);
                *winding.entry(at).or_insert(0) += w;
            }
        }
        let contains = |&(at, w): &(usize, i32)| match pieces[at].rule {
            FillRule::NonZero => w != 0,
            FillRule::EvenOdd => w % 2 != 0,
        };
        if let Some((at, _)) = winding.into_iter().find(contains) {
            found[at].insert(source);
        }
    }
    Ok(found.into_iter().map(|shapes| shapes.into_iter().collect()).collect())
}

/// Most segments a live Pathfinder effect takes in, as for the Shape Builder.
pub const PATHFINDER_MAX_SEGMENTS: usize = po::SHAPE_BUILDER_MAX_SEGMENTS;

/// Most pairs of input paths whose bounds overlap a live Pathfinder effect takes in. Crossings,
/// and so the pieces of the result, grow with these pairs (n bars crossing n make n² crossings)
/// and the effect runs on every draw: past this the group draws its art unprocessed (#3591).
pub const PATHFINDER_MAX_OVERLAPS: usize = 16_384;

/// Fenwick tree of counts over `n` slots, for counting the active boxes of [`within_budget`].
struct Counts(Vec<isize>);

impl Counts {
    fn add(&mut self, slot: usize, d: isize) {
        let mut i = slot + 1;
        while let Some(c) = self.0.get_mut(i) {
            *c += d;
            i += i.isolate_lowest_one();
        }
    }

    /// Sum of the slots before `end`.
    fn before(&self, end: usize) -> isize {
        let (mut i, mut s) = (end.min(self.0.len().saturating_sub(1)), 0);
        while i > 0 {
            s += self.0.get(i).copied().unwrap_or(0);
            i -= i.isolate_lowest_one();
        }
        s
    }
}

/// Can a live Pathfinder evaluate `leaves` within [`PATHFINDER_MAX_SEGMENTS`] and
/// [`PATHFINDER_MAX_OVERLAPS`]? The overlapping pairs of bounds are counted exactly by a sweep
/// in x that keeps the active boxes in two Fenwick trees over their y extents, so the check costs
/// O(n log n) however the boxes are laid out.
pub fn within_budget<'a>(leaves: impl IntoIterator<Item = &'a Node>) -> bool {
    woven_within_budget(leaves, &[])
}

/// The areas `raised` ([`OwnPaint::raised`]) when an operation takes them with `leaves`, and none of them
/// when it takes only `leaves`: the shapes then keep their stacking order. `None` when `leaves` alone are
/// past the budget, that of `nodes` or the steps left for 3D geometry.
fn fitting_raised<'a>(
    leaves: impl Iterator<Item = &'a Node> + Clone,
    raised: Vec<Vec<po::Raised>>,
    nodes: &SymbolNodes,
) -> Option<Vec<Vec<po::Raised>>> {
    if nodes.spent() {
        return None;
    }
    let weaves = weaves_of(&raised, true, leaves.clone());
    if woven_within_budget(leaves.clone(), &weaves) {
        return spend_leaves(leaves, &weaves).then_some(raised);
    }
    if weaves.is_empty() || !within_budget(leaves.clone()) || !spend_leaves(leaves, &[]) {
        return None;
    }
    crate::note_incomplete_effect();
    Some(vec![])
}

/// [`within_budget`] of `leaves` with the areas where `weaves` raise some of them, which the operation
/// sweeps with the shapes: each area counts as a shape.
fn woven_within_budget<'a>(leaves: impl IntoIterator<Item = &'a Node>, weaves: &[po::Weave]) -> bool {
    let mut segments = 0usize;
    let mut boxes: Vec<Rect> = vec![];
    let areas = weaves.iter().flat_map(|w| &w.raised).map(|r| std::borrow::Cow::Borrowed(&r.area));
    let paths = leaves.into_iter().filter_map(|l| geometry(l).map(|(path, _)| std::borrow::Cow::Owned(path)));
    for path in paths.chain(areas) {
        segments += path.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>();
        if segments > PATHFINDER_MAX_SEGMENTS {
            return false;
        }
        boxes.extend(path.bounds());
    }
    let mut ys: Vec<f64> = boxes.iter().flat_map(|b| [b.y0, b.y1]).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| a.total_cmp(b).is_eq());
    // Slots of the y values below `y`, and of those at or below it.
    let below = |y: f64| ys.partition_point(|v| v.total_cmp(&y).is_lt());
    let upto = |y: f64| ys.partition_point(|v| v.total_cmp(&y).is_le());
    // (x, is end, box); starts sort before ends at the same x since touching boxes overlap.
    let mut events: Vec<(f64, bool, usize)> = boxes.iter().enumerate().flat_map(|(i, b)| [(b.x0, false, i), (b.x1, true, i)]).collect();
    events.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    // Active boxes counted by the slot of their y0 and of their y1.
    let mut by_y0 = Counts(vec![0; ys.len() + 1]);
    let mut by_y1 = Counts(vec![0; ys.len() + 1]);
    let (mut active, mut overlaps) = (0isize, 0usize);
    for (_, end, i) in events {
        let Some(b) = boxes.get(i) else { continue };
        if end {
            by_y0.add(below(b.y0), -1);
            by_y1.add(below(b.y1), -1);
            active -= 1;
            continue;
        }
        // Active boxes not entirely below b (y1 < b.y0) nor entirely above it (y0 > b.y1).
        let above = active - by_y0.before(upto(b.y1));
        let under = by_y1.before(below(b.y0));
        overlaps += usize::try_from(active - above - under).unwrap_or(0);
        if overlaps > PATHFINDER_MAX_OVERLAPS {
            return false;
        }
        by_y0.add(below(b.y0), 1);
        by_y1.add(below(b.y1), 1);
        active += 1;
    }
    true
}

/// Counts the steps of the booleans a Pathfinder operation makes of `leaves`, with the areas where `weaves`
/// raise some of them, before they are made ([`spend_union_work`]). `false` when they do not fit the steps
/// left for 3D geometry, which only the check of a 3D effect limits.
fn spend_leaves<'a>(leaves: impl IntoIterator<Item = &'a Node>, weaves: &[po::Weave]) -> bool {
    let shapes: Vec<PathData> = leaves.into_iter().filter_map(geometry).map(|(path, _)| path).collect();
    let areas = weaves.iter().flat_map(|w| &w.raised).map(|r| &r.area);
    spend_union_work(&shapes.iter().chain(areas).collect::<Vec<_>>())
}

/// Are `leaves` within that budget wherever they are moved, turned or scaled, and with each segment cut
/// into `pieces`? Every pair of shapes counts as overlapping, as turning them can make their bounds
/// overlap. No more of `leaves` are made once they pass the budget.
pub(crate) fn within_budget_anywhere(leaves: impl IntoIterator<Item = Node>, pieces: usize) -> bool {
    let (mut segments, mut pairs) = (0usize, 0usize);
    for (before, leaf) in leaves.into_iter().enumerate() {
        segments += geometry(&leaf).map_or(0, |(path, _)| path.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>());
        pairs += before;
        if segments.saturating_mul(pieces) > PATHFINDER_MAX_SEGMENTS || pairs > PATHFINDER_MAX_OVERLAPS {
            return false;
        }
    }
    true
}

/// Evaluate the visible Pathfinder effects of `group` in order: the resulting child objects.
/// `None` when the group has no Pathfinder effect. Past the budget ([`PATHFINDER_MAX_SEGMENTS`],
/// [`PATHFINDER_MAX_OVERLAPS`], [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES) for
/// each effect), or when the path operations refuse to combine its shapes, it returns the children as
/// they are ([`leaves_members_apart`]), and a Trap effect with too many shapes near each
/// other or too complex ones ([`crate::trap::try_traps`]) adds no traps; both fail an evaluation that requires whole
/// effects ([`crate::try_whole_effects`]). The geometry effects that all the fills and strokes of a
/// member share reshape it before the operation, and a group or layer with a Pathfinder effect of
/// its own takes part as the shapes that effect leaves. The swatches and patterns that live-effect
/// plug-ins painting their pieces name are looked up in `doc` ([`shape_art`]).
pub fn pathfinder_children(doc: Option<&Document>, group: &Node, hook: Option<OutlineHook>) -> Option<Vec<Arc<Node>>> {
    pathfinder_result(doc, group, hook).map(|(children, _)| children)
}

/// Does `n`, a compound shape or a group or layer with a visible Pathfinder effect other than Trap, draw
/// its members as they are, because they are past the budget of [`pathfinder_children`] or the path
/// operations refuse to combine them? The members of type are its letters
/// ([`crate::combined_type_pieces`]).
pub fn leaves_members_apart(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> bool {
    if !n.is_compound_shape() && !n.appearance.effects.iter().any(replaces_members) {
        return false;
    }
    if let NodeKind::Text(t) = &n.kind {
        return n.combines_letters() && t.xf.inverse().is_finite() && crate::combined_type_pieces(doc, n).is_none();
    }
    pathfinder_result(doc, n, hook).is_some_and(|(_, combined)| !combined)
}

/// [`pathfinder_children`], and whether the effects were applied: `false` when the children are given as
/// they are.
fn pathfinder_result(doc: Option<&Document>, group: &Node, hook: Option<OutlineHook>) -> Option<(Vec<Arc<Node>>, bool)> {
    if !has_pathfinder(group) {
        return None;
    }
    // The original shapes of a Shaper group are not drawn, so the operation leaves them out.
    if group.extras().shaper.is_some() {
        let mut shown = group.clone();
        drop_shaper_sources(&mut shown);
        return pathfinder_result(doc, &shown, hook);
    }
    let source: &[Arc<Node>] = group.children()?;
    // A layer's ruler guides take no part in the operation: they stay above its result.
    let art = Node::guide_run_start(source);
    if art < source.len() {
        let mut without = group.clone();
        if let Some(ch) = without.children_mut() {
            ch.truncate(art);
        }
        let (mut out, combined) = pathfinder_result(doc, &without, hook)?;
        out.extend(source.iter().skip(art).cloned());
        return Some((out, combined));
    }
    let _refused = RefusedScope::enter(doc);
    // The area of a compound shape is looked up on its own ([`compound_shape_area_in`]). Once the steps
    // for 3D geometry are spent no operation runs, so no members are gathered for one.
    let refused = || !group.is_compound_shape() && refused_before(group, Some(&group.appearance.effects), hook.is_some(), &SymbolNodes::default());
    if !spend_geometry_work(0) || refused() {
        crate::note_incomplete_effect();
        return Some((source.to_vec(), false));
    }
    let charges = RepeaterCharges::now();
    Some(match pathfinder_pieces(doc, group, hook, None) {
        Some(pieces) => (pieces, true),
        None => {
            // The live objects among the children stay live.
            charges.take_back();
            (source.to_vec(), false)
        }
    })
}

thread_local! {
    /// Is the art evaluated now for a Hard Mix or Soft Mix ([`Mixing`])?
    static MIXING: Cell<bool> = const { Cell::new(false) };
    /// Is the operation evaluated now for the region of a clipping path ([`OnShapesOnly`])?
    static ON_SHAPES_ONLY: Cell<bool> = const { Cell::new(false) };
}

/// The id of the hidden effect on a fill from [`region_mark`]. No document holds it.
const REGION_MARK: &str = "pathfinder.regionMark";

/// `fill`, a fill of a group, as it is on a member's shape for the region of a clipping path: the shape
/// counts as painted, and [`clear_region_marks`] takes the fill off the shapes the operation leaves.
fn region_mark(fill: &AppearanceItem) -> AppearanceItem {
    let mut fill = fill.clone();
    if let AppearanceItem::Fill(f) = &mut fill {
        f.effects = vec![Effect { id: REGION_MARK.into(), params: Value::Null, visible: false }];
    }
    fill
}

fn is_region_mark(item: &AppearanceItem) -> bool {
    item.effects().iter().any(|e| e.id == REGION_MARK)
}

/// Take the fills of [`region_mark`] off `shapes`, the paths an operation leaves.
pub(crate) fn clear_region_marks(shapes: &mut [Arc<Node>]) {
    for s in shapes.iter_mut().filter(|s| s.appearance.items.iter().any(is_region_mark)) {
        Arc::make_mut(s).appearance.items.retain(|i| !is_region_mark(i));
    }
}

/// While it lives, the own fills of a group in an operation add no shapes to it: they only mark the
/// members' shapes that they paint ([`region_mark`]), for Remove Unpainted Artwork, and its strokes
/// take no part. A clipping path clips to the shapes the operation leaves of the members alone.
pub(crate) struct OnShapesOnly(bool);

impl OnShapesOnly {
    pub(crate) fn enter() -> Self {
        OnShapesOnly(ON_SHAPES_ONLY.replace(true))
    }

    /// The own fills and strokes take part as in painted art until it is dropped.
    fn leave() -> Self {
        OnShapesOnly(ON_SHAPES_ONLY.replace(false))
    }
}

/// Run `f`, which makes art of a group of clipping pieces that its effects only measure
/// ([`vectorcraft_doc::NodeExtras::measured_as`]). It is the same art for the region of the clipping path as
/// for the painted fills and strokes, so operations in it take the own fills of groups in both, and it does
/// not count toward the limits on what is drawn ([`crate::marks::outside_copy_room`]).
fn as_measured<T>(f: impl FnOnce() -> T) -> T {
    let on_shapes = OnShapesOnly::leave();
    // The operation of a region gives its members by another hook, and without the own fills.
    let _refused = on_shapes.0.then(RefusedScope::with_own_hook);
    crate::marks::outside_copy_room(f)
}

impl Drop for OnShapesOnly {
    fn drop(&mut self) {
        ON_SHAPES_ONLY.set(self.0);
    }
}

/// While it lives, the art evaluated is for a Hard Mix or Soft Mix when `enter` was given `true` or
/// when that around it is. A mix gives each face the color of the fills there and the opacity and
/// blend mode of the front object, so an object keeps its own then ([`add_group_paint`]).
struct Mixing(bool);

impl Mixing {
    fn enter(mix: bool) -> Self {
        Mixing(MIXING.replace(mix || MIXING.get()))
    }
}

impl Drop for Mixing {
    fn drop(&mut self) {
        MIXING.set(self.0);
    }
}

/// The shapes that the visible Pathfinder effects of `group`, a group of plain paths, leave, or `None`
/// past the budget of [`pathfinder_children`] or when the path operations refuse to combine its shapes.
pub(crate) fn combined_paths(group: &Node) -> Option<Vec<Arc<Node>>> {
    let _refused = RefusedScope::enter(None);
    pathfinder_pieces(None, group, None, None)
}

/// The shapes the visible Pathfinder effects of `group` leave ([`pathfinder_children`]). `None` past the
/// budget or when the path operations refuse to combine the shapes. With `shared`, the symbol art is counted
/// there instead of afresh for each effect. A refused group is kept for [`refused_before`], which finds it
/// when its members are drawn or take part in an operation around it.
fn pathfinder_pieces(doc: Option<&Document>, group: &Node, hook: Option<OutlineHook>, shared: Option<&SymbolNodes>) -> Option<Vec<Arc<Node>>> {
    let counted = CountedArt::now(shared.unwrap_or(&SymbolNodes::default()));
    // Has an effect taken in the members already?
    let mut taken_in = false;
    let past_budget = |nodes: &SymbolNodes, taken_in: bool| {
        // Symbol art that several effects count together says nothing about one that counts its own.
        let counted_together = taken_in && shared.is_some() && nodes.spent();
        // The area of a compound shape is kept on its own ([`compound_shape_area_in`]).
        if !group.is_compound_shape() && !counted_together {
            let own_fill = has_visible_fill(group);
            let past = if taken_in { PastBudget::Later(group.appearance.effects.clone(), own_fill) } else { PastBudget::Members };
            note_refused(group, past, hook.is_some(), nodes, counted);
        }
        crate::note_incomplete_effect();
        None
    };
    // When the group has a visible fill of its own, that fill paints its members' geometry, a
    // compound shape's area included ([`evaluate_container`]), so Remove Unpainted Artwork keeps
    // every Divide piece. Outline's open segments still go by their source's fill.
    let own_fill = has_visible_fill(group);
    // A compound shape's area has no paint of its own: the shape's own appearance paints it. The
    // shape's top painting fill is the area's fill for Remove Unpainted Artwork and for Outline's
    // strokes, while Divide pieces stay unpainted so that the fill is not drawn twice. The shape's
    // strokes stay out: the shape's own appearance already strokes the result.
    let area_style = group.is_compound_shape().then(|| {
        let items = top_painting_fill(&group.appearance).cloned().into_iter().collect();
        Box::new(Node::path(group.id, PathData::default(), Appearance { items, ..Default::default() }))
    });
    let style_of = |s: &Node| -> Option<Node> {
        let a = area_style.as_deref().filter(|_| s.id == group.id && s.appearance.items.is_empty())?;
        let mut a = a.clone();
        (a.opacity, a.blend) = (s.opacity, s.blend);
        Some(a)
    };
    let mut stack: Vec<Arc<Node>> = if group.is_compound_shape() {
        // The group's own appearance paints the area ([`evaluate_container`]), so the art has none.
        match compound_shape_area(doc, group, hook) {
            Some(area) if area.is_empty() => vec![],
            Some(area) => vec![Arc::new(Node::path(group.id, area, Appearance::default()))],
            None => return past_budget(&SymbolNodes::default(), taken_in),
        }
    } else {
        group.children_over_clipping_path().cloned().collect()
    };
    let effects = || group.appearance.effects.iter().filter(|e| e.visible);
    // The operations that keep a clipping path only for its fills tell its strokes apart as well.
    let _marked = effects().any(|e| op_of(&e.id).is_some_and(|op| !is_shape_mode(op))).then(crate::reshape::ShapeSources::mark);
    let _pending = pending_in_operations(group);
    for (at, e) in effects().enumerate() {
        let mixes = |e: &Effect| matches!(op_of(&e.id), Some(PathfinderOp::HardMix | PathfinderOp::SoftMix));
        let _mixing = Mixing::enter(effects().skip(at).any(mixes));
        if e.id == crate::trap::TRAP {
            let own = SymbolNodes::default();
            let nodes = shared.unwrap_or(&own);
            let Some(traps) = traps_over(doc, &stack, hook, nodes, e) else { return past_budget(nodes, taken_in) };
            taken_in = true;
            stack.extend(traps);
            continue;
        }
        let Some(op) = op_of(&e.id) else { continue };
        let after_paint = applies_after_paint(e);
        match op {
            PathfinderOp::Unite | PathfinderOp::Intersect | PathfinderOp::Exclude if after_paint => return Some(vec![]),
            PathfinderOp::MinusFront | PathfinderOp::MinusBack if after_paint => continue,
            _ => {}
        }
        let options = PathfinderEffectOptions::from_params(&e.params);
        let own = SymbolNodes::default();
        let nodes = shared.unwrap_or(&own);
        // On the heap, as the operations of groups in one another each keep one while they gather members.
        let (mut segments, paint) = (0, Box::new(OwnPaint::for_op(op)));
        // What Crop crops to when the object in front is a clip group: the region of its clipping path, so
        // that the art the clip group shows stays.
        let mut crop_region: Option<Box<Node>> = None;
        // The leaves of each member, and their places in the order of the objects.
        let member_shapes = |c: &Arc<Node>| {
            let mut lv = vec![];
            operand_leaves(doc, c, hook, nodes, Some(&paint), &mut lv);
            member_operands(doc, op, &paint, lv, &mut crop_region, &mut segments)
        };
        let has_shape = |(lv, _): &(Vec<Node>, Vec<usize>)| gives_shape(lv, options.precision);
        let gathered = from_painting_end(painting_end(op), stack.iter(), member_shapes, has_shape);
        let step = PathfinderStep { doc, e, op, after_paint, nodes, own_fill, style_of: &style_of };
        match step.run(&stack, gathered, &paint, crop_region, &mut taken_in) {
            Stepped::Pieces(pieces) => stack = pieces,
            Stepped::Nothing => return Some(vec![]),
            Stepped::Refused => return past_budget(nodes, taken_in),
        }
    }
    Some(stack)
}

/// The leaves `lv` of one member as operation `op` takes them, and their places in the order of the objects.
/// `crop_region` becomes the region that Crop crops to when the member is the one in front so far.
/// Gathering the leaves runs the operations inside the member, so this is a function of its own, which is not on
/// the stack then.
#[inline(never)]
fn member_operands(
    doc: Option<&Document>,
    op: PathfinderOp,
    paint: &OwnPaint,
    mut lv: Vec<Node>,
    crop_region: &mut Option<Box<Node>>,
    segments: &mut usize,
) -> (Vec<Node>, Vec<usize>) {
    clipped::drop_unfilled(paint, &mut lv);
    let order = paint.take_order(lv.len());
    let region = paint.take_crop_region(&lv, &order);
    if region.is_some() || order.iter().zip(&lv).any(|(&at, l)| at > 0 && shows_shape(l)) {
        *crop_region = region.map(Box::new);
    }
    (shaped_operand(doc, lv, is_shape_mode(op), segments), order)
}

/// A visible Pathfinder effect of a group, once the leaves of the members are gathered ([`pathfinder_pieces`]).
struct PathfinderStep<'a> {
    doc: Option<&'a Document>,
    e: &'a Effect,
    /// The operation of `e`.
    op: PathfinderOp,
    /// [`applies_after_paint`] of `e`.
    after_paint: bool,
    nodes: &'a SymbolNodes,
    /// The group has a visible fill of its own.
    own_fill: bool,
    /// The look of the area of a compound shape, which has no paint of its own.
    style_of: &'a dyn Fn(&Node) -> Option<Node>,
}

/// What a [`PathfinderStep`] leaves of the members.
enum Stepped {
    Pieces(Vec<Arc<Node>>),
    /// The operation leaves no shape.
    Nothing,
    /// It is past the budget, or the path operations refuse to combine the shapes.
    Refused,
}

impl PathfinderStep<'_> {
    /// The pieces that the effect makes of `gathered`, the leaves of each of `members` with their places in the
    /// order of the objects. `taken_in` is set once the effect has taken in the members.
    #[inline(never)]
    fn run(
        &self,
        members: &[Arc<Node>],
        gathered: Vec<(Vec<Node>, Vec<usize>)>,
        paint: &OwnPaint,
        crop_region: Option<Box<Node>>,
        taken_in: &mut bool,
    ) -> Stepped {
        let Self { doc, e, op, nodes, style_of, .. } = *self;
        let options = PathfinderEffectOptions::from_params(&e.params);
        let (mut all, mut orders): (Vec<Vec<Node>>, Vec<Vec<usize>>) = gathered.into_iter().unzip();
        let raised = if depends_on_order(op, all.iter().flatten().filter(|l| !has_no_points(l))) {
            paint.raise_copies(members.iter(), &mut all.iter_mut().map(Vec::as_mut_slice).collect::<Vec<_>>(), nodes);
            paint.take_raised()
        } else {
            vec![]
        };
        let raised = fitting_raised(all.iter().flatten().chain(crop_region.as_deref()), raised, nodes);
        let Some(raised) = raised.filter(|_| closing_edges_fit(op, all.iter().flatten())) else { return Stepped::Refused };
        *taken_in = true;
        // In the region of a clipping path, only Remove Unpainted Artwork of Divide goes by the shapes'
        // paint. The other operations take them in the order of the objects, whose effects they keep.
        let by_paint = !ON_SHAPES_ONLY.get() || (op == PathfinderOp::Divide && options.remove_unpainted);
        put_in_object_order(&mut all, &mut orders, by_paint);
        let front_is_object = crop_region.is_none();
        if op == PathfinderOp::Crop {
            match crop_region {
                Some(region) => all.push(vec![*region]),
                None => put_crop_object_last(&mut all, &orders),
            }
            // A path without points takes no part, so it is not the front object.
            for lv in &mut all {
                lv.retain(|l| !has_no_points(l) || is_empty_operand(l));
            }
        }
        // Crop crops to the front object of the member in front, also when that draws only strokes.
        let front = if op == PathfinderOp::Crop { all.iter().rposition(|lv| !lv.is_empty()) } else { None };
        if removes_strokes(op) {
            remove_member_strokes(&mut all, front);
        }
        let tidy = |path: PathData| tidied(path, &options);
        if self.after_paint && front_is_object {
            let kept = front.and_then(|i| all.get(i)).map(|lv| filled_front_object(lv, style_of, tidy)).unwrap_or_default();
            if !kept.is_empty() {
                return Stepped::Pieces(kept);
            }
        }
        let Ok(taken) = operand_shapes(op, all, front, options.precision) else { return Stepped::Refused };
        let Some(mut taken) = taken else { return Stepped::Nothing };
        cover_with_white_edges(op, doc, &mut taken.sources);
        let weaves = weaves_of_shapes(op, &raised, by_paint, &taken.shapes, &taken.sources);
        faces_of(doc, e, op, taken, &weaves, self.own_fill, style_of).map_or(Stepped::Refused, Stepped::Pieces)
    }
}

/// The traps that Trap effect `e` lays over `members`, for [`pathfinder_pieces`]. Empty when the effect cannot be
/// made whole, which is reported, and `None` past the budget.
#[inline(never)]
fn traps_over(doc: Option<&Document>, members: &[Arc<Node>], hook: Option<OutlineHook>, nodes: &SymbolNodes, e: &Effect) -> Option<Vec<Arc<Node>>> {
    let mut lv = vec![];
    // The live objects among the members stay live under the traps.
    let charges = RepeaterCharges::now();
    let paint = OwnPaint::default();
    leaves_of_each(doc, members, hook, nodes, Some(&paint), &mut lv);
    let lv = shaped_leaves(doc, lv, &mut 0);
    charges.take_back();
    let raised = fitting_raised(lv.iter(), paint.take_raised(), nodes)?;
    // The shapes have the opacity of the groups around them, but not their masks, and lose their own blend
    // mode in one that isolates it ([`within`]).
    let mut covers = HashMap::new();
    members.iter().for_each(|n| crate::trap::add_covers(n, crate::trap::Cover::Opaque, &mut covers));
    let (from, srcs): (Vec<&Node>, Vec<crate::trap::TrapSource>) = lv
        .iter()
        .filter_map(|l| {
            let (path, rule) = geometry(l)?;
            let shown = ShownGradients::of(doc, l);
            let source = crate::trap::TrapSource::of(path, rule, l, shown.as_ref().map_or(&*l.appearance, |s| &s.placed), doc);
            let cover = source.cover.max(covers.get(&l.id).copied().unwrap_or_default());
            Some((l, crate::trap::TrapSource { cover, ..source }))
        })
        .unzip();
    let options = crate::trap::TrapOptions::from_params(&e.params);
    let weaves = |taken: &[usize]| weaves_of(&raised, true, taken.iter().filter_map(|&i| from.get(i).copied()));
    let Some(made) = crate::trap::try_woven_traps(&srcs, &weaves, &options) else {
        crate::note_incomplete_effect();
        return Some(vec![]);
    };
    let id = |source: usize| from.get(source).map_or(NodeId(0), |l| l.id);
    Some(made.into_iter().map(|p| Arc::new(crate::trap::trap_node(id(p.from), p))).collect())
}

/// The faces that Pathfinder effect `e`, operation `op`, makes of `taken`, woven by `weaves`, for
/// [`pathfinder_pieces`]. `own_fill`: the group has a visible fill of its own. `style_of` gives the look of the
/// area of a compound shape. `None` when the path operations refuse the shapes, or the steps left for 3D geometry
/// run out.
#[inline(never)]
fn faces_of(
    doc: Option<&Document>,
    e: &Effect,
    op: PathfinderOp,
    taken: OperandShapes,
    weaves: &[po::Weave],
    own_fill: bool,
    style_of: &dyn Fn(&Node) -> Option<Node>,
) -> Option<Vec<Arc<Node>>> {
    let options = PathfinderEffectOptions::from_params(&e.params);
    let tidy = |path: PathData| tidied(path, &options);
    let OperandShapes { mut shapes, mut sources } = taken;
    if matches!(op, PathfinderOp::SoftMix | PathfinderOp::HardMix) {
        for source in &mut sources {
            if let Some(shown) = ShownGradients::of(doc, source) {
                source.appearance = shown.placed.into();
            }
        }
    }
    if op == PathfinderOp::SoftMix {
        let rate = mixing_rate(&e.params);
        let regions = po::regions_woven(&shapes, weaves, options.precision, po::WovenSplit::Order).into_iter();
        let faces = regions.filter(|r| !r.path.is_empty()).map(|r| Arc::new(soft_mix_face(tidy(r.path), &r.sources, rate, &shapes, &sources)));
        return Some(faces.collect());
    }
    if op == PathfinderOp::HardMix {
        let regions = po::regions_woven(&shapes, weaves, options.precision, po::WovenSplit::Front).into_iter();
        let faces = regions.filter(|r| !r.path.is_empty()).map(|r| Arc::new(hard_mix_face(tidy(r.path), &r.sources, &shapes, &sources)));
        return Some(faces.collect());
    }
    let own: Vec<u64> = shapes.iter().map(|s| s.key).collect();
    let joined = if op == PathfinderOp::Merge { join_alike(&mut shapes, &sources) } else { HashMap::new() };
    // Combine the original shapes if gap closing stops, and report the effect as incomplete.
    if close_shape_gaps(op, &mut shapes, options.precision).is_err() {
        crate::note_incomplete_effect();
    }
    let faces = combine_shapes(op, &shapes, weaves, options.precision).ok()?;
    if refused_divide(op, &shapes, &faces, options.precision) {
        return None;
    }
    // Divide and Outline Will Remove Unpainted Artwork: the pieces of members with no visible fill go.
    let unpainted = options.remove_unpainted
        && match op {
            PathfinderOp::Divide => !own_fill,
            PathfinderOp::Outline => true,
            _ => false,
        };
    let fill_sources: Vec<Option<Node>> = sources.iter().map(style_of).collect();
    let fill_source = |k: u64| fill_sources[k as usize].as_ref().unwrap_or(&sources[k as usize]);
    let outline = op == PathfinderOp::Outline;
    // The gradients that fit the sources stay where these show them. The one shape that a shape mode makes is new, so
    // they fit it.
    let shown_by = |(source, area_style): (&Node, Option<&Node>)| {
        if is_shape_mode(op) {
            return None;
        }
        let Some(style) = area_style.filter(|_| outline) else { return ShownGradients::of(doc, source) };
        let mut area = source.clone();
        area.appearance = style.appearance.clone();
        ShownGradients::of(doc, &area)
    };
    let shown: Vec<Option<ShownGradients>> = sources.iter().zip(fill_sources.iter().map(Option::as_ref)).map(shown_by).collect();
    let showing = || {
        let areas = weaves.iter().flat_map(|w| &w.raised).map(|r| &r.area);
        let paths: Vec<&PathData> = shapes.iter().map(|s| &s.path).chain(areas).collect();
        if !spend_union_work(&paths) {
            return None;
        }
        let merged = merged_from(&shapes, weaves, options.precision, &faces);
        if !spend_geometry_work(0) {
            return None;
        }
        Some(merged.unwrap_or_else(|_| {
            // The gradients then fit each piece.
            crate::note_incomplete_effect();
            vec![vec![]; faces.len()]
        }))
    };
    let shown_in = face_gradients(&faces, &own, &joined, &shown, showing)?;
    let kept = faces.into_iter().zip(shown_in).filter(|(r, _)| !r.path.is_empty() && !(unpainted && !has_visible_fill(fill_source(r.key))));
    let pieces = kept.map(|(r, gradients)| {
        let src = if outline { fill_source(r.key) } else { &sources[r.key as usize] };
        let front = joined.get(&r.key).and_then(|j| sources.get(shown_source(&r.path, j)?)).unwrap_or(src);
        let path = tidy(r.path);
        let look = piece_look(doc, &front.appearance, &gradients, &path, outline, options.precision);
        let mut piece = styled(front, &look, path, outline);
        // A stroke that Divide cuts up stays one for a later effect that removes strokes.
        let stroke = op == PathfinderOp::Divide && src.extras().shape_source.is_some_and(|s| s.stroke);
        crate::reshape::keep_source(&mut piece, None, stroke);
        Arc::new(piece)
    });
    Some(pieces.collect())
}

/// The gradients in `shown` of the shapes that each of `faces`, what a Pathfinder operation leaves of some shapes, is
/// a piece of: of one shape, or of those that show in it when Merge joins several. `shown` has those of each source,
/// `own` the source of each shape, and `joined` the keys that several shapes share. `showing` gives the places of the
/// shapes that show in each face ([`merged_from`]). It is called only when a face of several shapes has such
/// gradients, and `None` from it is `None` here.
fn face_gradients<'a>(
    faces: &[po::Shape],
    own: &[u64],
    joined: &HashMap<u64, Vec<Joined>>,
    shown: &'a [Option<ShownGradients>],
    showing: impl FnOnce() -> Option<Vec<Vec<usize>>>,
) -> Option<Vec<Vec<&'a ShownGradients>>> {
    let of_source = |k: u64| shown.get(k as usize).and_then(Option::as_ref);
    let spans = |face: &po::Shape| joined.contains_key(&face.key) && of_source(face.key).is_some();
    let showing = if faces.iter().any(spans) { showing()? } else { vec![] };
    let of_face = |(at, face): (usize, &po::Shape)| -> Vec<&'a ShownGradients> {
        if !spans(face) {
            return of_source(face.key).into_iter().collect();
        }
        showing.get(at).into_iter().flatten().filter_map(|i| of_source(*own.get(*i)?)).collect()
    };
    Some(faces.iter().enumerate().map(of_face).collect())
}

/// `path`, a result of a Pathfinder effect with `options`. With Remove Redundant Points it loses the anchors
/// that don't change its shape.
fn tidied(path: PathData, options: &PathfinderEffectOptions) -> PathData {
    if options.remove_redundant_points { po::remove_redundant_points(&path, options.precision) } else { path }
}

fn mixing_rate(params: &Value) -> f64 {
    crate::util::number(params, "mixingRate").filter(|r| *r > 0.0 && *r <= 100.0).map_or(0.5, |r| r / 100.0)
}

fn fill_cmyk(src: &Node) -> Option<[f32; 4]> {
    // The top fill that paints: a hidden fill adds no color.
    tinted_color(top_painting_fill(&src.appearance)?.paint()).map(|c| c.to_cmyk())
}

/// The color that a solid `paint` shows, at its tint.
fn tinted_color(paint: &Paint) -> Option<Color> {
    match paint {
        Paint::Solid { color, tint, .. } => Some(color.tinted(*tint)),
        _ => None,
    }
}

/// The color model that overlapping fills mix in: gray when all are gray, RGB when the others are RGB,
/// and CMYK otherwise.
#[derive(Clone, Copy)]
enum MixModel {
    Gray,
    Rgb,
    Cmyk,
}

impl MixModel {
    fn of(colors: &[Color]) -> Self {
        if colors.iter().all(|c| matches!(c, Color::Gray { .. })) {
            Self::Gray
        } else if colors.iter().all(|c| matches!(c, Color::Gray { .. } | Color::Rgb { .. })) {
            Self::Rgb
        } else {
            Self::Cmyk
        }
    }

    /// The amounts of ink in `color`: CMYK, black alone for gray, and what an RGB color lacks of red,
    /// green and blue.
    fn inks(self, color: Color) -> [f32; 4] {
        match (self, color) {
            (Self::Rgb, Color::Rgb { r, g, b }) => [1.0 - r, 1.0 - g, 1.0 - b, 0.0],
            (Self::Rgb, Color::Gray { k }) => [k, k, k, 0.0],
            _ => color.to_cmyk(),
        }
    }

    /// The color with the amounts of ink `inks` ([`Self::inks`]).
    fn color(self, [c, m, y, k]: [f32; 4]) -> Color {
        match self {
            Self::Gray => Color::Gray { k },
            Self::Rgb => Color::rgb(1.0 - c, 1.0 - m, 1.0 - y),
            Self::Cmyk => Color::cmyk(c, m, y, k),
        }
    }
}

/// The fill of a mixed face: the fills of the shapes `covering` it, back to front, in solid colors,
/// mixed by `mix` from their amounts of ink. A face with one fill keeps it, and so does one with a
/// gradient or pattern in front.
fn mixed_fill(covering: &[usize], shapes: &[po::Shape], sources: &[Node], mix: impl Fn(&[[f32; 4]]) -> [f32; 4]) -> Paint {
    let painting = |&si: &usize| top_painting_fill(&sources[shapes[si].key as usize].appearance).map(AppearanceItem::paint);
    let fills: Vec<&Paint> = covering.iter().filter_map(painting).collect();
    let Some(front) = fills.last() else { return Paint::None };
    let colors: Vec<Color> = fills.iter().filter_map(|p| tinted_color(p)).collect();
    if colors.len() < 2 || front.color().is_none() {
        return (*front).clone();
    }
    let model = MixModel::of(&colors);
    let inks: Vec<[f32; 4]> = colors.iter().map(|c| model.inks(*c)).collect();
    Paint::solid(model.color(mix(&inks)))
}

/// One face of a Soft Mix: the average of the fills, in which each fill weighs `rate` times as much as
/// the one in front of it; no stroke.
fn soft_mix_face(path: PathData, covering: &[usize], rate: f64, shapes: &[po::Shape], sources: &[Node]) -> Node {
    let mix = |inks: &[[f32; 4]]| {
        let (mut weight, mut total, mut sum) = (1.0f64, 0.0f64, [0.0f64; 4]);
        for ink in inks.iter().rev() {
            for (out, v) in sum.iter_mut().zip(ink) {
                *out += weight * f64::from(*v);
            }
            total += weight;
            weight *= rate;
        }
        sum.map(|v| (v / total) as f32)
    };
    soft_mix_styled(path, covering, shapes, sources, mixed_fill(covering, shapes, sources, mix))
}

/// One face of a Hard Mix: the highest amount of each ink in any of the fills; no stroke.
fn hard_mix_face(path: PathData, covering: &[usize], shapes: &[po::Shape], sources: &[Node]) -> Node {
    let mix = |inks: &[[f32; 4]]| inks.iter().fold([0.0f32; 4], |most, ink| std::array::from_fn(|i| most[i].max(ink[i])));
    soft_mix_styled(path, covering, shapes, sources, mixed_fill(covering, shapes, sources, mix))
}

fn soft_mix_styled(path: PathData, covering: &[usize], shapes: &[po::Shape], sources: &[Node], fill: Paint) -> Node {
    let top = covering.last().and_then(|&si| sources.get(shapes[si].key as usize));
    let mut n = Node::path(top.map_or(NodeId(0), |s| s.id), path, Appearance::basic(fill, Paint::None, 0.0));
    if let Some(src) = top {
        n.opacity = src.opacity;
        n.blend = src.blend;
        crate::marks::keep_letter_mark(src, &mut n);
    }
    n
}

/// The top fill of `a` that paints, or its top stroke that paints when no fill does.
fn shown_item(a: &Appearance) -> Option<&AppearanceItem> {
    top_painting_fill(a).or_else(|| a.items.iter().rev().find(|i| paints(i)))
}

fn is_container(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// The top fill of `a` that paints: hidden fills and fills of no paint are skipped.
fn top_painting_fill(a: &Appearance) -> Option<&AppearanceItem> {
    a.items.iter().rev().find(|i| i.is_fill() && paints(i))
}

/// Does `item` paint anything?
pub fn paints(item: &AppearanceItem) -> bool {
    item.visible() && paints_when_shown(item)
}

/// Does `item` paint anything ([`paints`]) when it is visible? A hidden fill or stroke can.
pub fn paints_when_shown(item: &AppearanceItem) -> bool {
    !item.paint().is_none()
        && match item {
            AppearanceItem::Stroke(s) => s.width > 0.0,
            AppearanceItem::Fill(_) => true,
        }
}

/// Does `item` draw anything: does it paint ([`paints`]), or is it a stroke of no weight whose own
/// effects create pixels without painted input, such as a Rasterize on white or an SVG filter with
/// a flood ([`crate::raster::item_paints_without_input`])? The effects that a symbol instance adds later
/// to the strokes in its art count while that art is made ([`crate::PendingRowEffects`]).
pub fn draws(item: &AppearanceItem) -> bool {
    let without_paint = || crate::raster::item_paints_without_input(item) || crate::PendingRowEffects::draw(item);
    paints(item) || (item.visible() && !item.paint().is_none() && without_paint())
}

/// Does `item` make a piece of its own when a path's fills and strokes are taken apart: does it
/// draw ([`draws`]), or does it stand for an open path that a vector file holds unpainted
/// ([`vectorcraft_doc::open_fills::OpenFill::Outline`])?
pub(crate) fn makes_piece(item: &AppearanceItem) -> bool {
    draws(item) || matches!(item, AppearanceItem::Fill(f) if matches!(f.open, open_fills::OpenFill::Outline { .. }))
}

/// Can the effects of `item`, a fill or stroke of `n`, change what `n` draws? Those of a visible
/// one that has a paint can, a stroke of no weight included (Rasterize's white background draws
/// for it), and those of any visible one of a symbol instance, whose art takes them on its own
/// fills and strokes.
pub fn draws_effects(n: &Node, item: &AppearanceItem) -> bool {
    item.visible() && (!item.paint().is_none() || matches!(n.kind, NodeKind::SymbolInstance { .. }))
}

/// Is `n` a path or compound path that draws nothing: without a fill or stroke that paints, or a visible
/// effect on it or on a visible fill or stroke?
pub fn is_unpainted_path(n: &Node) -> bool {
    let shown = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible);
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && !shown(&n.appearance.effects)
        && !n.appearance.items.iter().any(|i| paints(i) || (i.visible() && shown(i.effects())))
}

/// Is `n` a path or compound path that adds nothing to a page: [`is_unpainted_path`], or one whose fills
/// and strokes that paint are all at 0% opacity, with no effect that can draw there
/// ([`crate::paints_without_art`])? Any other visible effect than a raster one on the path itself counts
/// as drawing. A knockout group and a group that paints or reshapes its members still use its shape.
pub fn is_clear_path(n: &Node) -> bool {
    let draws = |e: &Effect| e.visible && (!crate::is_raster(&e.id) || crate::paints_without_art(e));
    let row_draws = |i: &AppearanceItem| {
        let effects = i.effects().iter().any(|e| if i.opacity() > 0.0 { e.visible } else { crate::paints_without_art(e) });
        i.visible() && ((i.opacity() > 0.0 && paints(i)) || effects)
    };
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && !n.appearance.effects.iter().any(draws)
        && !n.appearance.items.iter().any(row_draws)
}

/// Has `n` a visible fill that paints, as the Pathfinder panel's Remove Unpainted Artwork counts it?
pub(crate) fn has_visible_fill(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none()))
}

/// Do the own fills or strokes of `n`, a group or layer, draw anything ([`draws`])?
pub fn has_own_paint(n: &Node) -> bool {
    is_container(n) && n.appearance.items.iter().any(draws)
}

/// Does `n`, a group or layer, have an own stroke that shows?
pub(crate) fn has_own_stroke(n: &Node) -> bool {
    is_container(n) && n.appearance.items.iter().any(shows_stroke)
}

fn shows_stroke(i: &AppearanceItem) -> bool {
    !i.is_fill() && paints(i) && i.opacity() > 0.0
}

/// Does `n`, a group or layer, have an appearance of its own to evaluate: a fill or stroke that
/// draws, or a visible effect other than Pathfinder (evaluated by [`pathfinder_children`])? A clipping
/// layer that goes on clipping under its Pathfinder effect has one too ([`clips_result`]).
pub fn has_container_appearance(n: &Node) -> bool {
    is_container(n) && (has_own_paint(n) || clips_result(n) || n.appearance.effects.iter().any(|e| e.visible && !is_pathfinder(&e.id)))
}

/// Is `n` a clipping layer whose Pathfinder effects leave its members as they are, as Trap does? Its
/// clipping path clips the members and the traps over them ([`evaluate_container`]). An operation that
/// replaces the members ([`cuts_members`]) takes in the clipping path, and nothing clips its result.
pub fn clips_result(n: &Node) -> bool {
    n.clips() && has_pathfinder(n) && !cuts_members(n)
}

/// Does `n`, a group, have fills or strokes of its own that draw ([`draws`]), and no geometry or
/// Pathfinder effects, which change the art they paint?
pub fn has_plain_group_paint(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. }) && has_own_paint(n) && !crate::has_geometry(&n.appearance.effects) && !has_pathfinder(n)
}

/// `art`, a live object expanded for a writer, with the fills and strokes that the groups in it have
/// of their own ([`has_plain_group_paint`]) as art among their members ([`evaluate_container`]). A
/// step of a blend can have such paint when none of the blend's keys does, so baking the document
/// first ([`crate::bake_document`]) leaves none in the keys and does not reach the steps'.
///
/// Before the art is made, each fill and stroke of a group is charged the most objects it can make
/// ([`vectorcraft_doc::live::charge_generated`]): one for each shape it paints, and their group when
/// there are several. A live object left in `art`, which can give many shapes, is evaluated to count
/// them. `false` when that is refused: such a group keeps its paint as it is.
pub fn paint_groups(doc: Option<&Document>, art: &mut Node) -> bool {
    paint_groups_where(doc, art, |_| true)
}

/// Convert group paint only in subtrees accepted by `visit`.
pub(crate) fn paint_groups_where(doc: Option<&Document>, art: &mut Node, visit: fn(&Node) -> bool) -> bool {
    fn holds(n: &Node, visit: fn(&Node) -> bool) -> bool {
        visit(n) && (has_plain_group_paint(n) || n.children().is_some_and(|c| c.iter().any(|c| holds(c, visit))))
    }
    if !visit(art) {
        return true;
    }
    let mut painted = !has_plain_group_paint(art) || paint_group(doc, art);
    for c in art.children_mut().into_iter().flatten().filter(|c| holds(c, visit)) {
        painted &= paint_groups_where(doc, Arc::make_mut(c), visit);
    }
    painted
}

/// [`paint_groups`] for the fills and strokes of `art` itself, a group that has some.
fn paint_group(doc: Option<&Document>, art: &mut Node) -> bool {
    use vectorcraft_doc::live::{charge_generated, generation_refusals, is_live, without_second_charge};

    /// The most shapes of `n` that [`member_shapes`] gives, but for those of live objects: a clip
    /// group is one, its region.
    fn most_shapes(n: &Node) -> usize {
        match &n.kind {
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if !n.clips() => children.iter().map(|c| most_shapes(c)).sum(),
            _ => 1,
        }
    }
    /// Does [`member_shapes`] of `n` evaluate a live object? Not one inside a clip group.
    fn shapes_live_art(n: &Node) -> bool {
        match &n.kind {
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => !n.clips() && children.iter().any(|c| shapes_live_art(c)),
            _ => is_live(n),
        }
    }
    let refusals = generation_refusals();
    let live = shapes_live_art(art);
    let shapes = if live {
        // The members are evaluated again for the art, so the budgets for placed art start over.
        let (placed, nested, charges) = (PlacedTotal::placed(), crate::bake::nested_counts(), RepeaterCharges::now());
        let shapes = member_shapes(doc, art).len();
        charges.take_back();
        PlacedTotal::restore(placed);
        crate::bake::restore_nested(nested);
        shapes
    } else {
        most_shapes(art)
    };
    let rows = art.appearance.items.iter().filter(|i| draws(i)).count();
    // A live member that does not fit would leave its shapes out of the paint.
    if generation_refusals() != refusals || !charge_generated(rows.saturating_mul(shapes + usize::from(shapes > 1))) {
        return false;
    }
    let evaluated = if live { without_second_charge(refusals, || evaluate_container(doc, art)) } else { evaluate_container(doc, art) };
    if let Some(evaluated) = evaluated {
        *art = evaluated;
    }
    true
}

/// [`crate::outline_object`] for a member of a compound shape or a Pathfinder operation. `None` for a
/// symbol instance while an export bakes a clipping path, whose region instances add nothing to.
fn member_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    member_art_within(doc, n, None)
}

/// [`member_art`], with `None` for an instance whose art `fits` turns down before it is placed
/// ([`crate::live::outline_object_within`]).
fn member_art_within(doc: Option<&Document>, n: &Node, fits: Option<&dyn Fn(u64) -> bool>) -> Option<Node> {
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) && crate::bake::baking_clipping_path() {
        return None;
    }
    crate::live::outline_object_within(doc, n, fits)
}

/// The regions a group's or layer's own fills paint, in document space, each with its fill rule
/// ([`own_paint_shapes`] gives those of its strokes too): every visible member path and compound path,
/// type as its glyph outlines and live objects evaluated; a compound shape as its area, with the symbol
/// instances among its members as their symbols' art from `doc`; a clip group or clipping layer (`n`
/// itself or one among its members) as the region its clipping path clips to ([`crate::clip::clip_outline`]), so members
/// it hides add nothing. Images and other symbol instances, also those drawn with their own effects
/// ([`crate::reshape::is_drawn_image`], [`vectorcraft_doc::NodeExtras::drawn_instance`]) or bent by an
/// envelope ([`vectorcraft_doc::NodeExtras::symbol_art`]), the art marked as that of an instance
/// ([`vectorcraft_doc::NodeExtras::operand_instance`]) and guides add nothing. Nor does the art of a
/// distorted image or an image that a Warp effect or an envelope bends, except in a clipping path. A Repeat
/// counts the Repeats in the art of `doc`'s symbols that its instances show toward its instance
/// budget.
pub fn member_shapes(doc: Option<&Document>, n: &Node) -> Vec<(PathData, FillRule)> {
    shapes_in(doc, n, None)
}

/// [`member_shapes`] for the own strokes of `n`: type gives the outside of its letters, which its own
/// strokes follow too ([`crate::type_outline`]).
fn member_stroke_shapes(doc: Option<&Document>, n: &Node) -> Shapes {
    let _stroked = crate::TypeOnOnePath::stroked();
    member_shapes(doc, n)
}

/// What the own fills and strokes of a group or layer paint ([`own_paint_shapes`]).
pub struct OwnPaintShapes {
    /// The shapes of the fills, and those of the strokes without [`Self::strokes`].
    shapes: Shapes,
    /// The places in [`Self::shapes`] of the open outlines that a fill closes
    /// ([`shapes_for_container_paint`]).
    open_outlines: Vec<usize>,
    /// The shapes of the strokes where type can give them others than the fills.
    strokes: Option<Shapes>,
}

impl OwnPaintShapes {
    /// The shapes that `item` paints.
    pub fn of(&self, item: &AppearanceItem) -> &[(PathData, FillRule)] {
        self.strokes.as_ref().filter(|_| !item.is_fill()).unwrap_or(&self.shapes)
    }
}

/// What the own fills and strokes of the group or layer `n` that `keep` picks paint: the fills
/// [`member_shapes`], and the strokes the same shapes, with type as the outside of its letters.
pub fn own_paint_shapes(doc: Option<&Document>, n: &Node, keep: impl Fn(&AppearanceItem) -> bool) -> OwnPaintShapes {
    shapes_of_rows(doc, &[n], n, keep, ReshapedShapes::default())
}

/// The shapes of the own fills and strokes of a group or layer that its geometry effects moved apart
/// from the members it draws ([`draw_container_paint_members`]).
#[derive(Default)]
struct ReshapedShapes {
    /// The shapes of the fills, which the strokes paint too when `strokes` has none, with the places of
    /// their open outlines ([`shapes_for_container_paint`]).
    fills: Option<(Shapes, Vec<usize>)>,
    strokes: Option<Shapes>,
}

/// [`own_paint_shapes`] of `n` with the shapes of the groups `art`. The type and the live objects in them
/// are outlined for the fills and strokes with one budget charge. The shapes in `reshaped` take the
/// place of those of `art`.
fn shapes_of_rows(
    doc: Option<&Document>,
    art: &[&Node],
    n: &Node,
    keep: impl Fn(&AppearanceItem) -> bool,
    reshaped: ReshapedShapes,
) -> OwnPaintShapes {
    let fills = || shapes_for_container_paint(doc, art);
    let paints = |fill: bool| n.appearance.items.iter().any(|i| i.is_fill() == fill && keep(i));
    match reshaped {
        ReshapedShapes { fills: Some((shapes, open_outlines)), strokes } => return OwnPaintShapes { shapes, open_outlines, strokes },
        ReshapedShapes { fills: None, strokes: Some(strokes) } => {
            let (shapes, open_outlines) = if paints(true) { fills() } else { Default::default() };
            return OwnPaintShapes { shapes, open_outlines, strokes: Some(strokes) };
        }
        ReshapedShapes { fills: None, strokes: None } => {}
    }
    let outlined = |n: &&Node| crate::bake::holds_type(n) || vectorcraft_doc::live::subtree_has_live(n);
    let strokes = || -> Shapes { art.iter().flat_map(|n| member_stroke_shapes(doc, n)).collect() };
    if !paints(false) || !art.iter().any(outlined) {
        let (shapes, open_outlines) = fills();
        return OwnPaintShapes { shapes, open_outlines, strokes: None };
    }
    if !paints(true) {
        return OwnPaintShapes { shapes: strokes(), open_outlines: vec![], strokes: None };
    }
    let start = Charged::now();
    let (shapes, open_outlines) = fills();
    OwnPaintShapes { shapes, open_outlines, strokes: Some(start.again(strokes)) }
}

/// [`member_shapes`], or with `paint` the shapes for [`add_own_paint`]: type without a fill or stroke
/// of its own above its characters is then one path for each run, as its art has them, and the
/// objects of each compound shape count in `paint`. A compound shape is worked out once more here than
/// for its own part in the operation, so nested ones multiply; past the budget they add nothing.
fn shapes_in(doc: Option<&Document>, n: &Node, paint: Option<&SymbolNodes>) -> Vec<(PathData, FillRule)> {
    let mut shapes = vec![];
    visit_member_shapes(doc, n, paint, &mut |shape, _| shapes.push(shape));
    shapes
}

/// Visit the shapes of [`shapes_in`] in order, with the open-outline mark from each shape's source.
fn visit_member_shapes(doc: Option<&Document>, n: &Node, paint: Option<&SymbolNodes>, out: &mut dyn FnMut((PathData, FillRule), bool)) {
    // `live` is the count of placed art that the live objects so far have reached. They share one total,
    // which leaves the areas of the compound shapes between them their own.
    fn push(doc: Option<&Document>, n: &Node, paint: Option<&SymbolNodes>, out: &mut dyn FnMut((PathData, FillRule), bool), live: &mut Option<u64>) {
        let extras = n.extras();
        let instance = extras.symbol_art || extras.operand_instance || extras.drawn_instance;
        // The copy of a raised member is no operand of its own: the member is beside it.
        let copy = paint.is_some() && extras.raised_copy;
        if !n.visible || instance || copy || crate::reshape::is_drawn_image(n) {
            return;
        }
        // In a clipping path the pieces of an image are part of the region.
        if !makes_region() && (is_bare_warp_piece(n) || is_distorted_image_art(n)) {
            return;
        }
        match &n.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
                crate::reshape::leaf_geometry(n).into_iter().for_each(|shape| out(shape, extras.open_outline));
            }
            NodeKind::Group { .. } if n.is_compound_shape() => {
                let hook = |c: &Node| member_art(doc, c);
                let area = match paint {
                    Some(nodes) if !nodes.charge_with_masks(n) => return,
                    Some(nodes) => {
                        let charges = RepeaterCharges::now();
                        compound_shape_area_in(doc, n, Some(&hook), nodes).inspect_err(|_| charges.take_back()).ok()
                    }
                    None => compound_shape_area(doc, n, Some(&hook)),
                };
                match area {
                    Some(area) => out((area, FillRule::NonZero), false),
                    None => members(doc, n, paint, out, live),
                }
            }
            NodeKind::Text(_) => {
                let above = n.appearance.split_contents().1;
                if paint.is_some() && !above.iter().any(paints) {
                    crate::type_combine::letter_shapes(doc, n).into_iter().for_each(|shape| out(shape, false));
                } else {
                    let stroked = paint.is_some() && crate::reshape::follows_a_stroke(above, false);
                    let letters = crate::type_combine::letters_outline(doc, n, stroked).filter(|path| !path.is_empty());
                    letters.into_iter().for_each(|path| out((path, FillRule::NonZero), false));
                }
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } => members(doc, n, paint, out, live),
            _ if vectorcraft_doc::live::is_live(n) => {
                let total = art_total(n);
                if let (Some(_), Some(made)) = (&total, *live) {
                    PlacedTotal::restore((made, PlacedTotal::placed().1));
                }
                let art = crate::reshape::outlined_members(doc, n);
                if total.is_some() {
                    *live = Some(PlacedTotal::placed().0);
                }
                drop(total);
                members(doc, &art, paint, out, live);
            }
            _ => {}
        }
    }
    fn members(
        doc: Option<&Document>,
        n: &Node,
        paint: Option<&SymbolNodes>,
        out: &mut dyn FnMut((PathData, FillRule), bool),
        live: &mut Option<u64>,
    ) {
        // A clip group whose clipping type's strokes paint around it is outlined as that clip
        // group: the strokes outside the clip add nothing.
        if let Some(inner) = crate::reshape::painted_clip_inner(n) {
            return members(doc, inner, paint, out, live);
        }
        // A clip group shows its members only inside its clipping path: its outline is that
        // region, not the clipped members' own shapes, which may reach far outside it (#7289).
        if n.clips() {
            let clip = n.clipping_path();
            // The clipping path takes part in an operation as its own shapes, and the region it clips
            // to can have them in another form.
            if ON_SHAPES_ONLY.get() {
                clip.into_iter().for_each(|c| push(doc, c, paint, out, live));
                return;
            }
            let outline = if crate::TypeOnOnePath::is_stroke_only() { crate::clip::clip_stroke_outline } else { crate::clip::clip_outline };
            clip.and_then(|c| outline(c)).into_iter().for_each(|(bp, rule)| out((PathData::from_bezpath(&bp), rule), false));
            return;
        }
        let stored = n.clip_paint_bounds();
        // The original shapes of a Shaper group are not drawn, so they are no part of a region.
        let sources = usize::from(ON_SHAPES_ONLY.get() && n.extras().shaper.is_some());
        for c in n.children().into_iter().flatten().skip(sources).filter(|c| stored.is_none_or(|bounds| !bounds.excludes_node(c))) {
            push(doc, c, paint, out, live);
        }
    }
    let _refused = RefusedScope::enter_drawing(doc);
    let _paths = crate::reshape::PathShapes::enter();
    // The shapes are taken from the art as it is, with nothing left to apply.
    let _applied = crate::reshape::KeptLiveEffects::set(false);
    let _shapes = crate::TypeOnOnePath::enter();
    // The crop marks that copies among the members carry are no shape of theirs.
    members(doc, &crate::without_carried_marks(n), paint, out, &mut None);
}

/// A path node of `id` on `path` (filled under `rule`) painted by `ap`.
pub(crate) fn shape_node(id: NodeId, path: PathData, rule: FillRule, ap: Appearance) -> Node {
    let mut n = Node::path(id, path, ap);
    if let NodeKind::Path { rule: r, .. } = &mut n.kind {
        *r = rule;
    }
    n
}

/// One of a container's own fills or strokes as art: `item` painting every shape of `shapes`, an
/// unplaced gradient placed across `bounds` (the whole group). Several shapes share the item's
/// opacity and blend mode as one layer, as one fill would, and each has them on its own item for a
/// mix ([`Mixing`]), whose faces do not take them. An item with a Rasterize on white, or one that takes
/// it later from a symbol instance ([`crate::PendingRowEffects`]), keeps them on each path too, where
/// they fade and blend its paint and not the white background ([`crate::raster::fades_only_paint`]).
/// In a knockout group, a fill or stroke with an opacity of its own knocks out the art below it as far as
/// it paints. The opacity of an object does that only where it defines the knockout shape
/// ([`Node::knockout_shape`]), so the group of several shapes has that setting on.
/// `None` when there are no shapes.
pub(crate) fn item_art(id: NodeId, item: &AppearanceItem, shapes: &[(PathData, FillRule)], bounds: Option<Rect>) -> Option<Node> {
    #[cfg(test)]
    SHAPES_PAINTED.with(|n| n.set(n.get() + shapes.len()));
    if shapes.is_empty() {
        return None;
    }
    let mut ap = Appearance { items: vec![item.clone()], ..Default::default() };
    if let Some(b) = bounds {
        ap.pin_gradients(b);
    }
    if let [(path, rule)] = shapes {
        return Some(shape_node(id, path.clone(), *rule, ap));
    }
    let shared = !MIXING.get() && !crate::raster::fades_only_paint(crate::PendingRowEffects::on(item).as_ref().unwrap_or(item));
    if shared {
        match &mut ap.items[0] {
            AppearanceItem::Fill(f) => (f.opacity, f.blend) = (1.0, Default::default()),
            AppearanceItem::Stroke(s) => (s.opacity, s.blend) = (1.0, Default::default()),
        }
    }
    let children = shapes.iter().map(|(p, r)| Arc::new(shape_node(id, p.clone(), *r, ap.clone()))).collect();
    let mut g = Node::group(id, children);
    if shared {
        (g.opacity, g.blend, g.knockout_shape) = (item.opacity(), item.blend(), item.opacity() < 1.0);
    }
    Some(g)
}

/// The shapes of [`member_shapes`].
type Shapes = Vec<(PathData, FillRule)>;

/// Can geometry effect `e` close an open subpath?
pub(crate) fn can_close(e: &vectorcraft_doc::Effect) -> bool {
    e.visible && crate::is_geometry(&e.id) && !open_fills::keeps_ends(&e.id)
}

/// Is `test` true of a member of the group or layer `n` whose own effects can close a subpath that its
/// fill leaves out? Not of the clipping path of a clip group, nor of the members that a Pathfinder
/// operation joins. `test` goes first, because to know what an operation joins can take a search through
/// the art of symbols and placed documents.
fn any_parted_member(doc: Option<&Document>, n: &Node, test: impl Fn(&Node) -> bool) -> bool {
    let (members, clip_at) = if is_container(n) { (n.children(), n.clipping_path_index()) } else { (None, None) };
    members.into_iter().flatten().enumerate().any(|(i, c)| clip_at != Some(i) && test(c) && !open_fills::joins_members(doc, c))
}

/// Has an object in the group or layer `n`, or in a live object there, an effect that can close an
/// open subpath?
fn members_close(doc: Option<&Document>, n: &Node) -> bool {
    let closes = |c: &Node| c.appearance.effects.iter().any(can_close);
    let in_live = |c: &Node| {
        let mut found = false;
        if vectorcraft_doc::live::is_live(c) {
            c.walk(&mut |m| found |= closes(m));
        }
        found
    };
    any_parted_member(doc, n, |c| closes(c) || in_live(c) || members_close(doc, c))
}

/// The counts of the art made so far, saved before an evaluation whose work may be discarded, such as
/// that of members whose closed subpaths or stroke shapes require another evaluation.
#[derive(Clone, Copy)]
struct Charged {
    refusals: u64,
    placed: (u64, u64),
    nested: (u64, u64),
    inlines: crate::reshape::InlineCounts,
}

impl Charged {
    fn now() -> Self {
        Self {
            refusals: generation_refusals(),
            placed: PlacedTotal::placed(),
            nested: crate::bake::nested_counts(),
            inlines: crate::reshape::inline_counts(),
        }
    }

    fn restore_counts(self) {
        PlacedTotal::restore(self.placed);
        crate::bake::restore_nested(self.nested);
        crate::reshape::set_inline_counts(self.inlines);
    }

    /// Run `f`, which evaluates the members again, with the room their first evaluation had, and count
    /// only the first ([`without_second_charge`]).
    fn again<T>(self, f: impl FnOnce() -> T) -> T {
        let after = Self::now();
        self.restore_counts();
        let out = without_second_charge(self.refusals, f);
        after.restore_counts();
        out
    }
}

/// What the own fills of the group or layer `n` with [`CLOSED_PARTS`] that `keep` picks paint when a
/// geometry effect of `n` or of an object in it can close an open subpath: the subpaths that are closed
/// before that effect. `owner`: `n` with all its effects, those that apply after this art included.
/// `None` when the fills can go by the subpaths of the art as it is drawn.
fn closed_member_shapes(doc: Option<&Document>, n: &Node, owner: &Node, keep: fn(&AppearanceItem) -> bool) -> Option<Shapes> {
    if !n.appearance.items.iter().any(|i| keep(i) && open_fills::fills_only_closed(i)) || has_pathfinder(n) {
        return None;
    }
    if !n.appearance.effects.iter().any(can_close) && !members_close(doc, n) {
        return None;
    }
    let mut art = n.clone();
    take_sublayer_guides(&mut art, &mut vec![], &Node::is_ruler_guide);
    {
        let _later = crate::raster::LaterGroups::enter(owner);
        // What the live members draw and the other members share one total of placed art.
        let _total = PlacedTotal::enter();
        let _fills = (!crate::type_paths::reshapes_member_paths(owner))
            .then(|| (crate::TypeOnOnePath::filled(), crate::type_paths::LettersAlone::enter(&art)));
        // The effects of the live members can close a subpath too, so they apply after the cut.
        art = crate::reshape::outlined_members_keeping_effects(doc, &art);
        keep_closed_parts(doc, &mut art);
        members_as_drawn(doc, &mut art);
    }
    let effects = art.appearance.effects.clone();
    let fx: Vec<&vectorcraft_doc::Effect> = effects.iter().filter(|e| e.visible && crate::is_geometry(&e.id)).collect();
    crate::reshape::reshape_leaves_carrying(&mut art, &fx, &effects, ArtOf::MEMBERS, doc);
    let mut shapes = member_shapes(doc, &art);
    shapes.retain(|(path, _)| !path.is_empty());
    Some(shapes)
}

/// Give `n` [`CLOSED_PARTS`] right before its first effect that can close an open subpath, or after
/// its last effect: the effects before it measure the whole of `n`. When an object in the group or
/// layer `n` closes one first, or `n` clips, its members get the effect instead, and the effects of `n`
/// measure all its art, which is there hidden. When other effects follow the one that closes it, `n`
/// becomes what they make of its closed subpaths ([`closed_art`]).
fn keep_closed_parts(doc: Option<&Document>, n: &mut Node) {
    fn within(doc: Option<&Document>, n: &Node) -> bool {
        members_close(doc, n) || is_container(n) && (n.clips() || any_parted_member(doc, n, |c| within(doc, c)))
    }
    if !within(doc, n) {
        if let Some(art) = closed_art(doc, n) {
            *n = art;
            return;
        }
        let effects = &mut n.appearance.effects;
        let at = effects.iter().position(can_close).unwrap_or(effects.len());
        effects.insert(at, vectorcraft_doc::Effect { id: CLOSED_PARTS.into(), params: Value::Null, visible: true });
        return;
    }
    let measured = !crate::reshape::geometry_effects(n).is_empty();
    if measured && let NodeKind::Layer { children, clip, .. } = &mut n.kind {
        // A layer is measured without its hidden members, and a group with them.
        let (mut children, clip) = (std::mem::take(children), *clip);
        children.retain(|c| c.visible);
        n.kind = NodeKind::Group { children, clip };
    }
    let whole = measured.then(|| {
        let mut whole = Node::group(n.id, n.children().cloned().unwrap_or_default());
        members_as_drawn(doc, &mut whole);
        whole.visible = false;
        whole
    });
    let clip_at = n.clipping_path_index();
    let Some(members) = n.children_mut() else { return };
    // A plug-in's effect can close a clipping path too.
    let area = |c: &Node| open_fills::clips_to_area(c) || c.appearance.effects.iter().any(|e| can_close(e) && !open_fills::keeps_open(&e.id));
    for (i, c) in members.iter_mut().enumerate() {
        if !open_fills::joins_members(doc, c) && !(clip_at == Some(i) && area(c)) {
            keep_closed_parts(doc, Arc::make_mut(c));
        }
    }
    members.extend(whole.map(Arc::new));
}

/// What the geometry effects of `n`, a path, group or layer, make of the subpaths that are closed
/// before the first of them that can close an open one, as a group of paths: the effects after that one
/// measure all of `n` ([`closed_shapes`]). `None` when no geometry effect follows it, and for an object
/// whose effects are not applied to its outline alone.
fn closed_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let mut fx = n.appearance.effects.iter().filter(|e| e.visible && crate::is_geometry(&e.id)).skip_while(|e| !can_close(e));
    if fx.nth(1).is_none() || n.appearance.items.iter().any(|i| paints(i) && crate::has_geometry(i.effects())) {
        return None;
    }
    let mut m = if is_container(n) {
        if crate::has_solid(n) || crate::has_revolve(n) || crate::reshape::copied_container_raster_at(n).is_some() {
            return None;
        }
        n.clone()
    } else {
        let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        if !path || n.is_clipping_path() || !crate::reshape::has_own_effects_art(n) || crate::reshape::copied_raster_at(n).is_some() {
            return None;
        }
        let mut leaf = n.clone();
        leaf.appearance.effects.clear();
        leaf.visible = true;
        Node::group(n.id, vec![Arc::new(leaf)])
    };
    members_as_drawn(doc, &mut m);
    let shapes = closed_shapes(doc, n, m).into_iter().filter(|(path, _)| !path.is_empty());
    let mut art = Node::group(n.id, shapes.map(|(path, rule)| Arc::new(shape_node(n.id, path, rule, Appearance::default()))).collect());
    art.visible = n.visible;
    Some(art)
}

/// The members of a container that [`take_held_guides`] visits, by index, each with the same for
/// its own members. A ruler guide's entry is empty, whether its container is a layer or a group; a
/// container's is not.
#[derive(Default)]
struct HeldGuides(Vec<(usize, HeldGuides)>);

/// The members of `n` that are ruler guides (`is_guide`), and those holding one at any depth, in
/// order. Every member at every depth is looked at once: a sublayer or group with no guide of its
/// own is still looked into, and a guide directly in a group counts as one in a layer does. A
/// member holding no guide gets no entry.
fn held_guides(n: &Node, is_guide: &impl Fn(&Node) -> bool) -> HeldGuides {
    let mut held = vec![];
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        if is_guide(c) {
            held.push((i, HeldGuides::default()));
            continue;
        }
        let inner = held_guides(c, is_guide);
        if !inner.0.is_empty() {
            held.push((i, inner));
        }
    }
    HeldGuides(held)
}

/// Move the ruler guides of `n` and of its members that [`held_guides`] found (`held`) to `out`:
/// those of `n` first, in order, then those of each member in turn. A guide taken from a hidden or
/// locked container, or from one inside such a container, is hidden or locked itself. Only the
/// containers in `held` are copied, and only those are visited.
fn take_held_guides(n: &mut Node, held: HeldGuides, out: &mut Vec<Arc<Node>>, hidden: bool, locked: bool) {
    let Some(ch) = n.children_mut() else { return };
    let (mut own, mut deeper) = (vec![], vec![]);
    for (i, inner) in held.0 {
        if inner.0.is_empty() {
            own.push(i);
            continue;
        }
        let Some(c) = ch.get_mut(i) else { continue };
        let c = Arc::make_mut(c);
        let (hidden, locked) = (hidden || !c.visible, locked || c.locked);
        take_held_guides(c, inner, &mut deeper, hidden, locked);
    }
    if !own.is_empty() {
        let mut own = own.into_iter().peekable();
        for (i, mut c) in std::mem::take(ch).into_iter().enumerate() {
            if own.next_if_eq(&i).is_none() {
                ch.push(c);
                continue;
            }
            if hidden || locked {
                let g = Arc::make_mut(&mut c);
                g.visible &= !hidden;
                g.locked |= locked;
            }
            out.push(c);
        }
    }
    out.append(&mut deeper);
}

/// Move the ruler guides of `n` and those held at any depth by the sublayers and groups among its
/// members to `out`, in order: a container's own guides, then those of its members. A sublayer or
/// group with no guide of its own still gives up those of its members. A guide taken from a hidden
/// or locked sublayer or group, or from one inside such a container, is hidden or locked itself.
/// Each member at every depth is looked at once (`is_guide`), and only containers holding a guide
/// are copied.
fn take_sublayer_guides(n: &mut Node, out: &mut Vec<Arc<Node>>, is_guide: &impl Fn(&Node) -> bool) {
    let held = held_guides(n, is_guide);
    take_held_guides(n, held, out, false, false);
}

/// Take the original shapes that a Shaper group keeps as its first member out of `art`, that group
/// or art made from it: they are not drawn. `art` then holds only what the group draws and is no
/// Shaper group. Other art stays as it is, the Shaper groups among its members included.
pub(crate) fn drop_shaper_sources(art: &mut Node) {
    take_shaper_sources(art);
}

/// [`drop_shaper_sources`] that returns the original shapes it takes out.
fn take_shaper_sources(art: &mut Node) -> Option<Arc<Node>> {
    art.extras().shaper.as_ref()?;
    art.extras_mut().shaper = None;
    if art.clips() {
        return None;
    }
    art.children_mut().filter(|ch| !ch.is_empty()).map(|ch| ch.remove(0))
}

/// What [`prepare_container`] makes of a container: `m`, its art, in which a Shaper group with own
/// fills or strokes that become art (`paint`) still has its original shapes, whose geometry they
/// paint too. When only hidden ones do and a Transform effect makes copies, those shapes are in
/// `sources` instead, reshaped as the art was.
struct PreparedContainer {
    m: Node,
    sources: Option<Node>,
    /// The shapes for the own fills and strokes when they go by separate type outlines.
    reshaped: ReshapedShapes,
    guides: Vec<Arc<Node>>,
    paint: bool,
    carry: crate::Carry,
    /// The container before its geometry effects, where they can close an open subpath and it has
    /// own fills that paint only closed ones: [`closed_shapes`] finds what those fills paint. With it,
    /// [`vectorcraft_doc::live::generation_refusals`] at that point.
    before_effects: Option<(Node, u64)>,
}

/// The shapes that the own fills painting only closed subpaths paint in container `n`: what its
/// geometry effects make of the subpaths that were closed before the first effect that can close an
/// open one. `m`: `n` before those effects.
fn closed_shapes(doc: Option<&Document>, n: &Node, mut m: Node) -> Vec<(PathData, FillRule)> {
    let fx = crate::reshape::geometry_effects(n);
    let first = fx.iter().position(|e| !open_fills::keeps_ends(&e.id)).unwrap_or(fx.len());
    let (before, rest) = fx.split_at(first);
    // An effect can go by the place of a subpath in its path (the noise of Roughen), so a path of open
    // and closed subpaths stays whole while the effects keep those places.
    let along = rest.iter().position(|e| !open_fills::keeps_places(&e.id)).unwrap_or(rest.len());
    let (along, from) = rest.split_at(along);
    // The effects measure the raster effects as the Transform effects that ran left them, as in the pass
    // that draws the members.
    let mut ran = n.appearance.effects.clone();
    let mut measured = MeasuredArt::take(&mut m);
    // With art to measure, each effect that makes copies runs apart, so that its copies can be counted.
    let counted = measured.is_some();
    let apart = |e: &vectorcraft_doc::Effect| counted && crate::raster::holds_back(e);
    let mut reshape = |m: &mut Node, fx: &[&vectorcraft_doc::Effect]| {
        let place = |e: &&vectorcraft_doc::Effect| n.appearance.effects.iter().position(|x| std::ptr::eq(x, *e));
        for fx in fx.chunk_by(|a, b| !apart(a) && !apart(b)) {
            let places: Vec<usize> = fx.iter().filter_map(place).collect();
            let fx: Vec<_> = places.iter().filter_map(|&i| ran.get(i)).collect();
            measured.lend(m);
            let before = fx.first().and_then(|e| measured.before_copies(e, m));
            let carry = crate::reshape::reshape_leaves_carrying(m, &fx, &ran, ArtOf::MEMBERS, doc);
            carry.hide_skipped(&mut ran);
            // The Transform effects left out are hidden now.
            for e in places.iter().filter_map(|&i| ran.get(i)).filter(|e| e.visible) {
                measured.follow(e, &ran, ArtOf::MEMBERS, doc);
            }
            measured.keep_with_equal_copies(before, m);
        }
    };
    reshape(&mut m, before);
    clear_open_marks(&mut m);
    let mut mixed = vec![];
    mark_open_parts(&mut m, &mut mixed);
    reshape(&mut m, along);
    split_mixed_paths(&mut m, &mixed);
    reshape(&mut m, from);
    if hide_open_parts(&mut m) { member_shapes(doc, &m) } else { vec![] }
}

/// The subpaths of a path of open and closed ones, as [`mark_open_parts`] finds it.
struct Mixed {
    count: usize,
    /// The places of the closed ones.
    closed: Vec<usize>,
    /// Both without the subpaths that have no anchors ([`crate::geometry::places_without_empty`]).
    drawn: Option<(Vec<usize>, usize)>,
}

/// Is `c` named with a mark of [`mark_open_parts`]?
fn has_open_mark(c: &Node) -> bool {
    c.name.as_deref().is_some_and(|name| name.starts_with(open_fills::OPEN_PARTS))
}

/// Which path of [`mark_open_parts`]'s `mixed` `c` is, or holds the copies of.
fn mixed_mark(c: &Node) -> Option<usize> {
    c.name.as_deref()?.strip_prefix(open_fills::OPEN_PARTS)?.strip_prefix('#')?.parse().ok()
}

/// Take the name off the members of `n` whose own name is a mark of [`mark_open_parts`].
fn clear_open_marks(n: &mut Node) {
    let marked = has_open_mark;
    let mut found = false;
    n.walk(&mut |c| found |= marked(c));
    if !found {
        return;
    }
    for c in n.children_mut().into_iter().flatten() {
        if marked(c) {
            Arc::make_mut(c).name = None;
        }
        if is_container(c) {
            clear_open_marks(Arc::make_mut(c));
        }
    }
}

/// Mark the open subpaths of the paths in `n`, for [`hide_open_parts`] to find them whatever shape an
/// effect gives them. The mark is their name, which the group of an effect's copies or pieces takes
/// too, so no member may have that name of its own ([`clear_open_marks`]). A path of open and closed
/// subpaths goes to `mixed`, with its place there as its mark ([`split_mixed_paths`]). A group that is a
/// clipping path stays as it is: its members make one area together.
fn mark_open_parts(n: &mut Node, mixed: &mut Vec<Mixed>) {
    let clip_at = n.clipping_path_index();
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        if is_container(c) {
            if !c.is_compound_shape() && Some(i) != clip_at {
                mark_open_parts(Arc::make_mut(c), mixed);
            }
            continue;
        }
        if matches!(c.kind, NodeKind::Path { guide: true, .. }) {
            continue;
        }
        let Some((path, _)) = crate::reshape::leaf_geometry(c) else { continue };
        let count = path.subpaths.len();
        let closed: Vec<usize> = path.subpaths.iter().enumerate().filter(|(_, sp)| sp.closed).map(|(i, _)| i).collect();
        if closed.len() == count {
            continue;
        }
        let mark = if closed.is_empty() {
            open_fills::OPEN_PARTS.to_string()
        } else {
            let drawn = crate::geometry::places_without_empty(&closed, &path);
            mixed.push(Mixed { count, closed, drawn });
            format!("{}#{}", open_fills::OPEN_PARTS, mixed.len() - 1)
        };
        Arc::make_mut(c).name = Some(mark);
    }
}

/// Make each path in `n` that [`mark_open_parts`] put in `mixed`, or each copy that an effect made of
/// it, a group of two paths: the marked one of its open subpaths and the one of its closed ones, as they
/// were when it was marked.
fn split_mixed_paths(n: &mut Node, mixed: &[Mixed]) {
    if mixed.is_empty() {
        return;
    }
    for c in n.children_mut().into_iter().flatten() {
        if let Some(of) = mixed_mark(c).and_then(|i| mixed.get(i)) {
            split_mixed_path(Arc::make_mut(c), of);
        } else if is_container(c) {
            split_mixed_paths(Arc::make_mut(c), mixed);
        }
    }
}

/// [`split_mixed_paths`] of `n`, the path `of` or art of its copies.
fn split_mixed_path(n: &mut Node, of: &Mixed) {
    n.name = None;
    let Some((path, rule)) = crate::reshape::leaf_geometry(n) else {
        for c in n.children_mut().into_iter().flatten() {
            split_mixed_path(Arc::make_mut(c), of);
        }
        return;
    };
    let mut is_closed: Vec<bool> = path.subpaths.iter().map(|sp| sp.closed).collect();
    let drawn = of.drawn.as_ref().filter(|_| !crate::geometry::has_empty(&path));
    let (closed, count) = drawn.map_or((&of.closed, of.count), |(closed, count)| (closed, *count));
    if let Some(places) = crate::geometry::followed_places(Some(closed), count, is_closed.len()) {
        is_closed.fill(false);
        for i in places {
            if let Some(closed) = is_closed.get_mut(i) {
                *closed = true;
            }
        }
    }
    let part = |closed: bool| {
        let subpaths = path.subpaths.iter().zip(&is_closed).filter(|(_, is)| **is == closed).map(|(sp, _)| sp.clone()).collect();
        shape_node(n.id, PathData { subpaths }, rule, (*n.appearance).clone())
    };
    let mut open = part(false);
    open.name = Some(open_fills::OPEN_PARTS.to_string());
    let mut both = Node::group(n.id, vec![Arc::new(open), Arc::new(part(true))]);
    both.visible = n.visible;
    both.set_clipping_path(n.is_clipping_path());
    *n = both;
}

/// Hide the paths in `n` that [`mark_open_parts`] marked, and the clip groups whose clipping path is
/// one. False when that is the clipping path of `n` itself.
fn hide_open_parts(n: &mut Node) -> bool {
    let clip_at = n.clipping_path_index();
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        let marked = c.name.as_deref() == Some(open_fills::OPEN_PARTS);
        if marked && Some(i) == clip_at {
            return false;
        }
        if marked || (is_container(c) && !c.is_compound_shape() && !hide_open_parts(Arc::make_mut(c))) {
            Arc::make_mut(c).visible = false;
        }
    }
    true
}

/// Outline the members of `m` and apply their own effects. The Transform effects of `owner` also
/// carry the members' raster effects. The placed type images, live art, and other members share
/// one total of placed art.
fn draw_container_members(doc: Option<&Document>, owner: &Node, m: &mut Node, pathfinder: bool) {
    let _later = crate::raster::LaterGroups::enter(owner);
    let _painted = crate::reshape::PaintedType::enter(owner);
    let _total = PlacedTotal::enter();
    if !pathfinder {
        if crate::type_paths::groups_paint_first(owner) {
            paint_groups_of_type(doc, m);
        }
        crate::member_images::place_type_members(doc, m);
    }
    *m = crate::member_images::without_places(|| crate::reshape::outlined_members(doc, m));
    crate::reshape::restore_clip_appearance(m);
    members_as_drawn(doc, m);
}

/// Draw the groups and layers in `n` that hold type and have fills and strokes of their own, at any depth
/// of its groups and layers, before the type in `n` is outlined. Their type then has its fill and its stroke
/// on paths of their own, as it has in one without own paint. Those with an effect on an own fill or stroke
/// that draws keep theirs, and so do those that take their members as shapes and those in a group or layer
/// that does more than place them ([`crate::type_paths::places_groups`], which the caller checks for `n`).
/// Art taken for its shapes alone stays as it is: own fills and strokes would add shapes to it. `false` when
/// a limit refuses some of the art: the groups and layers left stay as they are.
pub(crate) fn paint_groups_of_type(doc: Option<&Document>, n: &mut Node) -> bool {
    use crate::type_paths::{places_groups, reshapes_member_paths};

    if takes_shapes_alone() {
        return true;
    }
    let has_effect = |i: &AppearanceItem| draws(i) && i.effects().iter().any(|e| e.visible);
    let clip = n.clipping_path_index();
    let Some(members) = n.children_mut() else { return true };
    for (i, c) in members.iter_mut().enumerate() {
        let drawn = is_container(c) && Some(i) != clip && !c.draws_nothing();
        let own_paint = has_own_paint(c);
        let paints = if own_paint { !reshapes_member_paths(c) && !c.appearance.items.iter().any(has_effect) } else { places_groups(c) };
        if !drawn || !paints || !crate::bake::holds_type(c) {
            continue;
        }
        if own_paint {
            // The Transform effects around it that make copies copy what it draws.
            let _apart = crate::TypeOnOnePath::separate();
            let Some(art) = own_paint_art(doc, c) else { return false };
            *c = Arc::new(art);
        } else {
            let _later = crate::reshape::later_effects_of(c);
            if !paint_groups_of_type(doc, Arc::make_mut(c)) {
                return false;
            }
        }
    }
    true
}

/// The art of the group or layer `n`, which holds type: its members drawn with their own effects and its
/// Transform effects, and its own fills and strokes as paths ([`draw_container_paint_members`]). `None`
/// when a limit refuses some of the art, which then takes nothing from the limits.
fn own_paint_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let keep: fn(&AppearanceItem) -> bool = |i| paints_when_shown(i) || draws(i);
    let refusals = generation_refusals();
    let art = || {
        let mut placed = std::borrow::Cow::Borrowed(n);
        if crate::reshape::geometry_effects(n).is_empty() {
            // A Transform effect that leaves everything where it is draws the members and takes the shapes
            // of the own fills and strokes from them, as the effects around `n` have them. It comes first,
            // so that no raster effect of `n` goes through it.
            let still = Effect { id: "distort.transform".into(), params: Value::Object(serde_json::Map::new()), visible: true };
            placed.to_mut().appearance.effects.insert(0, still);
        }
        evaluate_container_rows(doc, &placed, keep)
    };
    let whole = |_: &Node| generation_refusals() == refusals && vectorcraft_doc::live::reserve_placement_work(|| 0);
    crate::member_images::undoing_places(|| crate::live::undoing(|| replaced(n, art).filter(whole).ok_or(()))).ok()
}

/// Draw the members and, when the container's effects only place them, outline them separately
/// for an own stroke that shows and, when they hold type, for the own fills. The type drawn then has its
/// fills and strokes on paths of their own. Members already outlined for the fills or the strokes of a
/// container around this one supply both sets of shapes. The separate shapes take the same effects
/// about the drawn members' bounds. The member evaluations share a budget charge.
fn draw_container_paint_members(
    doc: Option<&Document>,
    owner: &Node,
    m: &mut Node,
    fx: &[&Effect],
    pathfinder: bool,
    keep: fn(&AppearanceItem) -> bool,
) -> ReshapedShapes {
    use crate::TypeOnOnePath;
    use crate::type_paths::{LettersAlone, OwnPaintApart, effects_take_paths, reshapes_member_paths};

    let kept = |pick: fn(&AppearanceItem) -> bool| owner.appearance.items.iter().any(|i| keep(i) && pick(i));
    let separate = !TypeOnOnePath::is_for_one_paint() && kept(|_| true) && !effects_take_paths(owner);
    let holds_type = separate && crate::bake::holds_type(m);
    let strokes = separate && kept(shows_stroke) && (holds_type || vectorcraft_doc::live::subtree_has_live(m));
    let apart = holds_type && !reshapes_member_paths(owner);
    // Strokes that show nothing paint the shapes of the fills when no stroke has shapes of its own.
    let fills = apart && (!strokes || kept(AppearanceItem::is_fill));
    let source = (strokes || fills).then(|| (m.clone(), Charged::now()));
    {
        let _apart = apart.then(|| OwnPaintApart::enter(owner));
        draw_container_members(doc, owner, m, pathfinder);
    }
    let Some((source, before)) = source else { return ReshapedShapes::default() };
    let drawn: &Node = m;
    // Only the art that is drawn counts the images it places.
    let shapes = |stroked: bool| {
        let mut art = source.clone();
        {
            let _paths = if stroked { TypeOnOnePath::stroked() } else { TypeOnOnePath::filled() };
            let _letters = apart.then(|| LettersAlone::enter(&art));
            draw_container_members(doc, owner, &mut art, pathfinder);
        }
        crate::reshape::reshape_leaves_as(&mut art, drawn.clone(), fx, &owner.appearance.effects, ArtOf::MEMBERS, doc);
        if stroked { (member_stroke_shapes(doc, &art), vec![]) } else { shapes_for_container_paint(doc, &[&art]) }
    };
    let reshaped = |stroked: bool| before.again(|| without_places(|| shapes(stroked)));
    ReshapedShapes { fills: fills.then(|| reshaped(false)), strokes: strokes.then(|| reshaped(true).0) }
}

/// Evaluate the container's members and retain its carried appearance for rendering and for
/// freezing missing stored placements. `keep` picks the own rows that become art
/// ([`evaluate_container_rows`]).
fn prepare_container(doc: Option<&Document>, n: &Node, keep: fn(&AppearanceItem) -> bool) -> Option<PreparedContainer> {
    if !is_container(n) {
        return None;
    }
    let pathfinder = has_pathfinder(n);
    // The original shapes of a Shaper group take no part in its operation, and the art that leaves is
    // no Shaper group, whose first member would not be drawn.
    let mut shown = std::borrow::Cow::Borrowed(n);
    if pathfinder && n.extras().shaper.is_some() {
        drop_shaper_sources(shown.to_mut());
    }
    let n: &Node = &shown;
    let fx = crate::reshape::geometry_effects(n);
    let paint = n.appearance.items.iter().any(keep);
    if !pathfinder && fx.is_empty() && !paint {
        return None;
    }
    let mut m = n.clone();
    if !paint {
        drop_shaper_sources(&mut m);
    }
    let mut carry = crate::Carry::default();
    let mut sources = None;
    let mut reshaped = ReshapedShapes::default();
    let mut before_effects = None;
    // Its ruler guides take no part: they go back above the evaluated art at the end. With effects
    // that replace or copy the art, so do its guides among the art and those in its sublayers and
    // groups, which would otherwise go with that art: they stay on `n`, in order, hidden and
    // locked as their containers were.
    let mut guides = vec![];
    if pathfinder || !fx.is_empty() {
        take_sublayer_guides(&mut m, &mut guides, &Node::is_ruler_guide);
    } else if let Some(ch) = m.children_mut() {
        guides = ch.split_off(Node::guide_run_start(ch));
    }
    if pathfinder {
        combine_members(doc, &mut m);
    }
    if !fx.is_empty() {
        reshaped = draw_container_paint_members(doc, n, &mut m, &fx, pathfinder, keep);
        // Art without a visible fill or stroke of its own can be copied whole, which leaves out the
        // original shapes that the hidden ones paint too: the shapes take the effects on their own.
        if paint
            && !has_own_paint(n)
            && crate::reshape::geometry_makes_copies(&n.appearance.effects)
            && let Some(shapes) = take_shaper_sources(&mut m)
        {
            let mut shapes = Node::group(n.id, vec![shapes]);
            crate::reshape::reshape_leaves_as(&mut shapes, m.clone(), &fx, &n.appearance.effects, ArtOf::MEMBERS, doc);
            sources = Some(shapes);
        }
        // An effect that can close an open subpath runs on the members before the group's own fills
        // paint them, so which subpaths those fills leave out is settled before the first such effect.
        if n.appearance.items.iter().any(open_fills::fills_only_closed) && fx.iter().any(|e| !open_fills::keeps_ends(&e.id)) {
            before_effects = Some((m.clone(), generation_refusals()));
        }
        carry = crate::reshape::reshape_leaves_carrying(&mut m, &fx, &n.appearance.effects, ArtOf::group(n), doc);
        // The group's own fills and strokes paint the members as a whole: their gradients follow
        // the effects as the members' do.
        if paint && carry.moves(&m.appearance) {
            carry.apply(&mut m.appearance);
        }
        // Its raster effects follow only the Transform effects that ran.
        carry.hide_skipped(&mut m.appearance.effects);
    }
    m.appearance.effects = crate::raster::without_geometry(&m.appearance.effects, n.id.0);
    m.appearance.effects.retain(|e| !is_pathfinder(&e.id));
    // No effect is left to use it.
    MeasuredArt::take(&mut m);
    Some(PreparedContainer { m, sources, reshaped, guides, paint, carry, before_effects })
}

/// `n`, a group or layer, as plain art: its Pathfinder effects evaluated, its geometry effects
/// reshaping all its members as one piece (the whole art's bounds as their reference box) after
/// the members' own geometry and Pathfinder effects ([`members_as_drawn`]), and its
/// own fills and strokes turned into art painting the members' geometry ([`own_paint_shapes`]) below
/// the members (after a clipping path) or above them, as its contents slot says. Its
/// transparency, opacity mask and raster effects stay. `None` when it has none of these. Live
/// objects among the members are evaluated with the symbols of `doc` (see [`member_shapes`]), and
/// a Pathfinder operation or compound shape takes the symbol instances among its members as their
/// symbols' art from `doc`. A Transform effect that makes copies with raster effects listed before
/// it gives each copy those raster effects ([`copied_container`]). With `doc`, the members' 3D effects
/// are drawn before the geometry effects of `n` ([`with_three_d_members_drawn`]). The original shapes
/// that a Shaper group keeps take part only in what its own fills and strokes paint, and with a
/// Pathfinder effect, whose result those paint, not there either: the art holds the shapes the group
/// draws and is no Shaper group. The art of a clipping layer whose members a Pathfinder effect
/// replaces ([`cuts_members`]) does not clip: every piece draws, as without other effects.
/// `None` as well when the placement work limit refuses the art of its own fills and strokes.
pub fn evaluate_container(doc: Option<&Document>, n: &Node) -> Option<Node> {
    evaluate_container_rows(doc, n, draws)
}

/// Evaluate a container, charging for the nodes its paint rows make before creating them. A hidden
/// row makes hidden paint, as [`evaluate_container_rows`] says.
/// Returns `None` if the rows exceed the generation budget or a Transform effect copies the container.
pub fn evaluate_container_with_paint_budget(doc: Option<&Document>, n: &Node) -> Option<Node> {
    // The rows left out are dropped, so a stroke of no weight whose effects draw is one to keep.
    evaluate_container_carrying(doc, n, None, |i| paints_when_shown(i) || draws(i), true, false).map(|(art, _)| art)
}

/// [`evaluate_container`] that makes art of the own fills and strokes of `n` that `keep` picks, at
/// their place in the paint order. A hidden one ([`paints_when_shown`]) makes paths whose one fill or
/// stroke is hidden: they draw nothing, but count toward the effects budget and the bounds that the
/// effects measure like the other paths. Live objects in `n` that the generation budget refuses stay
/// ([`keeping_refused`]).
pub fn evaluate_container_rows(doc: Option<&Document>, n: &Node, keep: fn(&AppearanceItem) -> bool) -> Option<Node> {
    keeping_refused(n, || evaluate_container_carrying(doc, n, None, keep, false, false).map(|(art, _)| art))
}

/// Group or layer `n` as the shapes of a solid ([`SolidShapes`]): its members after its Pathfinder and
/// geometry effects, which read its stroke as they do in [`evaluate_container`]. Its fills and strokes stay
/// on it, and their gradients follow the effects. Those of a clip group whose clipping type paints strokes
/// stay on the clip group in it ([`crate::reshape::painted_clip_inner`]). `None` when `n` has no such effects.
fn evaluate_for_solid(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let mut own = n.clone();
    crate::reshape::restore_clip_appearance(&mut own);
    keeping_refused(n, || {
        let (mut art, carry) = evaluate_container_carrying(doc, n, None, |_| false, false, false)?;
        if crate::reshape::copied_container_raster_at(&own).is_some() {
            // Each copy is a group of its own with the raster effects, and has the fills and strokes.
            for copy in art.children_mut().into_iter().flatten().filter(|c| is_container(c)) {
                keep_solid_paint(Arc::make_mut(copy), &own, &carry);
            }
        } else {
            keep_solid_paint(&mut art, &own, &carry);
        }
        Some(art)
    })
}

/// Give `art`, made by the effects of a group or layer, the fills and strokes of `own`, with their gradients
/// where `carry` has them, unless it has kept them. They go on the clip group in it that
/// [`crate::reshape::painted_clip_inner`] finds, if any.
fn keep_solid_paint(art: &mut Node, own: &Node, carry: &crate::Carry) {
    let painted = match crate::reshape::painted_clip_inner_at(art) {
        Some(at) => art.children_mut().and_then(|children| children.get_mut(at)).map(|c| &mut Arc::make_mut(c).appearance),
        None => Some(&mut art.appearance),
    };
    let Some(painted) = painted.filter(|a| a.items.is_empty()) else { return };
    painted.items.clone_from(&own.appearance.items);
    painted.contents_index = own.appearance.contents_index;
    if carry.moves(painted) {
        carry.apply(painted);
    }
}

/// Is the art evaluated now taken for its shapes alone: an operand, or part of a clipping path?
fn takes_shapes_alone() -> bool {
    OPERAND_ART.get() || IN_REGION.get() || crate::reshape::PathShapes::on()
}

/// The art that `evaluate` makes of group or layer `n`. A live object in `n` that the generation budget
/// refuses stays live and draws without the effects around it ([`put_back_refused`]), except in art of
/// which the shapes alone are taken: an operand or part of a clipping path.
pub(crate) fn keeping_refused(n: &Node, evaluate: impl FnOnce() -> Option<Node>) -> Option<Node> {
    let refusals = generation_refusals();
    let art = evaluate()?;
    if generation_refusals() == refusals || takes_shapes_alone() {
        return Some(art);
    }
    let Some(whole) = put_back_refused(n, &art) else { return Some(art) };
    crate::reshape::note_unexpanded_live_art();
    Some(whole)
}

/// `art`, what evaluation makes of group or layer `n`, with the live objects of `n` back in place of the
/// empty groups that live evaluation makes of those it refuses, at any depth of its groups and layers.
/// Those in a clipping path, the operands of a Pathfinder effect and the objects that a Transform effect
/// copies are left out: each copy of a live object would be evaluated with a budget of its own. So are
/// members of one group that share an id, which the art does not tell apart. `None` when nothing is put
/// back.
fn put_back_refused(n: &Node, art: &Node) -> Option<Node> {
    if !is_container(n) || has_pathfinder(n) || crate::reshape::geometry_makes_copies(&n.appearance.effects) {
        return None;
    }
    let clip = n.clipping_path_index();
    let mut sources: HashMap<NodeId, Option<&Arc<Node>>> = HashMap::new();
    for (_, c) in n.children()?.iter().enumerate().filter(|(i, _)| Some(*i) != clip) {
        sources.entry(c.id).and_modify(|other| *other = None).or_insert(Some(c));
    }
    let mut out: Option<Node> = None;
    for (i, c) in art.children()?.iter().enumerate().filter(|(_, c)| is_container(c)) {
        let member = match sources.get(&c.id).copied().flatten() {
            Some(source) if vectorcraft_doc::live::is_live(source) => {
                c.children().is_some_and(|members| members.is_empty()).then(|| Arc::clone(source))
            }
            Some(source) => put_back_refused(source, c).map(Arc::new),
            // The clip group of painted type has the id of the group that holds it and the strokes.
            None if c.id == n.id && c.clips() => put_back_refused(n, c).map(Arc::new),
            None => None,
        };
        if let Some(member) = member
            && let Some(slot) = out.get_or_insert_with(|| art.clone()).children_mut().and_then(|ch| ch.get_mut(i))
        {
            *slot = member;
        }
    }
    out
}

/// `solids`, the art that a 3D effect of an object builds, after the geometry effects listed after
/// the 3D effect ([`evaluate_container`]). When each copy that a Transform effect makes of the solids
/// carries the raster effects listed before that Transform effect ([`crate::copies_carry_raster`]),
/// also the effects left to draw once around all the copies. With `None`, the object's own raster
/// effects draw around the art and no copy carries them. The copies have no crop marks
/// ([`crate::marks::solids_without_marks`]).
pub fn finish_solids(doc: Option<&Document>, solids: Node) -> (Node, Option<Vec<Effect>>) {
    let solids = crate::marks::solids_without_marks(solids);
    let carried = crate::copies_carry_raster(&solids);
    let art = evaluate_container(doc, &solids).unwrap_or(solids);
    let around = carried.then(|| art.appearance.effects.clone());
    (art, around)
}

/// Do the copies of the solids that `n`'s own 3D effect builds carry raster effects of `n`
/// ([`finish_solids`])? They do when the 3D effect builds solids and the effects it leaves on them
/// split at a Transform effect listed after it ([`crate::copies_carry_raster`]). This does not build
/// the solids.
pub fn solids_may_carry_raster(n: &Node) -> bool {
    let effects = &n.appearance.effects;
    // Checked first: this runs for every object measured or drawn.
    if !effects.iter().any(|e| e.visible && crate::raster::carried(&e.id)) {
        return false;
    }
    let at = |found: fn(&str) -> bool| effects.iter().position(|e| e.visible && found(&e.id));
    // Revolve builds the solids of an object that also has another 3D effect.
    let Some(index) = at(crate::is_revolve).or_else(|| at(crate::is_three_d)) else { return false };
    crate::geometry_makes_copies(effects.get(index..).unwrap_or_default())
        && crate::copies_carry_raster(&crate::marks::solids_without_marks(crate::solids::built_group(n, index, vec![])))
}

/// [`evaluate_container_rows`], and the Transform effects of `n` left out of the art
/// ([`crate::Carry::hide_skipped`]). `given`: the shapes that the fills of `n` with [`CLOSED_PARTS`]
/// paint when `n` holds its members as they are drawn already ([`closed_member_shapes`]). `settled`: an
/// effect that runs on the art afterward can close an open subpath, so those fills paint the closed
/// subpaths alone.
pub(crate) fn evaluate_container_carrying(
    doc: Option<&Document>,
    n: &Node,
    given: Option<&[(PathData, FillRule)]>,
    keep: fn(&AppearanceItem) -> bool,
    budget_paint: bool,
    settled: bool,
) -> Option<(Node, crate::Carry)> {
    if !is_container(n) {
        return None;
    }
    let _refused = RefusedScope::enter_drawing(doc);
    with_three_d_members_drawn(doc, n, |n| evaluated_container(doc, n, given, keep, budget_paint, settled))
}

/// [`evaluate_container`] of `n`, a plain group that stands for a live object. As in the art of live objects
/// ([`crate::reshape::reshape`]), its effects run before the 3D effects of its direct members, and after
/// those of the members of a group in it with geometry effects of its own.
pub(crate) fn evaluate_live_container(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let _refused = RefusedScope::enter_drawing(doc);
    evaluated_container(doc, n, None, draws, false, false).map(|(art, _)| art)
}

/// How the geometry effects of `n`, a group or layer, or a plain group that stands for a live object with
/// `live`, moved its members when they are evaluated as the canvas draws them ([`evaluate_container`],
/// [`evaluate_live_container`]). `None` when `n` has no such effects.
pub(crate) fn container_carry(doc: Option<&Document>, n: &Node, live: bool) -> Option<crate::Carry> {
    let evaluated = if live {
        let _refused = RefusedScope::enter_drawing(doc);
        evaluated_container(doc, n, None, |_| false, false, false)
    } else {
        evaluate_container_carrying(doc, n, None, |_| false, false, false)
    };
    evaluated.map(|(_, carry)| carry)
}

/// How many of `shapes` the fill or stroke `i` paints. A fill with [`CLOSED_PARTS`] paints `closed` of
/// them when that is known.
fn painted_shapes(i: &AppearanceItem, shapes: &OwnPaintShapes, closed: Option<usize>) -> usize {
    closed.filter(|_| open_fills::fills_only_closed(i)).unwrap_or(shapes.of(i).len())
}

/// Reserve placement work for the art of the fills and strokes of `n` that `keep` picks, before it is
/// made: each one paints its shapes ([`painted_shapes`]) in a group.
fn reserve_paint_rows(n: &Node, keep: fn(&AppearanceItem) -> bool, shapes: &OwnPaintShapes, closed: Option<usize>) -> bool {
    vectorcraft_doc::live::reserve_placement_work(|| {
        let rows = n.appearance.items.iter().filter(|i| keep(i));
        rows.fold(0usize, |total, i| total.saturating_add(painted_shapes(i, shapes, closed)).saturating_add(1))
    })
}

/// Count each path and the group that holds the paths when a row paints more than one shape.
fn charge_paint_rows(n: &Node, keep: fn(&AppearanceItem) -> bool, shapes: &OwnPaintShapes, closed: Option<usize>) -> bool {
    let nodes = n.appearance.items.iter().filter(|i| keep(i)).fold(0usize, |total, i| {
        let count = painted_shapes(i, shapes, closed);
        total.saturating_add(count).saturating_add(usize::from(count > 1))
    });
    vectorcraft_doc::live::charge_generated(nodes)
}

thread_local! {
    /// How many [`PaintRows`] are held.
    static PAINT_ROWS: Cell<u32> = const { Cell::new(0) };
}

/// While held, the art that evaluating a group or layer on this thread makes of each of its own fills
/// and strokes is marked with that group or layer ([`vectorcraft_doc::NodeExtras::paint_row_of`]). The
/// mark stays where baking gives that art ids of its own.
#[must_use]
pub struct PaintRows(());

impl PaintRows {
    pub fn mark() -> Self {
        PAINT_ROWS.set(PAINT_ROWS.get().saturating_add(1));
        Self(())
    }
}

impl Drop for PaintRows {
    fn drop(&mut self) {
        PAINT_ROWS.set(PAINT_ROWS.get().saturating_sub(1));
    }
}

/// The closed subpaths of `shapes`, without the shapes that have none.
fn closed_subpaths(shapes: &[(PathData, FillRule)]) -> Shapes {
    let closed = |(path, rule): &(PathData, FillRule)| Some((open_fills::parts(CLOSED_PARTS, path)?, *rule));
    shapes.iter().filter_map(closed).filter(|(path, _)| !path.is_empty()).collect()
}

/// [`evaluate_container_carrying`] of `n` with the 3D effects that its members still have left on them.
fn evaluated_container(
    doc: Option<&Document>,
    n: &Node,
    given: Option<&[(PathData, FillRule)]>,
    keep: fn(&AppearanceItem) -> bool,
    budget_paint: bool,
    settled: bool,
) -> Option<(Node, crate::Carry)> {
    // The fills and strokes of a clip group taken apart paint what its geometry effects made of it.
    let taken_apart = crate::reshape::painted_clip_inner(n).is_some() && !crate::reshape::geometry_effects(n).is_empty();
    let restored = taken_apart.then(|| {
        let mut whole = n.clone();
        crate::reshape::restore_clip_appearance(&mut whole);
        whole
    });
    let n = restored.as_ref().unwrap_or(n);
    if let Some(t) = crate::reshape::copied_container_raster_at(n) {
        return (!budget_paint).then(|| copied_container(doc, n, t, keep, settled));
    }
    let before = Charged::now();
    let PreparedContainer { mut m, sources, reshaped, guides, paint, carry, before_effects } = prepare_container(doc, n, keep)?;
    if paint {
        // A clip group whose clipping type paints strokes is now a group of a clip group and those
        // strokes ([`crate::reshape::paint_type_clip`]): its own fills and strokes paint inside
        // that clip group. So do those of such a group that is evaluated again. Such groups among
        // the members are measured as their clip groups.
        let wrapped = crate::reshape::painted_clip_inner(&m).is_some();
        // Members that are still live here (under traps, or past a Pathfinder's budget) stay live.
        let charges = RepeaterCharges::now();
        let shaped: Vec<&Node> = sources.iter().chain([&m]).collect();
        let shapes = shapes_of_rows(doc, &shaped, &m, keep, reshaped);
        drop_shaper_sources(&mut m);
        let bounds = crate::reshape::clip_bounds(doc, &m);
        charges.take_back();
        // The members went through the effects once already, and the budgets were charged for it.
        // Objects in `n` can close paths before the effects of `n` do.
        let closes = given.is_none() && members_close(doc, n) && !crate::reshape::geometry_effects(n).is_empty();
        let own = if closes { before.again(|| without_places(|| closed_member_shapes(doc, n, n, keep))) } else { None };
        let before_effects = before_effects.filter(|_| given.is_none());
        let own = own.or_else(|| before_effects.map(|(m, refusals)| without_second_charge(refusals, || without_places(|| closed_shapes(doc, n, m)))));
        let own = own.or_else(|| (settled && given.is_none()).then(|| closed_subpaths(&shapes.shapes)));
        let closed = own.as_deref().or(given);
        if !reserve_paint_rows(&m, keep, &shapes, closed.map(<[_]>::len)) {
            return None;
        }
        if budget_paint && !charge_paint_rows(&m, keep, &shapes, closed.map(<[_]>::len)) {
            return None;
        }
        let painted = |i: &AppearanceItem| match closed {
            Some(closed) if open_fills::fills_only_closed(i) => {
                // Settled before the effects, which can open a closed subpath too (Dashes).
                let mut i = i.clone();
                i.effects_mut().retain(|e| e.id != CLOSED_PARTS);
                item_art(n.id, &i, closed, bounds)
            }
            _ => {
                let mut art = item_art(n.id, i, shapes.of(i), bounds)?;
                if i.is_fill() {
                    mark_open_outlines(&mut art, &shapes.open_outlines);
                }
                Some(art)
            }
        };
        let art = |items: &[AppearanceItem]| -> Vec<Arc<Node>> {
            let sourced = items.iter().filter(|i| keep(i)).filter_map(|i| {
                let mut art = painted(i)?;
                crate::reshape::keep_source(&mut art, None, !i.is_fill());
                if PAINT_ROWS.get() > 0 {
                    art.extras_mut().paint_row_of = Some(n.id);
                }
                if n.id == NodeId(0) {
                    flag_own_paint(&mut art);
                }
                Some(Arc::new(art))
            });
            sourced.collect()
        };
        let (below, above) = m.appearance.split_contents();
        let (below, above) = (art(below), art(above));
        // Art below the contents takes the place of a Shaper group's original shapes.
        drop_shaper_sources(&mut m);
        let inner_at = if wrapped { crate::reshape::painted_clip_inner_at(&m) } else { None };
        let target = if let Some(at) = inner_at { m.children_mut().and_then(|ch| ch.get_mut(at)).map(Arc::make_mut) } else { Some(&mut m) };
        // Below the members the clipping path clips: above the clipping path only when it is the
        // bottom member.
        let at = target.as_deref().map_or(0, |t| usize::from(t.clipping_path_index() == Some(0)));
        if let Some(ch) = target.and_then(Node::children_mut) {
            let at = at.min(ch.len());
            ch.splice(at..at, below);
            ch.extend(above);
        }
    }
    m.appearance.items.clear();
    m.appearance.contents_index = None;
    if let Some(ch) = m.children_mut() {
        ch.extend(guides);
    }
    Some((m, carry))
}

/// The shapes that the fills of a container with the groups `art` paint, with the places of the open
/// outlines among them.
fn shapes_for_container_paint(doc: Option<&Document>, art: &[&Node]) -> (Shapes, Vec<usize>) {
    let (mut shapes, mut outlines) = (vec![], vec![]);
    for container in art {
        visit_member_shapes(doc, container, None, &mut |shape, outlined| {
            if outlined && is_open(&shape.0) {
                outlines.push(shapes.len());
            }
            shapes.push(shape);
        });
    }
    (shapes, outlines)
}

/// Carry the open-outline marks to the corresponding fill paths made by [`item_art`].
fn mark_open_outlines(art: &mut Node, outlines: &[usize]) {
    if let Some(children) = art.children_mut() {
        for &i in outlines {
            Arc::make_mut(&mut children[i]).extras_mut().open_outline = true;
        }
    } else if !outlines.is_empty() {
        art.extras_mut().open_outline = true;
    }
}

/// Replace the members of `m`, a compound shape or a group or layer with a Pathfinder effect, by
/// what its Pathfinder effects make of them ([`pathfinder_children`]). The area of a compound shape
/// is art then: drawn again, `m` is no compound shape of its own. The original shapes of a Shaper
/// group take no part, and `m` is no Shaper group after. The clipping path of a clipping layer is one
/// of the members that an operation combines ([`cuts_members`]), so `m` does not clip what replaces
/// them, nor the members themselves past the operation's budget. Trap alone keeps the members, and
/// the layer goes on clipping them. A clip group has no such effect to run ([`has_pathfinder`]). `false`
/// when the operation gives the members as they are ([`pathfinder_result`]).
fn combine_members(doc: Option<&Document>, m: &mut Node) -> bool {
    drop_shaper_sources(m);
    let hook = |c: &Node| member_art(doc, c);
    let (result, combined) = crate::member_images::without_places(|| pathfinder_result(doc, m, Some(&hook))).unwrap_or_default();
    let replaced = cuts_members(m);
    if let Some(ch) = m.children_mut() {
        *ch = result;
    }
    if replaced && m.clips() {
        m.set_clips(false);
    }
    m.extras_mut().compound_shape = false;
    combine_measured_pieces(doc, m);
    combined
}

/// Combine the art that the effects of `n`, a group of clipping pieces, measure
/// ([`vectorcraft_doc::NodeExtras::measured_as`]) as the operation of `n` combined the pieces that `n` has
/// ([`combine_whole`]). The effects after it then have the box of what the operation makes of all the
/// pieces.
pub(crate) fn combine_measured_pieces(doc: Option<&Document>, n: &mut Node) {
    let Some(mut whole) = n.extras().measured_as.clone().filter(|whole| cuts_members(whole)) else { return };
    combine_whole(doc, Arc::make_mut(&mut whole));
    n.extras_mut().measured_as = Some(whole);
}

/// Replace all the pieces in `whole`, a group with Pathfinder effects that is only measured, by what those
/// effects make of them ([`combine_members`]), and hide the effects. Trap is left out, as in [`operated`].
/// The group then clips by all the shapes that the operation made and not by their overlap; past the budget
/// it stays as it is. Its symbol art, images, Repeaters and members do not count toward the limits on what
/// is drawn.
fn combine_whole(doc: Option<&Document>, whole: &mut Node) {
    if !cuts_members(whole) {
        return;
    }
    hide_effects(whole, |id| id == crate::trap::TRAP);
    if as_measured(|| counting_own_members(|| combine_members(doc, whole))) {
        whole.extras_mut().clip_intersect = false;
    }
    hide_effects(whole, is_pathfinder);
}

/// Hide the effects of `n` whose id is one of `hidden`.
fn hide_effects(n: &mut Node, hidden: fn(&str) -> bool) {
    n.appearance.effects.iter_mut().filter(|e| hidden(&e.id)).for_each(|e| e.visible = false);
}

/// All the pieces of `n` to measure, with the effects that `n` has now and combined by its operation
/// ([`combine_whole`]). `m` is `n` after that operation: the pieces that it combined already
/// ([`combine_measured_pieces`]) are taken from there.
fn combined_whole(doc: Option<&Document>, n: &Node, m: &Node) -> Option<Node> {
    let pieces = n.extras().measured_as.as_deref()?;
    let combined = m.extras().measured_as.as_deref().filter(|whole| cuts_members(pieces) && !cuts_members(whole));
    let mut whole = combined.unwrap_or(pieces).clone();
    whole.appearance.effects.clone_from(&n.appearance.effects);
    if combined.is_some() {
        hide_effects(&mut whole, is_pathfinder);
    } else {
        combine_whole(doc, &mut whole);
    }
    Some(whole)
}

/// The exact pre-copy source shared by rendering and stored gradient placement. The compound
/// shape's operation and every Pathfinder effect of `n`, those listed after `t` too, have combined
/// its members, as they do before the other effects of a group or layer without copies. The original
/// shapes of a Shaper group stay in it for the own fills and strokes that `keep` picks to paint.
fn copied_container_source(doc: Option<&Document>, n: &Node, t: usize, keep: fn(&AppearanceItem) -> bool) -> (Node, Vec<Arc<Node>>, Node) {
    let mut m = n.clone();
    if !n.appearance.items.iter().any(keep) {
        drop_shaper_sources(&mut m);
    }
    let mut guides = vec![];
    take_sublayer_guides(&mut m, &mut guides, &Node::is_ruler_guide);
    if has_pathfinder(&m) {
        combine_members(doc, &mut m);
    }
    let mut source = m.clone();
    source.appearance.effects = n.appearance.effects.get(..t).unwrap_or_default().to_vec();
    // Hidden rather than removed: a deferred plug-in effect is listed by its place among `n`'s effects.
    for e in source.appearance.effects.iter_mut().filter(|e| is_pathfinder(&e.id)) {
        e.visible = false;
    }
    // With no geometry effect before the Transform effect, `evaluate_container` leaves the members'
    // own effects live (it only paints the group's own fills and strokes): the members are drawn
    // first, so their effects apply before the copies are made.
    if crate::reshape::geometry_effects(&source).is_empty() {
        // The members' raster effects follow the group's own Transform effects as well.
        let _later = crate::raster::LaterGroups::enter(n);
        // What the live members draw and the other members share one total of placed art.
        let _total = PlacedTotal::enter();
        if crate::type_paths::groups_paint_first(n) {
            paint_groups_of_type(doc, &mut source);
        }
        if !has_pathfinder(n) {
            crate::member_images::place_type_members(doc, &mut source);
        }
        source = crate::member_images::without_places(|| crate::reshape::outlined_members(doc, &source));
        crate::reshape::restore_clip_appearance(&mut source);
        members_as_drawn(doc, &mut source);
    }
    (m, guides, source)
}

/// Flag `art`, what an own fill or stroke of a group or layer with the id 0 paints, and the shapes in it
/// ([`vectorcraft_doc::NodeExtras::clip_apart`]), for [`is_own_paint_art`].
fn flag_own_paint(art: &mut Node) {
    art.extras_mut().clip_apart = true;
    if let NodeKind::Group { children, .. } = &mut art.kind {
        children.iter_mut().for_each(|c| flag_own_paint(Arc::make_mut(c)));
    }
}

/// Is `c`, a member of the evaluated art of the group or layer `id`, what one of its own fills or strokes
/// paints? That art has the id of the group, and so has each shape in it, but a copy of the group that a
/// Transform effect made holds members with other ids. The members of a group with the id 0 can have that
/// id too, so there a flag tells the art ([`flag_own_paint`]). A clip group taken apart has the same flag
/// ([`crate::reshape::painted_clip_inner`]) and is no such art.
pub(crate) fn is_own_paint_art(c: &Node, id: NodeId) -> bool {
    fn alike(c: &Node, id: NodeId) -> bool {
        let NodeKind::Group { children, .. } = &c.kind else { return c.id == id };
        c.id == id && children.iter().all(|c| alike(c, id))
    }
    if id == NodeId(0) {
        return c.id == id && c.extras().clip_apart && !c.clips() && crate::reshape::painted_clip_inner(c).is_none();
    }
    alike(c, id)
}

/// The bounds of the shapes that a Shaper group draws in `piece`, the evaluated art of the group
/// `source`, whose own fills or strokes paint: without the art of those ([`is_own_paint_art`]),
/// in the art itself or in each copy that an earlier Transform effect made
/// ([`crate::reshape::copied_container_art`]). Marks that are not told apart from the shapes of a copy
/// ([`crate::marks::copy_in_marks`]) count.
fn faces_bounds(doc: Option<&Document>, source: &Node, piece: &Node) -> Option<Rect> {
    if let Some((copy, marks)) = crate::marks::copy_in_marks(piece) {
        return craft_geom::union_opt(faces_bounds(doc, source, copy), measured_bounds(doc, marks));
    }
    let members = piece.children()?;
    if let Some(t) = crate::reshape::copied_container_raster_at(source) {
        let mut before = source.clone();
        before.appearance.effects.truncate(t);
        return members.iter().fold(None, |b, copy| craft_geom::union_opt(b, faces_bounds(doc, &before, copy)));
    }
    measured_bounds(doc, &Node::group(source.id, members.iter().filter(|c| !is_own_paint_art(c, source.id)).cloned().collect()))
}

/// The art of the Shaper group `source` without that of its own fills and strokes, when the group and a
/// shape it draws have the id 0, as all the objects in a blend step have, so that their ids do not tell
/// the two apart: `source` evaluated without its fills, strokes and original shapes.
fn unpainted_faces(doc: Option<&Document>, source: &Node) -> Option<Node> {
    source.extras().shaper.as_ref().filter(|_| source.id == NodeId(0))?;
    if !source.children()?.iter().skip(1).any(|c| c.id == NodeId(0)) {
        return None;
    }
    let mut bare = source.clone();
    bare.appearance.items.clear();
    bare.appearance.contents_index = None;
    drop_shaper_sources(&mut bare);
    let art = evaluate_container_carrying(doc, &bare, None, draws, false, false).map(|(art, _)| art);
    Some(art.unwrap_or(bare))
}

/// Calls `f` with the art of each own fill and stroke of `n`, a group or layer, in `art`, what
/// [`evaluate_container`] makes of `n`, and the place of that fill or stroke among those with art.
/// Each copy that a Transform effect makes with the raster effects before it gives its own.
pub fn each_own_paint_art(n: &Node, art: &Node, f: &mut dyn FnMut(usize, &Node)) {
    if let Some((copy, _)) = crate::marks::copy_in_marks(art) {
        return each_own_paint_art(n, copy, f);
    }
    let Some(members) = art.children().filter(|_| has_own_paint(n)) else { return };
    if let Some(t) = crate::reshape::copied_container_raster_at(n) {
        let before = in_each_copy(n, t);
        return members.iter().for_each(|copy| each_own_paint_art(&before, copy, f));
    }
    // Inside the clip group of clipping type that paints strokes.
    let members = crate::reshape::painted_clip_inner(art).and_then(Node::children).unwrap_or(members);
    members.iter().filter(|c| is_own_paint_art(c, n.id)).enumerate().for_each(|(row, c)| f(row, c));
}

/// `n`, a group or layer whose own effects split at `t` ([`crate::reshape::copied_container_raster_at`]), with
/// the effects that make each of its copies.
fn in_each_copy(n: &Node, t: usize) -> Node {
    let mut before = n.clone();
    before.appearance.effects.truncate(t);
    if has_pathfinder(n) {
        // The operation made one copy of the shapes that a Shaper group draws ([`combine_members`]).
        before.extras_mut().shaper = None;
    }
    before
}

/// [`each_own_paint_art`] for `art` evaluated with `doc`, also where members share the id of `n`. Objects that
/// no document holds, such as the steps of a blend and what is in them, all have the id 0. The container is
/// evaluated once more then, with the Overprint of its own fills and strokes switched, so only their art
/// differs.
pub fn each_own_paint_art_in(doc: Option<&Document>, n: &Node, art: &Node, f: &mut dyn FnMut(usize, &Node)) {
    let shares_id = n.id == NodeId(0) && has_own_paint(n) && n.children().is_some_and(|members| members.iter().any(|c| c.id == NodeId(0)));
    if shares_id {
        let mut marked = n.clone();
        for item in &mut marked.appearance.items {
            *item.overprint_mut() ^= true;
        }
        // `art` counts toward the budgets already.
        let told = Charged::now().again(|| evaluate_container(doc, &marked));
        if let Some(rows) = told.and_then(|told| own_rows_told_apart(n, art, &told)) {
            return rows.into_iter().for_each(|(row, c)| f(row, c));
        }
    }
    each_own_paint_art(n, art, f);
}

/// The art of each own fill and stroke of `n` in `art`, with its place among them: what differs in `told`, the
/// art of `n` with other own fills and strokes. `None` when the two are not made alike.
fn own_rows_told_apart<'a>(n: &Node, art: &'a Node, told: &Node) -> Option<Vec<(usize, &'a Node)>> {
    // The crop marks beside a copy are no paint of it.
    if let Some((copy, _)) = crate::marks::copy_in_marks(art) {
        let (told, _) = crate::marks::copy_in_marks(told)?;
        return own_rows_told_apart(n, copy, told);
    }
    let (members, others) = match (art.children(), told.children()) {
        (Some(members), Some(others)) if members.len() == others.len() => (members, others),
        (None, None) => return Some(vec![]),
        _ => return None,
    };
    if let Some(t) = crate::reshape::copied_container_raster_at(n) {
        let before = in_each_copy(n, t);
        let copies = members.iter().zip(others).map(|(copy, told)| own_rows_told_apart(&before, copy, told));
        return copies.collect::<Option<Vec<_>>>().map(|copies| copies.into_iter().flatten().collect());
    }
    let mut rows = vec![];
    differing_art(members, others, &mut rows)?;
    Some(rows.into_iter().enumerate().collect())
}

/// Adds to `rows` each of `members` that differs from the one at its place in `others`. Own fills and strokes can
/// paint inside a clip group among the members ([`crate::reshape::painted_clip_inner`]), so a clip group that
/// differs gives what differs in it. `None` when the two do not have as many members.
fn differing_art<'a>(members: &'a [Arc<Node>], others: &[Arc<Node>], rows: &mut Vec<&'a Node>) -> Option<()> {
    if members.len() != others.len() {
        return None;
    }
    for (c, other) in members.iter().zip(others).filter(|(c, other)| c != other) {
        match (c.children().filter(|_| c.clips()), other.children()) {
            (Some(inside), Some(others)) => differing_art(inside, others, rows)?,
            _ => rows.push(c),
        }
    }
    Some(())
}

/// `n`, a group or layer whose own effects split at `t` ([`crate::reshape::copied_container_raster_at`]),
/// as plain art: its Pathfinder effects evaluated, the effects before the Transform effect at `t`
/// evaluated on what they make as one piece ([`evaluate_container`]), with the raster effects
/// among them, and that piece copied by the Transform effect, each copy a group of its own carrying
/// those raster effects moved, turned, reflected and scaled with it
/// ([`crate::reshape::copied_container_art`]) and holding the crop marks among those effects
/// ([`crate::marks::carried_marks`]). The art keeps the kind,
/// transparency and opacity mask of `n` and the raster effects from `t` on, which paint once around
/// all the copies; a clip group's or clipping layer's copies each clip, except where a Pathfinder
/// operation replaced the layer's members ([`combine_members`]), and the art itself does not.
/// Its ruler guides, those in its sublayers and groups included, go once above the copies, hidden
/// and locked as their containers were. `keep` picks the fills and strokes of `n` that become art
/// ([`evaluate_container_rows`]). The [`crate::Carry`] with the art lists the Transform effects of
/// `n` left out of it ([`crate::Carry::hide_skipped`]). The crop marks of the copies are drawn around
/// the art with the hidden fills and strokes that the marks go around
/// ([`crate::marks::measured_art`]). The copies of clipping pieces are placed about the art of all
/// the pieces with all their paint ([`vectorcraft_doc::NodeExtras::measured_as`]).
fn copied_container(doc: Option<&Document>, n: &Node, t: usize, keep: fn(&AppearanceItem) -> bool, settled: bool) -> (Node, crate::Carry) {
    // An effect after the copies runs on the art of the own fills, and can close an open subpath.
    let settled = settled || n.appearance.effects.iter().skip(t + 1).any(can_close);
    let before = Charged::now();
    // The effects from the Transform effect on reshape the members of the source too.
    let _instances = crate::reshape::ReshapedInstances::enter(&n.appearance.effects);
    let letters = crate::marks::MarkedLetters::for_marks_among(n.appearance.effects.get(..t).unwrap_or_default());
    let CopiedPiece { mut m, guides, source, mut piece, mut left } = copied_piece(doc, n, t, keep, settled);
    let measured = crate::marks::measured_art(n, |shown| copied_piece(doc, shown, t, keep, settled).piece);
    // Also by the Pathfinder effects listed after the Transform effect, which the copies below leave out.
    let whole = combined_whole(doc, n, &m);
    let whole_piece = whole.as_ref().map(|whole| as_measured(|| copied_piece(doc, whole, t, keep, settled).piece));
    // The copies are made about the piece's bounds, measured first: a layer leaves its hidden
    // members out of them, and a group does not. A Shaper group's are those of the shapes it draws,
    // without the art of its own fills and strokes, which paint its original shapes too. The crop
    // marks that the copies of an earlier Transform effect carry are left out as well.
    let unpainted = before.again(|| without_places(|| unpainted_faces(doc, &source)));
    let by_id = source.extras().shaper.is_some() && unpainted.is_none();
    let measure = |piece: &Node| {
        let piece = &*crate::without_carried_marks(piece);
        let bounds = if by_id { faces_bounds(doc, &source, piece) } else { measured_bounds(doc, piece) };
        bounds.or_else(|| crate::reshape::apart_overlap_bounds(piece))
    };
    // Its reference point counts the raster effects before it as the Transform effects that ran left them.
    let mut ran = n.appearance.effects.clone();
    left.hide_skipped(&mut ran);
    let placed = whole_piece.as_ref().or(unpainted.as_ref()).or(measured.as_ref()).unwrap_or(&piece);
    let about = measure(placed).zip(ran.get(t).map(|e| crate::reshape::params_on(&ran, e, placed, n.id.0, measure)));
    // The source can hold its type as outlines already, whose marks go around the type itself.
    let mut listed = m.clone();
    listed.appearance.effects.clone_from(&source.appearance.effects);
    let marks = crate::marks::carried_marks(doc, &listed, &mut piece, measured.as_ref()).map(crate::marks::flagged_marks);
    crate::marks::MarkedLetters::leave(letters, &mut piece);
    // A layer's copies are groups in it.
    if let NodeKind::Layer { children, clip, .. } = &mut piece.kind {
        piece.kind = NodeKind::Group { children: std::mem::take(children), clip: *clip };
    }
    MeasuredArt::take(&mut piece);
    MeasuredArt::take(&mut m);
    let mut piece = crate::marks::with_marks(piece, marks);
    // The effects after the copies use the bounds of the copies of all the pieces.
    if let Some(mut whole) = whole
        && n.appearance.effects.iter().skip(t + 1).any(|e| e.visible && crate::is_geometry(&e.id))
    {
        whole.appearance.effects.truncate(t + 1);
        let copies = as_measured(|| copied_container(doc, &whole, t, keep, settled).0);
        piece.extras_mut().measured_as = Some(Arc::new(copies));
    }
    // For a solid each copy has the fills and strokes of `n` ([`evaluate_for_solid`]). Placed gradients
    // follow the copy when the piece has them already.
    if makes_solid_shapes() && is_container(&piece) {
        let mut own = n.clone();
        crate::reshape::restore_clip_appearance(&mut own);
        if own.appearance.has_positioned_gradient() {
            keep_solid_paint(&mut piece, &own, &left);
        }
    }
    let (art, effects) = crate::reshape::copied_container_art(doc, (n, &source), t, piece, about, &mut left);
    let copies = art.children().cloned().unwrap_or_default();
    // The copies take the place of the members and of a Shaper group's original shapes.
    drop_shaper_sources(&mut m);
    if let NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } = &mut m.kind {
        *children = copies;
        *clip = false;
    }
    if m.extras().clip_apart {
        // The copies hold the clip group that was taken apart, not `m`.
        m.extras_mut().clip_apart = false;
    }
    m.appearance.items.clear();
    m.appearance.contents_index = None;
    m.appearance.effects = effects;
    m.appearance.effects.retain(|e| !is_pathfinder(&e.id));
    if let Some(ch) = m.children_mut() {
        ch.extend(guides);
    }
    (m, left)
}

/// What the Transform effect of a group or layer copies ([`copied_piece`]).
struct CopiedPiece {
    /// The group or layer, its ruler guides, and the group or layer with the effects before the
    /// Transform effect ([`copied_container_source`]).
    m: Node,
    guides: Vec<Arc<Node>>,
    source: Node,
    /// The art of `source`, one copy.
    piece: Node,
    /// The Transform effects left out of `piece`.
    left: crate::Carry,
}

/// The art that the effects of `n` before the Transform effect at `t` make, for [`copied_container`] to
/// copy. `settled`: as in [`evaluate_container_carrying`].
fn copied_piece(doc: Option<&Document>, n: &Node, t: usize, keep: fn(&AppearanceItem) -> bool, settled: bool) -> CopiedPiece {
    let before = Charged::now();
    let (m, guides, source) = copied_container_source(doc, n, t, keep);
    let closed = if crate::reshape::geometry_effects(&source).is_empty() {
        let mut undrawn = n.clone();
        undrawn.appearance.effects.truncate(t);
        before.again(|| without_places(|| closed_member_shapes(doc, &undrawn, n, keep)))
    } else {
        None
    };
    // An Outline Stroke effect after the Transform effect is not among the effects of the source.
    let outlined = crate::reshape::OutlinedMembers::enter_copied(n);
    let (mut piece, left) = evaluate_container_carrying(doc, &source, closed.as_deref(), keep, false, settled).unwrap_or_else(|| {
        let mut p = source.clone();
        p.appearance.effects = crate::raster::without_geometry(&p.appearance.effects, n.id.0);
        (p, crate::Carry::default())
    });
    drop(outlined);
    crate::marks::draw_type_paths(doc, &source, &mut piece);
    // The copies are recolored once, together.
    piece.appearance.effects.retain(|e| !is_pathfinder(&e.id) && !crate::is_adjustment(&e.id));
    // The piece is one copy: the transparency, opacity mask and guides stay on the art.
    piece.name = None;
    piece.visible = true;
    piece.locked = false;
    (piece.opacity, piece.blend, piece.isolate) = (1.0, Default::default(), false);
    piece.extras_mut().mask = None;
    // So do the text wrap options, for type to wrap around all the copies as one object.
    piece.extras_mut().wrap = None;
    // And the attributes (SVG id, data, events, URL) and slice options, which are of the whole art.
    (piece.extras_mut().attrs, piece.extras_mut().slice) = (None, None);
    CopiedPiece { m, guides, source, piece, left }
}

/// Freeze representable fitted own paints to the box the container pass gives them, retaining
/// every live effect and already explicit placement. Hidden-only containers the pass does not
/// evaluate stay unchanged; this does not add a different fallback to `evaluate_container`.
pub fn pinned_container_appearance(doc: &Document, n: &Node) -> Option<Appearance> {
    if !n.appearance.has_unplaced_gradient() {
        return None;
    }
    three_d::keeping_three_d_members(|| pinned_own_appearance(doc, n))
}

/// [`pinned_container_appearance`] of `n`, with a gradient to pin. The members keep their 3D effects past
/// those of `n`, as its own fills and strokes take their geometry.
fn pinned_own_appearance(doc: &Document, n: &Node) -> Option<Appearance> {
    if let Some(t) = crate::reshape::copied_container_raster_at(n) {
        let _instances = crate::reshape::ReshapedInstances::enter(&n.appearance.effects);
        let (_, _, source) = copied_container_source(Some(doc), n, t, draws);
        let pinned = pinned_container_appearance(doc, &source)?;
        let mut out = (*n.appearance).clone();
        out.items = pinned.items;
        return Some(out);
    }
    let PreparedContainer { mut m, carry, .. } = prepare_container(Some(doc), n, draws)?;
    drop_shaper_sources(&mut m);
    let bounds = crate::reshape::clip_bounds(Some(doc), &m)?;
    let mut out = (*n.appearance).clone();
    let mut changed = false;
    for (item, original) in out.items.iter_mut().zip(&n.appearance.items) {
        if draws(original)
            && matches!(original.paint(), Paint::Gradient(g) if !g.is_placed())
            && let Some(pinned) = crate::pinned_gradient_item(original, bounds, &[&carry])
        {
            *item = pinned;
            changed = true;
        }
    }
    changed.then_some(out)
}

/// Replace each visible member of `n` with geometry or Pathfinder effects of its own, at every
/// depth of its groups and layers, by the art it draws ([`evaluate_container`],
/// [`crate::reshape::own_effects_art`]), so the geometry effects of `n` reshape what its members
/// draw. The art of a member's linked opacity mask that holds an object with such effects is
/// replaced the same way ([`has_undrawn_mask`]), as the effects of `n` reshape the mask with the
/// member. A clip group's clipping path only takes the geometry effects in it into its geometry
/// ([`crate::clip::with_clip_effects_applied_while`]), and the members of a clipping group or
/// compound path count toward the limit below. A group or layer in a clipping path that has
/// geometry effects of its own is walked twice, once for its members' effects and once for its
/// own, and its members count each time. A symbol instance without geometry effects of its own becomes
/// the art it places under an effect that reshapes that art ([`reaches_instances`],
/// [`draw_plain_instance`]) and otherwise stays as it is, as do
/// the other objects that `own_effects_art` leaves alone, and so do an object, and a group
/// or layer with everything in it, that still have a 3D effect: [`with_three_d_members_drawn`] made the
/// art of the others before. Without `doc`, which evaluates only the region that
/// clipping art covers, images and all symbol instances stay too. Calls nested in one another,
/// through the groups and layers it walks and the art it evaluates (symbol art, Pathfinder members and
/// mask art included), stop at [`vectorcraft_doc::depth::MAX_DEPTH`] deep, and together they replace at
/// most [`crate::SYMBOL_ART_MAX_NODES`] members, those in the art of a symbol instance counted apart
/// ([`counting_own_members`]): past either limit, members stay as they are. A group or layer with live
/// objects stays whole if applying its own effects exceeds the generation budget, and its siblings
/// still draw. Once a placement limit ([`vectorcraft_doc::live::reserve_placement_work`]) refuses art,
/// the members left stay as they are too. The art of the images and symbol instances among them
/// keeps to a total of its own ([`DrawnPlaced`]), and one it has no room for keeps its effects and those
/// in its mask. A member that
/// a limit leaves with an effect this applies ([`is_undrawn`]) in an inline graphic makes that graphic
/// incomplete ([`crate::reshape::note_inline_art_left`]). An image or symbol instance that stays by
/// rule, without `doc` or for a mask or the effects of an instance around it ([`DrawnPlaced::stays`],
/// [`drawn_instance`]), does not: its effects run after those of `n`. Nor does an instance in a
/// clipping path, which adds nothing to the region ([`in_region`]). A limit on the work
/// ([`vectorcraft_doc::live::counts_work`]) also takes the objects that each replacement adds, those in
/// a mask included, and making it did not reserve. The members of the art whose bounds the effects of
/// `n` use ([`vectorcraft_doc::NodeExtras::measured_as`]) are replaced the same way, with live objects
/// and type in it outlined, and count toward none of these limits on `n`.
pub(crate) fn members_as_drawn(doc: Option<&Document>, n: &mut Node) {
    draw_members(doc, n, true);
    let Some(whole) = n.extras().measured_as.clone() else { return };
    n.extras_mut().measured_as = Some(measured_members_as_drawn(doc, &whole));
}

/// `n` for a measurement of what it draws, with the clipping path of each group and layer that clips
/// reshaped by the geometry effects in it ([`crate::clip::with_clip_effects_applied_while`]) and with the
/// art that `type_art` gives for type in place of that type, at every depth of its visible groups, layers
/// and Intertwine groups and of the symbol art that its instances place. The members of one that clips,
/// which its clipping path bounds, stay as they are, and so do those of one with a Pathfinder effect of its
/// own, or with a 3D effect that takes its art ([`crate::takes_three_d_art`]). One with geometry effects of
/// its own that only place type that [`crate::marks::places_reshaped_type`] tells of keeps those effects,
/// which use the bounds of its own members. One with other geometry effects, an instance with geometry
/// effects of its own, and a blend, envelope or repeat are replaced by the art that `type_art` gives for
/// them, with the type and the instances in that art replaced too. `painted` tells whether an enclosing group
/// or layer paints `n` with its own fills or strokes, and `type_art` gets the same information for each
/// object. Paint outside an instance does not reach its symbol art or the replacement group. The limits of
/// [`members_as_drawn`] on the depth and number of members apply: what is past them stays as it is.
/// `None` when nothing is replaced.
pub(crate) fn with_clips_and_type_drawn(
    symbols: &vectorcraft_doc::SymbolBoxes,
    n: &Node,
    painted: bool,
    type_art: &dyn Fn(&Node, bool) -> Option<Node>,
) -> Option<Node> {
    if matches!(n.kind, NodeKind::Text(_)) {
        return type_art(n, painted);
    }
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let live = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
    if !instance && !live && !is_container(n) && !matches!(n.kind, NodeKind::Intertwine { .. }) {
        return None;
    }
    if crate::takes_three_d_art(Some(symbols.document()), n) {
        return None;
    }
    let _frame = DrawnFrame::enter()?;
    // The art that `type_art` gives for `n`, with the type and the instances left in it drawn too.
    let made_art = |painted: bool| {
        let art = type_art(n, painted)?;
        let inner = if crate::preview::reshapes(&art) { None } else { with_clips_and_type_drawn(symbols, &art, painted, type_art) };
        Some(inner.unwrap_or(art))
    };
    if live {
        return made_art(painted);
    }
    if instance {
        return if crate::preview::reshapes(n) { made_art(false) } else { instance_type_drawn(symbols, n, type_art) };
    }
    if let Some(at) = n.clipping_path_index() {
        let clip = n.clipping_path().filter(|c| crate::clip::clip_takes_geometry(c, true))?;
        let clip = crate::clip::with_clip_effects_applied_while(clip, DrawnFrame::take_member)?;
        let mut art = n.clone();
        *art.children_mut()?.get_mut(at)? = Arc::new(clip);
        return Some(art);
    }
    let painted = painted || has_own_paint(n);
    let placed = !crate::reshape::geometry_effects(n).is_empty();
    if has_pathfinder(n) {
        return None;
    }
    if placed && (painted || !crate::marks::places_reshaped_type(symbols, n)) {
        return made_art(painted);
    }
    let mut art: Option<Node> = None;
    for (i, c) in n.children()?.iter().enumerate().filter(|(_, c)| c.visible) {
        if !DrawnFrame::take_member() {
            break;
        }
        if let Some(drawn) = with_clips_and_type_drawn(symbols, c, painted, type_art)
            && let Some(slot) = art.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
        {
            *slot = Arc::new(drawn);
        }
    }
    if placed && let Some(art) = &mut art {
        let mut members = n.clone();
        members.appearance.effects.clear();
        art.extras_mut().measured_as = Some(Arc::new(members));
    }
    art
}

/// [`with_clips_and_type_drawn`] of symbol instance `n`, without geometry effects of its own: a group of its
/// placed symbol art, in the perspective of the instance.
fn instance_type_drawn(symbols: &vectorcraft_doc::SymbolBoxes, n: &Node, type_art: &dyn Fn(&Node, bool) -> Option<Node>) -> Option<Node> {
    let placed = placed_symbol_art(symbols, n)?;
    let mut drawn = with_clips_and_type_drawn(symbols, &placed, false, type_art)?;
    // The effects left in the art run before the remaining type is outlined and projected.
    if n.projection().is_some() {
        if let Some(flat) = crate::preview::drawn_solids_art(symbols, &drawn) {
            drawn = flat;
        }
        crate::reshape::outline_nested_text(Some(symbols.document()), &mut drawn, false);
    }
    let mut art = Node::group(n.id, vec![Arc::new(drawn)]);
    art.visible = n.visible;
    art.extras_mut().operand_instance = true;
    crate::reshape::project_onto_plane(&mut art, n, Some(symbols.document()));
    Some(art)
}

/// The art that symbol instance `n`, without geometry effects of its own, places, for
/// [`with_clips_and_type_drawn`] to look in. `None` for an instance without effects in its symbol and past
/// the limit on the number of members. The art is flat for one in perspective.
fn placed_symbol_art(symbols: &vectorcraft_doc::SymbolBoxes, n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    if !symbols.has_effects(symbol) {
        return None;
    }
    let count = symbols.measure_art(symbol, |art| art.count())?;
    if !(0..count).all(|_| DrawnFrame::take_member()) {
        return None;
    }
    let art = symbols.measure_art(symbol, |art| vectorcraft_doc::symbol_overrides::instance_art(art, n))?;
    let slices_fit = |most: u64| (count as u64..most).all(|_| DrawnFrame::take_member());
    symbols.document().place_symbol_art_reserving(symbol, &art, *xf, slices_fit)
}

/// The art used for a group's reference boxes, with its members drawn on a budget of their own.
pub(crate) fn measured_members_as_drawn(doc: Option<&Document>, whole: &Node) -> Arc<Node> {
    Arc::new(as_measured(|| {
        let mut art = crate::member_images::without_places(|| crate::reshape::outlined_members(doc, whole));
        crate::reshape::restore_clip_appearance(&mut art);
        counting_own_members(|| draw_members(doc, &mut art, true));
        art
    }))
}

/// [`members_as_drawn`] that leaves the opacity masks of the members as they are, at every depth of
/// the groups and layers without effects of their own, for a caller that draws those masks afterwards
/// ([`crate::draw_mask_art`]).
pub(crate) fn members_as_drawn_beside_masks(doc: Option<&Document>, n: &mut Node) {
    draw_members(doc, n, false);
}

/// The objects in `n`, masks included, with each path of several subpaths, as effects make of its copies,
/// counted as the compound path it becomes.
pub(crate) fn objects_with_copies(n: &Node) -> usize {
    let mut members = 0;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| members += c.path_data().map_or(0, crate::reshape::compound_members));
    n.count_with_masks() + members
}

/// The art `make` gives in place of `was`, if the placement budget allows it with the copies that effects
/// make in its paths ([`objects_with_copies`]). Only a limit on the work, and the one for the Repeaters and
/// live objects of an export ([`crate::bake::in_repeater`]), take it.
fn replaced(was: &Node, make: impl FnOnce() -> Option<Node>) -> Option<Node> {
    if !vectorcraft_doc::live::counts_work() && !crate::bake::in_repeater() {
        return make();
    }
    let added = |art: &Option<Node>| art.as_ref().map_or(0, |a| objects_with_copies(a).saturating_sub(objects_with_copies(was)));
    vectorcraft_doc::live::charging_unreserved(make, added).flatten()
}

fn draw_member_art(doc: Option<&Document>, c: &mut Arc<Node>, masks: bool) {
    use vectorcraft_doc::live::generation_refusals;

    let container = is_container(c);
    let refusals = generation_refusals();
    let art = replaced(c, || {
        if !container {
            crate::reshape::own_effects_art(doc, c)
        } else if has_pathfinder(c) || !crate::reshape::geometry_effects(c).is_empty() {
            let evaluate = if makes_solid_shapes() { evaluate_for_solid } else { evaluate_container };
            compound_shape_operand(doc, c).or_else(|| evaluate(doc, c))
        } else {
            None
        }
    });
    if container && generation_refusals() != refusals && crate::reshape::holds_drawn_live(c) {
        crate::reshape::note_unexpanded_live_art();
        return;
    }
    match art {
        Some(mut a) => {
            if c.extras().clip_type_paint {
                crate::reshape::mark_clip_paint(&mut a);
            }
            *c = Arc::new(a);
        }
        None if container && !three_d::reshapes_three_d_members(c) => {
            three_d::keeping_three_d_members(|| draw_members(doc, Arc::make_mut(c), masks));
        }
        None if container => draw_members(doc, Arc::make_mut(c), masks),
        None => {}
    }
}

/// [`members_as_drawn`], or with `masks` off [`members_as_drawn_beside_masks`].
fn draw_members(doc: Option<&Document>, n: &mut Node, masks: bool) {
    let _refused = RefusedScope::enter_drawing(doc);
    let refused = || !vectorcraft_doc::live::reserve_placement_work(|| 0);
    let frame = if refused() { None } else { DrawnFrame::enter() };
    let Some(_frame) = frame else {
        crate::reshape::note_inline_art_left(|| holds_undrawn(n));
        three_d::note_members_left();
        return;
    };
    let _names = SymbolNames::enter(doc);
    let clip = n.clipping_path_index();
    let Some(ch) = n.children_mut() else { return };
    // The clipping path's own geometry effects shape it before the effects around it do.
    if let Some(path) = clip.and_then(|k| ch.get_mut(k)) {
        draw_clip_path(path);
    }
    let mut members = ch.iter_mut().enumerate().filter(|(i, c)| Some(*i) != clip && c.visible).map(|(_, c)| c);
    while let Some(c) = members.next() {
        if refused() || !DrawnFrame::take_member() {
            crate::reshape::note_inline_art_left(|| is_undrawn(c) || members.any(|c| is_undrawn(c)));
            three_d::note_members_left();
            return;
        }
        #[cfg(test)]
        OBJECTS_WALKED.with(|w| w.set(w.get() + 1));
        let _hidden = c.draws_nothing().then(crate::HiddenArt::enter);
        if draw_plain_instance(doc, c, masks) {
            continue;
        }
        let image = matches!(c.kind, NodeKind::Image(_)) && crate::reshape::has_own_effects_art(c);
        let instance = matches!(c.kind, NodeKind::SymbolInstance { .. }) && crate::reshape::has_own_effects_art(c);
        if (image || instance) && (doc.is_none() || instance && instances_stay() || DrawnPlaced::stays(c)) {
            continue;
        }
        if image || instance {
            draw_placed_member(doc, c, masks);
            continue;
        }
        if masks && has_undrawn_mask(c) {
            let art = c.extras().mask.as_deref().and_then(|m| replaced(&m.art, || drawn_mask(doc, m)));
            // Refused: the members left stay as they are, this one included.
            let Some(art) = art else {
                crate::reshape::note_inline_art_left(|| true);
                three_d::note_members_left();
                return;
            };
            if let Some(mask) = Arc::make_mut(c).extras_if_any().and_then(|x| x.mask.as_mut()) {
                mask.art = Arc::new(art);
            }
        }
        // A group or layer that still has its 3D effect stays whole: the geometry effects listed after
        // that effect reshape its 3D art.
        if is_container(c) && (crate::has_solid(c) || crate::has_revolve(c)) {
            continue;
        }
        // The art of an object that places its own images is replaced by that object.
        if is_container(c) && crate::member_images::has_place(c) {
            without_places(|| draw_member_art(doc, c, masks));
        } else {
            draw_member_art(doc, c, masks);
        }
    }
}

fn draw_clip_path(path: &mut Arc<Node>) {
    // Its region is the one it clips to on the canvas, also around the shapes of a solid.
    let _drawn = SolidShapes::leave();
    let _pending = crate::PendingRowEffects::leave();
    if let Some(applied) = replaced(path, || crate::clip::with_clip_effects_applied_while(path, DrawnFrame::take_member)) {
        *path = Arc::new(applied);
    }
}

/// Is there room to measure the art of `n` for image placement?
fn placed_member_has_room(doc: Option<&Document>, n: &Node) -> bool {
    match &n.kind {
        NodeKind::Image(_) => DrawnPlaced::has_image_room(crate::reshape::image_art_nodes(n)),
        NodeKind::SymbolInstance { symbol, .. } if vectorcraft_doc::live::counts_work() => {
            doc.is_some_and(|doc| probing_art(|| vectorcraft_doc::live::reserve_placement_work(|| source_nodes(doc, symbol))))
        }
        _ => DrawnPlaced::has_room(1) && doc.and_then(|doc| crate::reshape::instance_art_nodes(doc, n)).is_some_and(DrawnPlaced::has_room),
    }
}

/// Replace `c`, an image or symbol instance with geometry effects of its own, by the art it draws
/// ([`drawn_image`], [`drawn_instance`]). When its Transform effects place its Rasterize image and the
/// effects around it only move that image, the art names a place for `c`
/// ([`crate::member_images::name_own_images`]). When raster effects are listed after those Transform
/// effects, that art is in a group that has them ([`crate::member_images::group_around_image`]).
/// The group counts as one more object alongside the enclosed art. Under effects that reshape the art, it
/// is replaced by that art in each place of its image ([`reshaped_member_images`]).
fn draw_placed_member(doc: Option<&Document>, c: &mut Arc<Node>, masks: bool) {
    use crate::member_images::{group_around_image, name_own_images, own_images};

    let n: &Node = c;
    if let Some(art) = reshaped_member_images(doc, n, masks) {
        *c = Arc::new(art);
        return;
    }
    let images_of = |n: &Node| own_images(doc, n, || placed_member_has_room(doc, n));
    let around = group_around_image(n).and_then(|(group, image)| {
        let images = images_of(&image)?;
        Some((group, image, images))
    });
    let (source, images) = match &around {
        Some((_, image, images)) => (&**image, Some(*images)),
        None => (n, images_of(n)),
    };
    let is_image = matches!(n.kind, NodeKind::Image(_));
    let wrapper_nodes = u64::from(around.is_some());
    let draw = || {
        replaced(n, || {
            let art = placed_member_art(doc, source, masks, wrapper_nodes)?;
            let Some((group, ..)) = &around else { return Some(art) };
            let mut group = group.clone();
            *group.children_mut()? = vec![Arc::new(art)];
            let mut extras = group.extras_mut();
            (extras.drawn_object, extras.drawn_instance) = (true, !is_image);
            drop(extras);
            Some(group)
        })
    };
    let art = if images.is_some() { without_places(draw) } else { draw() };
    let Some(mut art) = art else { return };
    if let Some(images) = images {
        if around.is_none() {
            name_own_images(source, images, &mut art);
        } else if let Some(image) = art.children_mut().and_then(|members| members.first_mut()) {
            name_own_images(source, images, Arc::make_mut(image));
        }
    }
    *c = Arc::new(art);
}

/// The art of `n`, an image or symbol instance with geometry effects of its own ([`drawn_image`],
/// [`drawn_instance`]), with `wrapper_nodes` more objects around it.
fn placed_member_art(doc: Option<&Document>, n: &Node, masks: bool, wrapper_nodes: u64) -> Option<Node> {
    if matches!(n.kind, NodeKind::Image(_)) {
        return drawn_image(doc, n, masks, wrapper_nodes);
    }
    let symbols = n.extras().inside_symbols.clone().unwrap_or_default();
    in_symbols(&symbols, || drawn_instance(doc?, n, masks, wrapper_nodes))
}

/// The images that `n`, an image or symbol instance, places under effects that reshape its art
/// ([`crate::member_images::reshaped_images_art`]), marked as one object. The art in each place and the
/// group around it count toward the total of [`DrawnPlaced`]. `None`, with what it counted taken back, when
/// `n` places none or there is no room for them.
fn reshaped_member_images(doc: Option<&Document>, n: &Node, masks: bool) -> Option<Node> {
    if !crate::reshape::ReshapedInstances::on() {
        return None;
    }
    let (drawn, before) = (DRAWN.get(), Charged::now());
    let is_image = matches!(n.kind, NodeKind::Image(_));
    let room = |stage: &Node| placed_member_has_room(doc, stage);
    let art_of = |stage: &Node| if room(stage) { placed_member_art(doc, stage, masks, 1) } else { None };
    // The copies count in the symbols that the art itself is made in.
    let symbols = n.extras().inside_symbols.clone().unwrap_or_default();
    let takes = |copies: u64| in_symbols(&symbols, || takes_placed_copies(is_image, copies));
    let member = crate::member_images::MemberArt { room: &room, art: &art_of, takes: &takes };
    let art = crate::member_images::try_placement(|| {
        replaced(n, || {
            let mut group = crate::member_images::reshaped_images_art(doc, n, &member)?;
            let mut extras = group.extras_mut();
            (extras.drawn_object, extras.drawn_instance) = (true, !is_image);
            drop(extras);
            Some(group)
        })
        .ok_or(())
    })
    .ok();
    if art.is_none() {
        DRAWN.set(drawn);
        before.restore_counts();
    }
    art
}

/// Count `nodes` more objects of the art of an image, or of a symbol instance, whose first place counts
/// already. `false` when they pass the total of [`DrawnPlaced`] or the limit of an export on the art of
/// symbols ([`crate::bake::nested_reaches`]), for which a limit on the work stands in as in
/// [`drawn_instance`].
fn takes_placed_copies(is_image: bool, nodes: u64) -> bool {
    if is_image {
        let fits = DrawnPlaced::has_image_room(nodes);
        DrawnPlaced::take(nodes);
        return fits;
    }
    if vectorcraft_doc::live::counts_work() {
        return true;
    }
    let inside = SHOWN.with_borrow(|shown| !shown.is_empty());
    let nested = crate::bake::nested_count(inside).map(|nested| nested.saturating_add(nodes));
    DrawnPlaced::reaches(DrawnPlaced::state().0.saturating_add(nodes)) && nested.is_none_or(|total| crate::bake::nested_reaches(total, true))
}

/// Replace `c`, a symbol instance without geometry effects of its own under an effect that reshapes the
/// art of instances ([`crate::reshape::ReshapedInstances`]), by the art it draws ([`drawn_instance`]).
/// `false` when `c` is another object or stays: in a clipping path, without `doc`, for its mask
/// ([`DrawnPlaced::stays`]), with a 3D effect of its own, for its symbol ([`keeps_plain_instances`]), and
/// past the limits of [`drawn_instance`].
fn draw_plain_instance(doc: Option<&Document>, c: &mut Arc<Node>, masks: bool) -> bool {
    let n: &Node = c;
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return false };
    let Some(doc) = doc.filter(|_| is_reached(n)) else { return false };
    if instances_stay() || DrawnPlaced::stays(n) {
        return false;
    }
    if !DrawnPlaced::has_room(1) {
        crate::reshape::note_inline_art_left(|| true);
        return false;
    }
    if doc.symbols.iter().find(|s| s.name == *symbol).is_some_and(|s| keeps_plain_instances(doc, s)) {
        return false;
    }
    let around = n.extras().inside_symbols.clone().unwrap_or_default();
    let Some(art) = replaced(n, || in_symbols(&around, || drawn_instance(doc, n, masks, 0))) else { return false };
    *c = Arc::new(art);
    true
}

/// Is `n` a symbol instance without geometry effects of its own whose art an effect around it reshapes
/// ([`crate::reshape::ReshapedInstances`])?
fn is_reached(n: &Node) -> bool {
    let instance = crate::reshape::ReshapedInstances::on() && matches!(n.kind, NodeKind::SymbolInstance { .. });
    instance && !crate::reshape::has_own_effects_art(n) && !crate::has_solid(n) && !crate::has_revolve(n)
}

/// Do visible `effects` reshape the art of the symbol instances under them, so that each becomes that art
/// first? A Transform effect moves an instance as one object, and the effects that keep only the open or
/// closed subpaths of a path leave it as it is.
pub fn reaches_instances(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && crate::is_geometry(&e.id) && e.id != "distort.transform" && !open_fills::is_part_effect(&e.id))
}

/// Do the instances of `symbol`, one of `doc`, that have no geometry effects of their own stay instances
/// under an effect that reshapes the art of others ([`draw_plain_instance`])? They do when the symbol shows
/// itself ([`symbol_shows_itself`]).
pub(crate) fn keeps_plain_instances(doc: &Document, symbol: &vectorcraft_doc::Symbol) -> bool {
    symbol_shows_itself(doc, symbol)
}

/// Does the art of `symbol`, one of `doc`, show that symbol again, itself or through other symbols, those in
/// opacity masks and in the lines of type included ([`crate::reshape::laid_out_symbols`])? Hidden members of groups and layers show none, and
/// neither does a disabled mask without a link to its object, which no effect reshapes and which is not
/// drawn. What draws a group in that art leaves out the instances of the symbols around the group. Here
/// those symbols are not known, and art made of such an instance no longer names its symbol. While a
/// [`members_as_drawn`] call runs, what is found of each symbol reached is kept, so it reads the art of
/// each once.
fn symbol_shows_itself(doc: &Document, symbol: &vectorcraft_doc::Symbol) -> bool {
    /// Add the names of the symbols that `n` shows to `names`.
    fn add_shown<'a>(doc: &Document, n: &'a Node, names: &mut BTreeSet<&'a str>) {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                names.insert(symbol);
            }
            NodeKind::Text(t) => names.extend(crate::reshape::laid_out_symbols(doc, t)),
            _ => {}
        }
        if let Some(mask) = n.extras().mask.as_deref().filter(|m| m.linked || !m.disabled) {
            add_shown(doc, &mask.art, names);
        }
        // The steps of a blend can show a hidden key.
        let skips_hidden = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        for c in n.children().into_iter().flatten().filter(|c| c.visible || !skips_hidden) {
            add_shown(doc, c, names);
        }
    }
    let keep = DRAWN.get().0 > 0;
    let key = |s: &vectorcraft_doc::Symbol| (Arc::as_ptr(&s.art) as usize, s.name.clone());
    let known = |s: &vectorcraft_doc::Symbol| {
        let key = key(s);
        SHOW_THEMSELVES.with_borrow(|known| known.get(&key).filter(|_| keep).map(|(_, found)| *found))
    };
    if let Some(found) = known(symbol) {
        return found;
    }
    let mut by_name: Option<Rc<HashMap<String, usize>>> = None;
    // The symbols reached, their places in this list by name, and the places of those that each shows.
    let mut reached = vec![symbol];
    let mut places = HashMap::from([(symbol.name.as_str(), 0)]);
    let mut shows: Vec<Vec<usize>> = vec![];
    while let Some(&s) = reached.get(shows.len()) {
        let mut names = BTreeSet::new();
        add_shown(doc, &s.art, &mut names);
        let mut shown = vec![];
        for name in names {
            if let Some(&at) = places.get(name) {
                shown.push(at);
            } else if let Some(next) =
                by_name.get_or_insert_with(|| SymbolNames::places(doc)).get(name).and_then(|at| doc.symbols.get(*at))
                // All that a known symbol reaches is known, so it does not show `s`.
                && known(next).is_none()
            {
                places.insert(name, reached.len());
                shown.push(reached.len());
                reached.push(next);
            }
        }
        shows.push(shown);
    }
    let (_, themselves) = vectorcraft_doc::dependencies::dependency_order(&shows);
    if keep {
        SHOW_THEMSELVES.with_borrow_mut(|known| {
            known.extend(reached.iter().zip(&themselves).map(|(s, found)| (key(s), (s.art.clone(), *found))));
        });
    }
    themselves.first().is_some_and(|found| *found)
}

/// While it lives, the places of the symbols of one document are found by name with one read of its list
/// ([`SymbolNames::places`]).
pub(crate) struct SymbolNames<'a> {
    /// What [`SYMBOL_PLACES`] held for the document around this one.
    around: Option<SymbolPlaces>,
    /// Borrowed, so that the list does not change and no other document takes its address.
    _doc: &'a Document,
}

impl<'a> SymbolNames<'a> {
    /// Keep the places of the symbols of `doc`; `None` without `doc` and where they are kept already.
    pub(crate) fn enter(doc: Option<&'a Document>) -> Option<Self> {
        let doc = doc?;
        let address = std::ptr::from_ref(doc) as usize;
        SYMBOL_PLACES.with_borrow_mut(|kept| {
            if kept.as_ref().is_some_and(|(of, _)| *of == address) {
                return None;
            }
            Some(Self { around: kept.replace((address, None)), _doc: doc })
        })
    }

    /// The place of each symbol of `doc` in its list, by name: that of the first of two symbols of one
    /// name, which is the one drawn.
    fn places(doc: &Document) -> Rc<HashMap<String, usize>> {
        let address = std::ptr::from_ref(doc) as usize;
        SYMBOL_PLACES.with_borrow_mut(|kept| {
            let kept = kept.as_mut().filter(|(of, _)| *of == address).map(|(_, places)| places);
            if let Some(Some(places)) = &kept {
                return places.clone();
            }
            #[cfg(test)]
            SYMBOL_LISTS_READ.set(SYMBOL_LISTS_READ.get() + 1);
            let places: Rc<HashMap<String, usize>> = Rc::new(doc.symbols.iter().enumerate().rev().map(|(at, s)| (s.name.clone(), at)).collect());
            if let Some(kept) = kept {
                *kept = Some(places.clone());
            }
            places
        })
    }
}

impl Drop for SymbolNames<'_> {
    fn drop(&mut self) {
        SYMBOL_PLACES.set(self.around.take());
    }
}

/// The members of the group or layer `n` after their own effects, those on its fills and strokes left out,
/// and then its Pathfinder, geometry and Transform effects: the art whose box its next effect takes its
/// reference point from. Its ruler guides and the marks around copies do not count. With the
/// [`crate::Carry`] of that pass.
pub(crate) fn members_to_measure(doc: Option<&Document>, mut n: Node) -> (Node, crate::Carry) {
    // Layer copies become groups, which include hidden members in their bounds.
    omit_hidden_layer_members(&mut n);
    n.appearance.items.clear();
    n.appearance.contents_index = None;
    // A Transform effect that leaves everything where it is draws the members as those before other
    // effects are drawn.
    let still = crate::reshape::geometry_effects(&n).is_empty() && !has_pathfinder(&n);
    if still {
        n.appearance.effects.push(Effect { id: "distort.transform".into(), params: Value::Object(serde_json::Map::new()), visible: true });
    }
    let evaluated = evaluate_container_carrying(doc, &n, None, draws, false, false);
    let (mut art, carry) = evaluated.unwrap_or_else(|| (n, crate::Carry::default()));
    take_sublayer_guides(&mut art, &mut vec![], &Node::is_ruler_guide);
    let plain = match crate::without_carried_marks(&art) {
        std::borrow::Cow::Owned(plain) => Some(plain),
        std::borrow::Cow::Borrowed(_) => None,
    };
    (plain.unwrap_or(art), if still { crate::Carry::default() } else { carry })
}

/// Take the hidden members, other than a clipping path, out of `n` and the containers in it that are layers.
fn omit_hidden_layer_members(n: &mut Node) {
    let layer = n.is_layer();
    let clip = if layer { n.clipping_path().cloned() } else { None };
    if let Some(children) = n.children_mut() {
        if layer {
            children.retain(|c| c.visible || clip.as_ref().is_some_and(|clip| Arc::ptr_eq(c, clip)));
        }
        for c in children.iter_mut().filter(|c| is_container(c)) {
            omit_hidden_layer_members(Arc::make_mut(c));
        }
    }
}

/// What `probe` finds from art that it makes and drops. That art names no places, and the enclosing
/// evaluation keeps its work allowances and its loss reports.
pub(crate) fn probing_art<T>(probe: impl FnOnce() -> T) -> T {
    let (drawn, before) = (DRAWN.get(), Charged::now());
    let discarded = vectorcraft_doc::live::undoing_failed_work(|| {
        three_d::undoing_failed_work(|| crate::bake::keeping_retained_losses(|| Err::<T, T>(crate::measuring_effects(|| without_places(probe)))))
    });
    DRAWN.set(drawn);
    before.restore_counts();
    match discarded {
        Ok(out) | Err(out) => out,
    }
}

/// The art of image `n` with its own geometry effects applied ([`crate::reshape::own_effects_art`]),
/// its linked opacity mask drawn as those of other members are ([`has_undrawn_mask`]). `None`, for an
/// image that stays as it is with its effects and those in its mask, when that art, its mask included,
/// would pass the total of [`DrawnPlaced`]: checked before it is made
/// ([`crate::reshape::image_art_nodes`]) and again after, as the effects of its fills and strokes and
/// those in its mask can make more objects. Art that is made counts toward the total even when it does
/// not fit, so the images after it do not make more. Both checks include any raster-effect wrapper
/// (`wrapper_nodes`). `None` too when the art of its mask is not made
/// ([`drawn_mask`]). With `masks` off, its mask stays as it is.
fn drawn_image(doc: Option<&Document>, n: &Node, masks: bool, wrapper_nodes: u64) -> Option<Node> {
    let fits = |nodes: u64| {
        let fits = DrawnPlaced::has_image_room(nodes);
        if !fits {
            crate::reshape::note_inline_art_left(|| true);
        }
        fits
    };
    if !fits(crate::reshape::image_art_nodes(n).saturating_add(wrapper_nodes)) {
        return None;
    }
    let mut source = std::borrow::Cow::Borrowed(n);
    if masks && has_undrawn_mask(n) && !draw_mask(doc, source.to_mut()) {
        return None;
    }
    let art = crate::reshape::own_effects_art(doc, &source)?;
    let nodes = (art.count_with_masks() as u64).saturating_add(wrapper_nodes);
    let fits = fits(nodes);
    DrawnPlaced::take(nodes);
    fits.then_some(art)
}

/// The symbol's art, including masks, and the group that holds it for the instance.
fn source_nodes(doc: &Document, symbol: &str) -> usize {
    doc.symbols.iter().find(|s| s.name == symbol).map_or(0, |s| s.art.count_with_masks().saturating_add(1))
}

/// The art of symbol instance `n` with its own geometry effects, if it has any, applied
/// ([`crate::reshape::instance_effects_art`]), its linked opacity mask drawn as those of other members are
/// ([`has_undrawn_mask`]). The art that its symbol places counts toward the total of
/// [`DrawnPlaced`] before it is made, and what the instance's effects make of it after, with the
/// instances nested in the symbol counting their own art. Both checks include any raster-effect
/// wrapper (`wrapper_nodes`). `None`, for an instance that stays as it is
/// with its effects and those in its mask, when `doc` has no such symbol, when the art would pass
/// that total, with what the nested instances past the depth limit place
/// ([`crate::reshape::nested_art_nodes`]), which then takes no more art, and when an effect around the
/// art could not reach every object in it ([`crate::reshape::holds_placed_mask`]). The same goes for an instance inside the art
/// of its own symbol ([`SHOWN`]), and for one inside the art of another symbol whose art would pass the
/// limit of an export on such art ([`crate::bake::nested_reaches`]). A limit on the work
/// ([`vectorcraft_doc::live::counts_work`]) stands in for both: it takes the symbol's art before that is
/// made and each copy as it is made, so copies that the effects ask for and do not make do not count.
/// [`replaced`] charges the resulting art with its wrapper.
/// `None` too when the art of its mask is not made ([`drawn_mask`]). With `masks` off, the instance's
/// mask stays as it is.
fn drawn_instance(doc: &Document, n: &Node, masks: bool, wrapper_nodes: u64) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let (cycle, inside) = SHOWN.with_borrow(|shown| (shown.contains(symbol), !shown.is_empty()));
    if cycle {
        return None;
    }
    let before = DrawnPlaced::state().0;
    let nested = crate::bake::nested_count(inside);
    let work = vectorcraft_doc::live::counts_work();
    // Does the art, `count` objects that are `made` or not yet, keep to both limits? Art that one of
    // them refuses before it is made takes nothing from the other.
    let fits = |count: u64, made: bool| {
        if work {
            return true;
        }
        let count = count.saturating_add(wrapper_nodes);
        let nested_total = nested.map(|nested| nested.saturating_add(count));
        let nested_room = made || nested_total.is_none_or(crate::bake::nested_has_room);
        let placed = nested_room && DrawnPlaced::reaches(before.saturating_add(count));
        let counted = (placed || made) && nested_total.is_none_or(|total| crate::bake::nested_reaches(total, made));
        let fits = placed && counted;
        if !fits {
            crate::reshape::note_inline_art_left(|| true);
        }
        fits
    };
    // Counting the symbol's art takes as long as it is large, so an instance past the total does not.
    let nodes = if work || DrawnPlaced::has_room(1) { crate::reshape::instance_art_nodes(doc, n)? } else { u64::MAX };
    // An instance whose nested instances place more than the total is not made in part: the depth
    // limit would leave thousands of them in the art, each drawn and measured on its own.
    let nodes = if work || nodes == u64::MAX || DrawnPlaced::has_room(crate::reshape::nested_art_nodes(doc, n).saturating_add(wrapper_nodes)) {
        nodes
    } else {
        u64::MAX
    };
    if !fits(nodes, false) {
        return None;
    }
    if work && !vectorcraft_doc::live::reserve_placement_work(|| source_nodes(doc, symbol)) {
        return None;
    }
    let images = DRAWN_IMAGES.get();
    let mut source = std::borrow::Cow::Borrowed(n);
    if masks && has_undrawn_mask(n) && !draw_mask(Some(doc), source.to_mut()) {
        // The art is not made, so it takes nothing from either limit.
        DRAWN_PLACED.set((before, DrawnPlaced::state().1));
        crate::bake::nested_back_to(nested);
        return None;
    }
    let art = crate::reshape::instance_effects_art(doc, &source);
    // The images in the art are part of what the symbol draws.
    DRAWN_IMAGES.set(images);
    let art = art?;
    (fits(art.count_with_masks() as u64, true) && !crate::reshape::holds_placed_mask(&art)).then_some(art)
}

/// Run `f`, which makes the art of the symbols named in `symbols`, so that [`members_as_drawn`] leaves
/// the instances of those symbols in it as they are.
pub(crate) fn in_symbols<T>(symbols: &[String], f: impl FnOnce() -> T) -> T {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            SHOWN.with_borrow_mut(|shown| shown.truncate(self.0));
        }
    }
    let _restore = SHOWN.with_borrow_mut(|shown| {
        let before = Restore(shown.len());
        for symbol in symbols {
            if !shown.contains(symbol) {
                shown.push(symbol.clone());
            }
        }
        before
    });
    f()
}

/// [`in_symbols`] for the symbol that `n` shows, when it is a symbol instance.
pub(crate) fn in_symbol_of<T>(n: &Node, f: impl FnOnce() -> T) -> T {
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => in_symbols(std::slice::from_ref(symbol), f),
        _ => f(),
    }
}

/// [`members_as_drawn`] of `art`, the art that symbol instance `n` places, its Intertwine groups
/// then being plain groups ([`crate::reshape::group_intertwines`]), before the effects of `n`'s
/// active fill and stroke are added to it ([`crate::reshape::add_instance_row_effects`]). When
/// those of its fill give the fills of images a shape to paint, an image with a fill that has none of
/// its own stays as it is: its drawn art would leave that fill out. The same goes for strokes. The members
/// of an instance in perspective are drawn for its plane ([`members_before_plane`]).
pub(crate) fn instance_members_as_drawn(doc: Option<&Document>, n: &Node, art: &mut Node) {
    let (made, outer) = DrawnPlaced::state();
    let (fills, strokes) = crate::reshape::instance_shapes_images(n);
    DRAWN_PLACED.set((made, (outer.0 || fills, outer.1 || strokes)));
    in_symbol_of(n, || {
        crate::reshape::group_intertwines(doc, art);
        three_d::under_effects(&n.appearance.effects, || {
            if n.projection().is_some() { members_before_plane(doc, art, true, false) } else { members_as_drawn(doc, art) }
        });
    });
    DRAWN_PLACED.set((DrawnPlaced::state().0, outer));
}

/// [`members_as_drawn`] of `art`, flat art that a projection takes next, so that the effects of its
/// members run before the projection. The Rasterize images of the members get no places
/// ([`crate::member_images`]), which hold affine maps only. An object with a 3D effect makes its solid from
/// what the plane draws, so that effect stays, also under the effects of a group around it, and only the
/// members of a group or layer with one are drawn ([`draw_members_of_solids`]). With `solid`, for a 3D
/// effect around `art`, the members become the shapes which that effect builds from ([`SolidShapes`]). With
/// `masks` off, the opacity masks of the members stay as they are ([`members_as_drawn_beside_masks`]).
pub(crate) fn members_before_plane(doc: Option<&Document>, art: &mut Node, masks: bool, solid: bool) {
    let draw = || {
        // The effects of the members of a 3D group run before those of the groups around it.
        draw_members_of_solids(doc, art, masks);
        if solid {
            draw_solid_members(doc, art, masks);
        } else {
            draw_members(doc, art, masks);
            if paints_apart(art) {
                // The paths made for the fills and strokes of groups carry the effects of those.
                draw_reshaped_paint(doc, art);
                draw_members(doc, art, masks);
            }
        }
    };
    without_places(|| three_d::keeping_three_d_members(draw));
}

/// Replace each visible group and layer in `n` that has a geometry effect on a fill or stroke of its own by
/// art in which that fill or stroke is on paths, with its effects ([`evaluate_container`]), and then those
/// in it. One with a 3D effect stays, with everything in it.
fn draw_reshaped_paint(doc: Option<&Document>, n: &mut Node) {
    let clip = n.clipping_path_index();
    let stays = |c: &Node| !c.visible || !is_container(c) || crate::has_solid(c) || crate::has_revolve(c);
    for (_, c) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, c)| Some(*i) != clip && !stays(c)) {
        let reshaped = c.appearance.items.iter().any(|i| draws(i) && crate::has_geometry(i.effects()));
        if reshaped && let Some(art) = replaced(c, || evaluate_container(doc, c)) {
            *c = Arc::new(art);
        }
        draw_reshaped_paint(doc, Arc::make_mut(c));
    }
}

/// [`draw_solid_members`] of each visible group and layer in `n` that has a 3D effect, at any depth, the
/// innermost first.
fn draw_members_of_solids(doc: Option<&Document>, n: &mut Node, masks: bool) {
    let clip = n.clipping_path_index();
    let members = n.children_mut().into_iter().flatten().enumerate().filter(|(i, c)| Some(*i) != clip && c.visible && is_container(c));
    for (_, c) in members {
        draw_members_of_solids(doc, Arc::make_mut(c), masks);
        if crate::has_solid(c) || crate::has_revolve(c) {
            draw_solid_members(doc, Arc::make_mut(c), masks);
        }
    }
}

/// [`draw_members`] of `n`, which gives the shapes that a 3D effect on or around `n` builds from.
fn draw_solid_members(doc: Option<&Document>, n: &mut Node, masks: bool) {
    let _shapes = SolidShapes::enter();
    draw_members(doc, n, masks);
}

/// Does `n` hold a visible group or layer with a fill or stroke of its own that draws, or a visible object
/// whose fills or strokes have geometry effects?
fn paints_apart(n: &Node) -> bool {
    let own = |c: &Node| {
        let reshaped = || c.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects()));
        has_own_paint(c) || reshaped() || crate::reshape::has_item_geometry(c)
    };
    n.children().into_iter().flatten().any(|c| c.visible && (own(c) || paints_apart(c)))
}

/// Does the linked opacity mask of `n` hold, at any depth, art other than paths, groups and
/// type without inline graphics? An image or symbol instance in a mask takes only Transform effects,
/// and an effect that a mask cannot take leaves the whole art as it is, the objects beside `n`
/// included. A disabled mask counts too: it keeps its link, so the effects reshape it with `n`.
pub(crate) fn has_placed_mask(n: &Node) -> bool {
    n.extras().mask.as_deref().filter(|m| m.linked).is_some_and(|m| {
        let mut placed = false;
        vectorcraft_doc::swatches::walk_with_masks(&m.art, &mut |c| {
            placed |= match &c.kind {
                NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. } => false,
                NodeKind::RulerGuide { .. } => false,
                NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
                _ => true,
            };
        });
        placed
    })
}

/// Does the art of the linked opacity mask of `n` hold a live object ([`holds_live`]) or an object
/// that [`members_as_drawn`] replaces ([`is_undrawn`]), itself or in a linked mask inside it? Hidden
/// members of the art and unlinked masks inside it do not count; the art's own root draws, shown or
/// hidden. `false` when `n` itself keeps its own geometry effects past the effects around it (an
/// object that still has a 3D effect), so that its mask keeps its effects as `n` does. The callers that
/// draw the mask ask only about the images and symbol instances with effects of their own that take them
/// first ([`DrawnPlaced::stays`]).
pub(crate) fn has_undrawn_mask(n: &Node) -> bool {
    let Some(mask) = n.extras().mask.as_deref().filter(|m| m.linked) else { return false };
    // As [`drawn_mask`] draws it.
    let _instances = crate::reshape::ReshapedInstances::leave();
    let keeps = crate::has_solid(n)
        || crate::has_revolve(n)
        || (!is_container(n)
            && !crate::reshape::has_own_effects_art(n)
            && (!crate::reshape::geometry_effects(n).is_empty() || crate::reshape::has_item_geometry(n) || n.combines_letters()));
    !keeps && (holds_live(&mask.art) || is_undrawn_shown(&mask.art))
}

/// Is `n` a live object, or does it hold one that is drawn or that gives a clipping path or compound
/// path its shape, which hidden paths do too?
fn holds_live(n: &Node) -> bool {
    let (compound, clip) = (matches!(n.kind, NodeKind::Compound { .. }), n.clipping_path_index());
    let shapes = |i: usize| compound || Some(i) == clip;
    vectorcraft_doc::live::is_live(n) || n.children().into_iter().flatten().enumerate().any(|(i, c)| (c.visible || shapes(i)) && holds_live(c))
}

/// What the art of linked opacity mask `mask` draws: type and live objects outlined and evaluated, with
/// the own effects of its objects applied ([`members_as_drawn`]). An enabled mask draws the root of its
/// art whether it is shown or hidden ([`vectorcraft_doc::OpacityMask::drawn_art`]), and the root keeps
/// its visibility. The art of a disabled mask does not draw ([`crate::HiddenArt`]). `None` when the
/// calls running have no more members to visit ([`DrawnFrame::spent`]) before all of the art is drawn.
fn drawn_mask(doc: Option<&Document>, mask: &vectorcraft_doc::OpacityMask) -> Option<Node> {
    let _hidden = mask.disabled.then(crate::HiddenArt::enter);
    let _pending = crate::PendingRowEffects::leave();
    // An effect that leaves an instance in a mask as it is leaves the masked object too
    // ([`has_placed_mask`]).
    let _instances = crate::reshape::ReshapedInstances::leave();
    crate::member_images::without_places(|| {
        let shown = if mask.disabled { mask.art.clone() } else { mask.drawn_art() };
        let outlined = crate::reshape::outlined_mask_art(doc, &shown, None);
        let mut holder = Node::group(outlined.id, vec![Arc::new(outlined)]);
        as_painted(|| members_as_drawn(doc, &mut holder));
        if DrawnFrame::spent() && holds_undrawn(&holder) {
            return None;
        }
        let mut drawn = Arc::unwrap_or_clone(holder.children_mut()?.pop()?);
        drawn.visible = mask.art.visible;
        Some(drawn)
    })
}

/// Replace the art of the opacity mask of `n` by the art it draws ([`drawn_mask`]). `false` when that
/// art is not made, which [`crate::reshape::note_inline_art_left`] notes, and the mask stays as it is.
fn draw_mask(doc: Option<&Document>, n: &mut Node) -> bool {
    let Some(mask) = n.extras_if_any().and_then(|x| x.mask.as_mut()) else { return true };
    let Some(art) = drawn_mask(doc, mask) else {
        crate::reshape::note_inline_art_left(|| true);
        return false;
    };
    mask.art = Arc::new(art);
    true
}

/// Is `n`, a member of a group or layer, one that [`members_as_drawn`] replaces, or does it hold one?
fn is_undrawn(n: &Node) -> bool {
    n.visible && is_undrawn_shown(n)
}

/// [`is_undrawn`] for `n` as if it were visible.
fn is_undrawn_shown(n: &Node) -> bool {
    if has_undrawn_mask(n) {
        return true;
    }
    if !is_container(n) {
        return crate::reshape::has_own_effects_art(n) || is_reached(n);
    }
    !crate::has_solid(n) && !crate::has_revolve(n) && (has_pathfinder(n) || !crate::reshape::geometry_effects(n).is_empty() || holds_undrawn(n))
}

/// Does `n` have a member that [`members_as_drawn`] replaces, at any depth of its groups and layers?
pub(crate) fn holds_undrawn(n: &Node) -> bool {
    let clip = n.clipping_path_index();
    n.children()
        .into_iter()
        .flatten()
        .enumerate()
        .any(|(i, c)| if Some(i) == clip { crate::clip::clip_takes_geometry(c, true) } else { is_undrawn(c) })
}

/// The value of `DRAWN_PLACED`: the count of objects, and whether the fills and the strokes of images wait.
type PlacedCount = (u64, (bool, bool));

/// The address of a document that a [`SymbolNames`] borrows, and the places of its symbols by name once
/// they are read.
type SymbolPlaces = (usize, Option<Rc<HashMap<String, usize>>>);

/// The value of `SHOW_THEMSELVES`: by the address of a symbol's art and its name, the art and whether the
/// symbol shows itself.
type ShownSymbols = HashMap<(usize, String), (Arc<Node>, bool)>;

#[cfg(test)]
thread_local! {
    /// How many times [`SymbolNames::places`] read the list of a document.
    static SYMBOL_LISTS_READ: Cell<usize> = const { Cell::new(0) };
}

thread_local! {
    /// The places of the symbols of the document that is drawn ([`SymbolNames`]).
    static SYMBOL_PLACES: RefCell<Option<SymbolPlaces>> = const { RefCell::new(None) };

    /// How many [`members_as_drawn`] calls are running, one inside another, and how many members
    /// they have visited since the outermost one started.
    static DRAWN: std::cell::Cell<(usize, u64)> = const { std::cell::Cell::new((0, 0)) };

    /// Whether each symbol that those calls looked at shows itself, by the address of its art, which the
    /// entry keeps, and its name ([`symbol_shows_itself`]).
    static SHOW_THEMSELVES: RefCell<ShownSymbols> = RefCell::new(HashMap::new());

    /// How often members stayed as they are on this thread because as many [`members_as_drawn`] calls as
    /// may run were running ([`DrawnFrame::enter`]).
    static FRAMES_REFUSED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };

    /// How many objects the art of images and symbol instances has that those calls made, and whether
    /// images whose fills, and images whose strokes, wait for the effects of a symbol instance stay as
    /// they are ([`instance_members_as_drawn`]).
    static DRAWN_PLACED: std::cell::Cell<PlacedCount> = const { std::cell::Cell::new((0, (false, false))) };

    /// Whether a [`PlacedTotal`] is held.
    static PLACED_TOTAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// The count of [`DRAWN_PLACED`] that the outermost call or a [`PlacedTotal`] starts from, and how
    /// much of the count is symbol art that [`counted_in`] added to it, which leaves images their room.
    static PLACED_START: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };

    /// How many of the objects counted in [`DRAWN_PLACED`] are the art of images that are not in the
    /// art of a symbol instance drawn there ([`drawn_instance`]). Only its growth means anything: it
    /// never starts again, and [`PlacedTotal::restore`] takes back only what a discarded attempt
    /// added.
    static DRAWN_IMAGES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };

    /// The names of the symbols whose art is being made, outermost first ([`in_symbols`]). An instance
    /// of one of them shows the symbol inside itself, which no art made of it ends.
    static SHOWN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };

    /// Whether the art being made is part of a clipping path ([`in_region`]).
    static IN_REGION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` for art that is part of a clipping path (`region`) or not. [`members_as_drawn`] leaves the
/// symbol instances in a clipping path as they are, because they add nothing to its region.
pub(crate) fn in_region<T>(region: bool, f: impl FnOnce() -> T) -> T {
    let around = IN_REGION.replace(region);
    let out = f();
    IN_REGION.set(around);
    out
}

/// Run `f` for painted art, such as that of an opacity mask, also inside a clipping path that an export
/// bakes ([`crate::bake::with_clipping_path`]) or that other art is made for ([`in_region`]). A compound
/// shape in it draws its art, also while the art of an operand is made ([`OperandArt`]).
pub(crate) fn as_painted<T>(f: impl FnOnce() -> T) -> T {
    let _operand = OperandArt::leave();
    in_region(false, || crate::bake::with_clipping_path(false, f))
}

/// Is the art being made part of a clipping path, here ([`in_region`]) or in an export
/// ([`crate::bake::baking_clipping_path`])?
fn instances_stay() -> bool {
    IN_REGION.get() || crate::bake::baking_clipping_path()
}

/// Run `f`, which calls [`members_as_drawn`], with the art counted in `nodes` so far counted toward the
/// total of [`DrawnPlaced`], and count the art `f` makes of symbol instances in `nodes`, which takes no
/// more once that total has refused an instance. That count stands in for the export's
/// ([`crate::bake::uncounted`]).
pub(crate) fn counted_in<T>(nodes: &SymbolNodes, f: impl FnOnce() -> T) -> T {
    let (stay, before) = (DrawnPlaced::state().1, DrawnPlaced::around());
    let start = (crate::SYMBOL_ART_MAX_NODES - nodes.left()).max(before);
    let added = start - before;
    DRAWN_PLACED.set((start, stay));
    let outer = PLACED_START.get();
    PLACED_START.set((start, outer.1 + added));
    let images = DRAWN_IMAGES.get();
    let out = crate::bake::uncounted(f);
    PLACED_START.set(outer);
    let made = DrawnPlaced::state().0;
    let images = DRAWN_IMAGES.get().saturating_sub(images);
    // A total that was past the limit before `f` leaves both counts as they are.
    if start != u64::MAX {
        nodes.charge_count(if made == u64::MAX { made } else { made.saturating_sub(start).saturating_sub(images) });
        // What `added` made the total refuse leaves the calls around `f` the room it took from `f`.
        let made = if made == u64::MAX { crate::SYMBOL_ART_MAX_NODES.max(start) } else { made };
        DRAWN_PLACED.set((made.saturating_sub(added), stay));
    }
    out
}

/// Run `f`, which draws the art of a symbol instance, with a count of its own of the members that
/// [`members_as_drawn`] visits: the members around the instance keep their count. The total of
/// [`DrawnPlaced`] limits how many objects the art of all the instances holds.
pub(crate) fn counting_own_members<T>(f: impl FnOnce() -> T) -> T {
    let (frames, members) = DRAWN.get();
    DRAWN.set((frames, 0));
    let out = f();
    DRAWN.set((frames, members));
    out
}

/// One running [`members_as_drawn`] call, counted in [`DRAWN`] until it is dropped.
struct DrawnFrame;

impl DrawnFrame {
    /// Count one more call; `None` when [`vectorcraft_doc::depth::MAX_DEPTH`] are running. The
    /// outermost call starts the count of members again, and outside a [`PlacedTotal`] that of the
    /// objects in the art of images and symbol instances.
    fn enter() -> Option<Self> {
        let (frames, members) = DRAWN.with(|d| d.get());
        if frames >= vectorcraft_doc::depth::MAX_DEPTH {
            FRAMES_REFUSED.set(FRAMES_REFUSED.get().saturating_add(1));
            return None;
        }
        if !DrawnPlaced::counting() {
            DrawnPlaced::start();
        }
        if frames == 0 {
            three_d::start_count();
        }
        DRAWN.with(|d| d.set((frames + 1, if frames == 0 { 0 } else { members })));
        Some(DrawnFrame)
    }

    /// Count one more member visited; `false` once [`crate::SYMBOL_ART_MAX_NODES`] have been.
    fn take_member() -> bool {
        let (frames, members) = DRAWN.with(|d| d.get());
        if members >= crate::SYMBOL_ART_MAX_NODES {
            return false;
        }
        DRAWN.with(|d| d.set((frames, members + 1)));
        true
    }

    /// Have the calls running visited all the members they may ([`Self::take_member`])?
    fn spent() -> bool {
        DRAWN.with(|d| d.get()).1 >= crate::SYMBOL_ART_MAX_NODES
    }

    /// Do the members that are left stay as they are now, because the calls running have visited all
    /// they may or a placement limit has refused art?
    fn cut_short() -> bool {
        DRAWN.get().0 > 0 && Self::spent() || !vectorcraft_doc::live::reserve_placement_work(|| 0)
    }
}

/// While it lives, the [`members_as_drawn`] calls made one after another share one total of the art of
/// images and symbol instances ([`DrawnPlaced`]). Each of them still counts the members it visits apart.
pub(crate) struct PlacedTotal(());

impl PlacedTotal {
    /// Start the total; `None` where one is counted already, which then goes on.
    pub(crate) fn enter() -> Option<Self> {
        if DrawnPlaced::counting() {
            return None;
        }
        DrawnPlaced::start();
        PLACED_TOTAL.set(true);
        Some(Self(()))
    }

    /// How many objects the art of images and symbol instances has so far, and how many of them are the
    /// art of images, before an attempt that may be discarded.
    pub(crate) fn placed() -> (u64, u64) {
        (DrawnPlaced::state().0, DRAWN_IMAGES.get())
    }

    /// Go back to the counts [`Self::placed`] gave before an attempt that is discarded.
    pub(crate) fn restore((made, images): (u64, u64)) {
        DRAWN_PLACED.set((made, DrawnPlaced::state().1));
        DRAWN_IMAGES.set(images);
    }
}

impl Drop for PlacedTotal {
    fn drop(&mut self) {
        PLACED_TOTAL.set(false);
    }
}

/// Restore member work when the expanded art is discarded.
pub(crate) fn undoing_failed_member_work<T, E>(attempt: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let drawn = DRAWN.get();
    let placed = PlacedTotal::placed();
    let out = three_d::undoing_failed_work(attempt);
    if out.is_err() {
        DRAWN.set(drawn);
        PlacedTotal::restore(placed);
    }
    out
}

/// While it lives, the art that effects make of the symbol instances and images nested in what
/// [`crate::reshape()`] and [`evaluate_container`] are given counts toward one limit of
/// [`crate::SYMBOL_ART_MAX_NODES`] objects, over all of those calls. An instance whose art does not fit
/// in what is left stays an instance with its own effects. For a measure that evaluates the art of the
/// same symbols many times, each time placed in another way.
#[must_use]
pub struct SharedSymbolArt {
    _total: Option<PlacedTotal>,
}

impl SharedSymbolArt {
    /// Start the limit, or go on with the one that is counted already.
    pub fn enter() -> Self {
        Self { _total: PlacedTotal::enter() }
    }
}

/// The total of the art that the [`members_as_drawn`] calls running, or those in one [`PlacedTotal`],
/// make of images and symbol instances ([`DRAWN_PLACED`]).
struct DrawnPlaced;

impl DrawnPlaced {
    fn state() -> (u64, (bool, bool)) {
        DRAWN_PLACED.get()
    }

    /// Is a [`members_as_drawn`] call running or a [`PlacedTotal`] held?
    fn counting() -> bool {
        DRAWN.get().0 > 0 || PLACED_TOTAL.get()
    }

    /// The count so far, or 0 where none runs.
    fn around() -> u64 {
        if Self::counting() { Self::state().0 } else { 0 }
    }

    /// Start the count again.
    fn start() {
        DRAWN_PLACED.set((PLACED_START.get().0, Self::state().1));
    }

    /// Does image or symbol instance `n` keep its own effects after those around it: for its mask
    /// ([`has_placed_mask`]), or an image for the effects of a symbol instance
    /// ([`instance_members_as_drawn`])?
    fn stays(n: &Node) -> bool {
        has_placed_mask(n) || matches!(n.kind, NodeKind::Image(_)) && crate::reshape::has_shapeless_row(n, Self::state().1)
    }

    /// Would `nodes` more objects keep to [`crate::SYMBOL_ART_MAX_NODES`]?
    fn has_room(nodes: u64) -> bool {
        Self::state().0.saturating_add(nodes) <= crate::SYMBOL_ART_MAX_NODES
    }

    /// [`Self::has_room`] for the art of an image, which the symbol art that [`counted_in`] added to
    /// the count leaves alone.
    fn has_image_room(nodes: u64) -> bool {
        let made = Self::state().0;
        let made = if made == u64::MAX { made } else { made.saturating_sub(PLACED_START.get().1) };
        made.saturating_add(nodes) <= crate::SYMBOL_ART_MAX_NODES
    }

    /// Count `nodes` objects of the art made of an image.
    fn take(nodes: u64) {
        let (made, stay) = Self::state();
        DRAWN_PLACED.set((made.saturating_add(nodes), stay));
        DRAWN_IMAGES.set(DRAWN_IMAGES.get().saturating_add(nodes));
    }

    /// Raise the count to `total`, unless art made since has passed it already. `false` once the count
    /// is past [`crate::SYMBOL_ART_MAX_NODES`], and from then on it has no room for any art.
    fn reaches(total: u64) -> bool {
        let (made, stay) = Self::state();
        let made = made.max(total);
        let fits = made <= crate::SYMBOL_ART_MAX_NODES;
        DRAWN_PLACED.set((if fits { made } else { u64::MAX }, stay));
        fits
    }
}

impl Drop for DrawnFrame {
    fn drop(&mut self) {
        DRAWN.with(|d| {
            let (frames, members) = d.get();
            d.set((frames.saturating_sub(1), members));
        });
        if DRAWN.get().0 == 0 {
            SHOW_THEMSELVES.take();
        }
    }
}

/// Run `f` as if the [`members_as_drawn`] call running had visited all the members it may.
#[cfg(test)]
pub(crate) fn with_members_spent<T>(f: impl FnOnce() -> T) -> T {
    with_members_left(0, f)
}

/// Run `f` as if the [`members_as_drawn`] call running may visit `left` more members.
#[cfg(test)]
pub(crate) fn with_members_left<T>(left: u64, f: impl FnOnce() -> T) -> T {
    let before = DRAWN.replace((1, crate::SYMBOL_ART_MAX_NODES - left));
    let out = f();
    DRAWN.set(before);
    out
}

/// Run `f` inside a [`members_as_drawn`] call that has room for `left` more objects in the art of
/// images and symbol instances.
#[cfg(test)]
pub(crate) fn with_placed_room<T>(left: u64, f: impl FnOnce() -> T) -> T {
    let before = (DRAWN.replace((1, 0)), DRAWN_PLACED.replace((crate::SYMBOL_ART_MAX_NODES - left, (false, false))));
    let out = f();
    DRAWN.set(before.0);
    DRAWN_PLACED.set(before.1);
    out
}

/// Run `f` with room for `left` more objects in the art of images and symbol instances each time a
/// [`members_as_drawn`] call or a [`PlacedTotal`] outside any other starts the count.
#[cfg(test)]
pub(crate) fn starting_with_placed_room<T>(left: u64, f: impl FnOnce() -> T) -> T {
    let before = PLACED_START.replace((crate::SYMBOL_ART_MAX_NODES - left, 0));
    let out = f();
    PLACED_START.set(before);
    out
}

#[cfg(test)]
mod tests;
