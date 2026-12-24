//! The appearance of groups and layers.
//!
//! **Effect → Pathfinder**: live Pathfinder operations on a group (or layer). The group's direct
//! children are the Pathfinder stack (back → front). In the shape modes (Add, Subtract, Intersect,
//! Exclude, Minus Back) a child group acts as one shape — the union of its leaves, styled like its
//! top leaf — as in the Pathfinder panel. The geometry effects that all of a member's fills and
//! strokes share reshape it first, and a nested group or compound shape with a Pathfinder effect
//! takes part as the shapes that effect leaves. The fills and strokes of a nested group or layer
//! take part on the shapes that they paint on the canvas, below or above the members as its contents
//! slot says. The result replaces the children at render time; each
//! result keeps the appearance of the object whose paint it takes. Trap ([`crate::trap`]) keeps the
//! children and adds its traps above them.
//!
//! **Compound shapes** ([`compound_shape_area`]): a compound shape draws as the one area its
//! members' shape modes make, painted by its own appearance as a group's own fills and strokes
//! paint its members.
//!
//! **Container appearance** ([`evaluate_container`]): a group's or layer's own fills and strokes
//! paint every member's geometry, below or above the members as its contents slot says
//! ([`Appearance::contents_at`]); its geometry effects reshape the members as one piece; its raster
//! effects (one combined shadow) apply to the composite and stay for the renderer and exporters.

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Rect, SubPath};
use craft_pathops::{self as po, PathfinderOp};
use serde_json::Value;
use vectorcraft_doc::color::{BlendMode, Color, Paint};
use vectorcraft_doc::open_fills;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, Node, NodeId, NodeKind, ShapeMode, StrokeLayer};

use crate::reshape::SymbolNodes;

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

/// The parameters holding a Pathfinder effect's Pathfinder Options.
pub const PATHFINDER_OPTION_KEYS: [&str; 3] = ["precision", "removeRedundantPoints", "removeUnpainted"];

/// The range of a Pathfinder effect's `precision` (pt), the Pathfinder panel's range.
pub const PATHFINDER_EFFECT_PRECISION: std::ops::RangeInclusive<f64> = 0.001..=10.0;

/// The documentation of [`PATHFINDER_OPTION_KEYS`], as a literal for `concat!`.
macro_rules! options_doc {
    () => {
        "precision?: pt 0.001..10 (effect.apply: Pathfinder Options › Precision; 0.01 when missing, and a stored value that is not a number evaluates as 0.01; results are refit to within it and pieces thinner than it are dropped; Outline treats crossings closer together than precision / 10000 as one point, or than the tolerance for the art's size when that is larger), removeRedundantPoints?: bool (effect.apply: Pathfinder Options › Remove Redundant Points; false when missing; results lose the anchors that don't change their shape to within precision), removeUnpainted?: bool (effect.apply: Pathfinder Options › Divide and Outline Will Remove Unpainted Artwork; false when missing; Divide and Outline leave out the pieces of members with no visible fill, a compound shape's area going by the shape's own fill, except that Divide keeps every piece when the group or compound shape has a visible fill of its own; the other operations ignore it)"
    };
}

/// The documentation of [`PATHFINDER_OPTION_KEYS`], shared by the Pathfinder effects' parameters.
pub const PATHFINDER_OPTIONS_DOC: &str = options_doc!();

/// What a Pathfinder effect combines, as a literal for `concat!`.
macro_rules! members_doc {
    () => {
        " (groups and layers: live Pathfinder over the members, each reshaped first by its own geometry effects and by those all its painted fills and strokes share, and a nested compound shape or group with a Pathfinder effect, unless it is a clip group, as the shapes that effect leaves; a nested group's own fills and strokes take part where they paint: on its members' paths before the members' own effects)"
    };
}

/// The parameters of a Pathfinder effect other than Soft Mix.
pub const PATHFINDER_PARAMS_DOC: &str = concat!("{", options_doc!(), "}", members_doc!());

/// The parameters of Effect › Pathfinder › Soft Mix.
pub const SOFT_MIX_PARAMS_DOC: &str =
    concat!("{mixingRate?: 1..100 % (50), ", options_doc!(), "} blend overlapping fills in CMYK bottom to top", members_doc!());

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

/// Does `n` (a group or layer) carry a visible Pathfinder effect, or is it a compound shape? Those
/// of a clip group itself do not count: no Pathfinder operation runs over its clipping path and the
/// art it clips.
pub fn has_pathfinder(n: &Node) -> bool {
    n.is_compound_shape()
        || (matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. })
            && n.appearance.effects.iter().any(|e| e.visible && is_pathfinder(&e.id)))
}

/// Does a Pathfinder operation replace the members of `n`: is it a compound shape, or a group or layer
/// with a visible Pathfinder effect other than Trap, which only adds traps over its members?
pub(crate) fn cuts_members(n: &Node) -> bool {
    n.is_compound_shape() || operates(n)
}

/// Converts objects that aren't paths (e.g. text) to outline art, if possible. The paths and
/// compound paths in that art, at every depth of its groups, take part in the Pathfinder operation
/// with the object's opacity and blend mode.
pub type OutlineHook<'a> = &'a dyn Fn(&Node) -> Option<Node>;

/// The paths and compound paths `n` takes part in a compound shape or a Pathfinder operation as,
/// back to front: a compound shape as its area, a blend, an envelope or an object with a warp as
/// the art it draws, a group, layer or compound shape with a Pathfinder effect as the shapes the
/// operation leaves, and type and symbol instances as their art through `hook`. The fills and strokes
/// of a group or layer take part only inside a nested Pathfinder effect. Past
/// [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES) objects of symbol art, further
/// instances add nothing, and an evaluation that requires whole effects
/// ([`crate::try_whole_effects`]) fails. The swatches and patterns that live-effect plug-ins
/// painting their pieces name are looked up in `doc` ([`shape_art`]).
pub fn member_leaves(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Vec<Node> {
    member_leaves_in(doc, n, hook, &SymbolNodes::default())
}

/// [`member_leaves`], where the shapes that the Pathfinder effects of a compound shape leave have only
/// the compound shape's own fills and strokes, without the stroke that Outline gives them, and an
/// unplaced gradient in those stays unplaced. A compound shape in a group or layer with a Pathfinder
/// effect takes part in that effect as it is drawn, also when the effect is past its budget.
pub fn member_leaves_in_own_paint(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Vec<Node> {
    member_leaves_in(doc, n, hook, &SymbolNodes::own_paint())
}

fn member_leaves_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Vec<Node> {
    let mut out = vec![];
    leaves(doc, n, hook, nodes, None, &mut out);
    if nodes.spent() {
        crate::note_incomplete_effect();
    }
    out.retain(|l| !is_empty_operand(l));
    out
}

/// What an object whose Pathfinder operation or geometry effects leave nothing of it takes part as:
/// a shape without area. An object that has no points of its own takes no part.
fn empty_operand(n: &Node) -> Node {
    Node::group(n.id, vec![])
}

/// Is `l`, one of [`leaves`], a path or compound path without points, or an [`empty_operand`]?
fn has_no_points(l: &Node) -> bool {
    match &l.kind {
        NodeKind::Path { path, .. } => path.is_empty(),
        NodeKind::Compound { children, .. } => children.iter().all(|c| has_no_points(c)),
        _ => is_empty_operand(l),
    }
}

/// Is `l`, one of [`leaves`], an [`empty_operand`]?
fn is_empty_operand(l: &Node) -> bool {
    is_container(l)
}

/// [`member_leaves`], with the symbol art given so far counted in `nodes`, and an
/// [`empty_operand`] for each object whose Pathfinder operation or geometry effects leave nothing
/// while the symbol art budget permits the check. With `paint`, the operands of a Pathfinder effect:
/// the fills and strokes of the groups and layers take part too ([`add_own_paint`]).
fn leaves(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, paint: Option<&OwnPaint>, out: &mut Vec<Node>) {
    if !n.visible {
        return;
    }
    // A blend, an envelope, an object with a warp, or a group or compound shape with a Pathfinder
    // effect takes part as the art it draws.
    if let Some(mut art) = shape_art_in(doc, n, hook, nodes, paint.is_some()) {
        // Every path of a live object's, type's or symbol instance's art, every piece of a path
        // whose live-effect plug-in paints its pieces, and every shape a compound shape's
        // Pathfinder effect leaves is drawn inside the object's opacity and blend mode.
        let pieces = (matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || (n.is_compound_shape() && operates(n)))
            && matches!(art.kind, NodeKind::Group { .. });
        let inside = crate::needs_outline(n) || pieces;
        if inside {
            without_transparency(&mut art);
        }
        let first = out.len();
        leaves(doc, &art, hook, nodes, paint, out);
        // Visible geometry that a Pathfinder or geometry effect removes still takes part. The art of a
        // path is without leaves only when a live-effect plug-in that paints its pieces returns none.
        let drawn = out.get(first..).unwrap_or_default();
        let shape = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || !drawn.is_empty();
        if !nodes.spent()
            && drawn.iter().all(has_no_points)
            && ((shape && has_visible_geometry(doc, n, hook, nodes, false)) || holds_operation(doc, n, hook, nodes))
        {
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
        return;
    }
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => out.push(n.clone()),
        // A compound shape takes part as its area, styled like it.
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => match compound_shape_art_in(doc, n, hook, nodes) {
            Some(art) => out.push(art),
            None => {
                let first = out.len();
                for c in children {
                    leaves(doc, c, hook, nodes, paint, out);
                }
                if let Some(paint) = paint
                    && has_own_paint(n)
                {
                    let mut order = paint.take_order(out.len());
                    let members = order.split_off(first).into_iter().zip(out.split_off(first)).collect();
                    for (at, mut l) in add_own_paint(doc, n, members, nodes, &paint.segments) {
                        // The members and the group's paint are drawn together inside the opacity
                        // and blend mode of the group, so those are on the path and not on each
                        // fill and stroke, which would show the ones below through.
                        within(&mut l, n);
                        order.push(at);
                        out.push(l);
                    }
                    paint.order.set(order);
                }
            }
        },
        _ => {
            // Every path of the outline art, at any depth, is drawn inside the object's opacity
            // and blend mode. A symbol's art comes with the live objects and the instances of
            // other symbols inside it given as their art, and the type inside it outlined, so the
            // art has nothing left for `hook` to give. Its fills and strokes carry the geometry
            // effects of the instance's active fill and stroke, as the canvas draws them.
            if let Some(h) = hook
                && let Some(art) = h(n)
            {
                let mut art = match &n.kind {
                    NodeKind::SymbolInstance { symbol, .. } if nodes.charge(&art) => {
                        // As in `shape_art_in`: an envelope in the art takes part as its paths.
                        let _paths = crate::reshape::PathShapes::enter();
                        let mut art = instance_art(doc, &art, h, nodes, symbol);
                        crate::reshape::add_instance_row_effects(doc, n, &mut art);
                        crate::reshape::outline_nested_text(doc, &mut art, false);
                        transparency_into_members(&mut art, paint.is_some());
                        art
                    }
                    NodeKind::SymbolInstance { .. } => return,
                    _ => art,
                };
                without_transparency(&mut art);
                let first = out.len();
                leaves(doc, &art, None, nodes, paint, out);
                for l in out.iter_mut().skip(first) {
                    within(l, n);
                }
            }
        }
    }
}

/// `art`, a group or layer whose paths [`leaves`] draws inside the object it is the art of
/// ([`within`]), without the opacity and blend mode it has from that object: with fills or strokes of
/// its own, its paths would take them twice. Any other art keeps its own.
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
/// strokes of the groups they are in.
#[derive(Default)]
struct OwnPaint {
    /// The segments of the shapes that [`add_own_paint`] reshapes.
    segments: Cell<usize>,
    /// For each leaf up to the last group that [`add_own_paint`] stacked, its place in the order of
    /// the objects, whatever paints them: larger is further to the front, and 0 is a path that
    /// `add_own_paint` added.
    order: Cell<Vec<usize>>,
}

impl OwnPaint {
    /// The places of `len` leaves in the order of the objects ([`Self::order`]). Those past the last
    /// stacked group are in that order themselves.
    fn take_order(&self, len: usize) -> Vec<usize> {
        let mut order = self.order.take();
        order.truncate(len);
        order.extend(order.len() + 1..=len);
        order
    }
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
/// stacked by what they show: those that nothing paints are at the back, then those that only strokes
/// paint, then those with a fill. The strokes and the fills are each in the order of the canvas:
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
    if let Some(b) = crate::reshape::clip_bounds(n) {
        own.pin_gradients(b);
    }
    let on_shapes_only = ON_SHAPES_ONLY.get();
    let painting = |items: &[AppearanceItem]| -> Vec<AppearanceItem> {
        let mut items: Vec<AppearanceItem> = items.iter().filter(|i| paints(i)).cloned().collect();
        if on_shapes_only {
            items.retain(AppearanceItem::is_fill);
            if reshapes(&items) {
                items.clear();
            }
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
        let place = l.appearance.items.iter().any(paints).then(|| (top_painting_fill(&l.appearance).is_some(), CONTENTS));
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
                let shape = shape_node(n.id, s.path.clone(), s.rule, Appearance { items, ..Default::default() });
                stack.push(Stacked { place: Some((true, side)), order: 0, shape });
            }
        }
    }
    stack.sort_by_key(|s| s.place);
    stack.into_iter().map(|s| (s.order, s.shape)).collect()
}

/// The art `hook` gives for `n`, marked as that of a symbol instance when `n` is one
/// ([`vectorcraft_doc::NodeExtras::instance_art`]).
fn outline_marked(hook: OutlineHook, n: &Node) -> Option<Node> {
    let mut art = hook(n)?;
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        art.extras_mut().instance_art = true;
    }
    Some(art)
}

/// `art`, the art `hook` gave an instance of the symbol named `symbol`, with the live objects and
/// the instances of other symbols inside it given as their art
/// ([`crate::reshape::symbol_art_with`]). The art of each of those instances is marked
/// ([`outline_marked`]) and carries the geometry effects of its own active fill and stroke
/// ([`crate::reshape::add_instance_row_effects`]).
fn instance_art(doc: Option<&Document>, art: &Node, hook: OutlineHook, nodes: &SymbolNodes, symbol: &str) -> Node {
    let drawn = |m: &Node| {
        let mut a = outline_marked(hook, m)?;
        crate::reshape::add_instance_row_effects(doc, m, &mut a);
        Some(a)
    };
    crate::reshape::symbol_art_with(doc, art, &drawn, nodes, symbol)
}

/// `l`, a path drawn inside `n`: its opacity multiplied by `n`'s, and `n`'s blend mode when it is
/// not Normal.
fn within(l: &mut Node, n: &Node) {
    drawn_in(l, n.opacity, n.blend);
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
/// strokes `below` and `above` the ones `l` has of its own that paint. The opacity and blend mode of
/// `l` move onto its own fills and strokes, since the group's are not drawn with them: a path has one
/// opacity over all its fills and strokes. A fill that one in front of it hides
/// ([`hides_fills_below`]) is left out then, or it would show through. A fill under the inner half of
/// a stroke stays, and shows through that stroke.
fn add_paint(l: &mut Node, below: &[AppearanceItem], above: &[AppearanceItem]) {
    let mut own = std::mem::take(&mut l.appearance.items);
    own.retain(paints);
    if (l.opacity, l.blend) != (1.0, BlendMode::Normal)
        && let Some(front) = own.iter().rposition(hides_fills_below)
    {
        let hidden = |i: &AppearanceItem| matches!(i, AppearanceItem::Fill(f) if f.effects.is_empty());
        own = own.into_iter().enumerate().filter(|(at, i)| *at >= front || !hidden(i)).map(|(_, i)| i).collect();
    }
    for i in &mut own {
        item_drawn_in(i, l.opacity, l.blend);
    }
    (l.opacity, l.blend) = (1.0, BlendMode::Normal);
    l.appearance.items = below.iter().cloned().chain(own).chain(above.iter().cloned()).collect();
}

/// Is `item` a fill that covers the fills without effects behind it on the same path: one of an
/// opaque solid color in Normal mode, without effects or overprint?
fn hides_fills_below(item: &AppearanceItem) -> bool {
    let AppearanceItem::Fill(f) = item else { return false };
    f.effects.is_empty() && !f.overprint && f.opacity == 1.0 && f.blend == BlendMode::Normal && matches!(f.paint, Paint::Solid { .. })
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

/// Is `n` a group, layer or compound shape with a visible Pathfinder effect that gives its members,
/// or its area, other shapes when it takes part in an operation around it? With no effect or only a
/// Trap effect, a compound shape takes part as its area ([`compound_shape_art_in`]) and the members
/// of a group as they are.
fn operates(n: &Node) -> bool {
    has_pathfinder(n) && n.appearance.effects.iter().any(|e| e.visible && op_of(&e.id).is_some())
}

/// Does `n` contain visible geometry of a kind that can supply operands to [`leaves`], given `hook`?
/// Symbol art examined by the check counts against the evaluation's budget in `nodes`.
/// `outlined` means that the enclosing art evaluation outlines type even without a hook.
fn has_visible_geometry(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, outlined: bool) -> bool {
    if !n.visible || nodes.spent() {
        return false;
    }
    match &n.kind {
        NodeKind::Path { guide: false, path, .. } => !path.is_empty(),
        NodeKind::Compound { children, .. } => children.iter().any(|c| c.path_data().is_some_and(|p| !p.is_empty())),
        NodeKind::Text(_) => {
            let art = match hook {
                Some(h) => h(n),
                None if outlined || crate::has_geometry(&n.appearance.effects) => crate::outline_text(n),
                None => None,
            };
            art.is_some_and(|a| has_visible_geometry(doc, &a, None, nodes, false))
        }
        NodeKind::SymbolInstance { symbol, .. } => hook.is_some_and(|h| {
            h(n).filter(|art| nodes.charge(art)).is_some_and(|art| {
                let art = instance_art(doc, &art, h, nodes, symbol);
                has_visible_geometry(doc, &art, None, nodes, true)
            })
        }),
        NodeKind::Intertwine { .. } => hook.and_then(|h| h(n)).is_some_and(|art| has_visible_geometry(doc, &art, None, nodes, false)),
        NodeKind::Mesh(_) | NodeKind::PlacedDocument(_) => {
            let art = crate::reshape::outlined_members_with(None, doc, n, hook.unwrap_or(&crate::outline_text), nodes);
            // One that a limit leaves as it is has no paths.
            !matches!(art.kind, NodeKind::Mesh(_) | NodeKind::PlacedDocument(_)) && has_visible_geometry(doc, &art, None, nodes, true)
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            let outlined = outlined || (!operates(n) && crate::has_geometry(&n.appearance.effects));
            // The original shapes of a Shaper group are not drawn.
            let sources = usize::from(n.extras().shaper.is_some() && !n.clips());
            children.iter().skip(sources).any(|c| has_visible_geometry(doc, c, hook, nodes, outlined))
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
    if !n.visible || nodes.spent() {
        return false;
    }
    // The check covers the descendants too: an operation inside `n` on visible geometry gives `n` that geometry.
    if operates(n) {
        return has_visible_geometry(doc, n, hook, nodes, false);
    }
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => {
            // The original shapes of a Shaper group are not drawn.
            let sources = usize::from(n.extras().shaper.is_some() && !n.clips());
            n.children().is_some_and(|ch| ch.iter().skip(sources).any(|c| holds_operation(doc, c, hook, nodes)))
        }
        NodeKind::SymbolInstance { symbol, .. } => hook.is_some_and(|h| {
            // The evaluation has counted this art in `nodes`: the count here only bounds the look at it.
            let own = SymbolNodes::default();
            h(n).filter(|art| own.charge(art)).is_some_and(|art| {
                let mut art = instance_art(doc, &art, h, &own, symbol);
                crate::reshape::outline_nested_text(doc, &mut art, false);
                holds_operation(doc, &art, None, &own)
            })
        }),
        NodeKind::PlacedDocument(_) => {
            let own = SymbolNodes::default();
            let art = crate::reshape::outlined_members_with(None, doc, n, hook.unwrap_or(&crate::outline_text), &own);
            // One that a limit leaves as it is has no operations to find.
            !matches!(art.kind, NodeKind::PlacedDocument(_)) && holds_operation(doc, &art, None, &own)
        }
        _ => false,
    }
}

/// `n`, a group, layer or compound shape with visible Pathfinder effects, as a group or layer of the
/// shapes those effects leave, without the effects: how it takes part in the operation around it. Trap
/// effects are left out, since traps are laid over the members and are no shapes of theirs. Past the
/// budget of a live Pathfinder ([`pathfinder_children`]), its members' own shapes take their place,
/// or the area of a compound shape whose members are within it. `None` for any other object
/// ([`operates`]). The symbol art is counted in `nodes`. The fills and strokes of a compound shape
/// stay on the group for [`paint_members`] to give to the shapes, and the flag is set. It is not set
/// for a group or layer, nor when the group holds the own shapes of a compound shape's members, which
/// keep their own paint: the group then has none.
fn operated(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<(Node, bool)> {
    if !operates(n) {
        return None;
    }
    let shared = |shapes: Vec<Node>| -> Vec<Arc<Node>> { shapes.into_iter().map(Arc::new).collect() };
    let mut m = n.clone();
    // The original shapes of a Shaper group are not drawn, so they take no part.
    if m.extras().shaper.is_some() {
        m.extras_mut().shaper = None;
        if !m.clips()
            && let Some(members) = m.children_mut().filter(|members| !members.is_empty())
        {
            members.remove(0);
        }
    }
    m.appearance.effects.retain(|e| e.id != crate::trap::TRAP);
    let (pieces, painted) = match n.is_compound_shape().then(|| compound_area(doc, n, hook, nodes)).transpose() {
        Ok(area) => {
            let pieces = nodes.as_drawn(|| pathfinder_pieces(doc, &m, area, hook, Some(nodes)));
            (pieces.unwrap_or_else(shared), n.is_compound_shape())
        }
        Err(members) => {
            crate::note_incomplete_effect();
            m.appearance.items.clear();
            m.appearance.contents_index = None;
            (shared(members), false)
        }
    };
    m.appearance.effects.retain(|e| !is_pathfinder(&e.id));
    *m.children_mut()? = pieces;
    // The area is art now: taken again, it is no compound shape of its own.
    if n.is_compound_shape() {
        m.extras_mut().compound_shape = false;
    }
    Some((m, painted))
}

/// Give each path of `m`, the shapes that the Pathfinder effects of a compound shape leave
/// ([`operated`]), the fills and strokes of `m`, below or above the paint the shape has of its own
/// as the contents slot says: the canvas paints the compound shape's result with them. An unplaced
/// gradient is placed across all the shapes when there are several. With a fill that paints, the
/// open outlines that Outline leaves are closed ([`close_outlines`]), so that they take part filled.
/// With `own_only`, the shapes lose the paint of their own, also when `m` has no fills and strokes,
/// and an unplaced gradient stays unplaced, as `m` has it.
fn paint_members(m: &mut Node, own_only: bool) {
    fn paint(n: &mut Node, below: &[AppearanceItem], above: &[AppearanceItem], (filled, own_only): (bool, bool)) {
        for c in n.children_mut().into_iter().flatten().map(Arc::make_mut) {
            if is_container(c) {
                paint(c, below, above, (filled, own_only));
                continue;
            }
            if own_only {
                c.appearance.items.clear();
            }
            add_paint(c, below, above);
            if filled {
                close_outlines(c);
            }
        }
    }
    if m.appearance.items.is_empty() && !own_only {
        return;
    }
    let one = matches!(m.children().map(Vec::as_slice), Some([c]) if !is_container(c));
    let bounds = if one || own_only { None } else { m.geometric_bounds() };
    let contents_index = m.appearance.contents_index.take();
    let mut own = Appearance { items: std::mem::take(&mut m.appearance.items), contents_index, ..Default::default() };
    if let Some(b) = bounds {
        own.pin_gradients(b);
    }
    let (below, above) = own.split_contents();
    paint(m, below, above, (top_painting_fill(&own).is_some(), own_only));
}

/// Close the open subpaths of `n`, a path or a compound path ([`close_outline`]). A Transform effect
/// that makes copies gives an outline and its copies as the members of a compound path.
fn close_outlines(n: &mut Node) {
    match &mut n.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter_mut().for_each(close_outline),
        NodeKind::Compound { children, .. } => children.iter_mut().for_each(|c| close_outlines(Arc::make_mut(c))),
        _ => {}
    }
}

/// Close `sp` when it is open, as a fill does: with a straight line when its ends are apart, as
/// Roughen and Zig Zag leave them, or by joining the two end anchors into one when they meet. A
/// single curve that loops keeps both.
fn close_outline(sp: &mut SubPath) {
    let (Some(&first), Some(&last)) = (sp.anchors.first(), sp.anchors.last()) else { return };
    if sp.closed || sp.anchors.len() < 2 {
        return;
    }
    sp.closed = true;
    let joined = first.p.distance(last.p) <= 1e-6 && sp.anchors.len() > 2;
    if joined {
        sp.anchors.pop();
    } else if let Some(end) = sp.anchors.last_mut() {
        // A handle that points past an end would bend the closing line.
        end.h_out = last.p;
    }
    if let Some(start) = sp.anchors.first_mut() {
        start.h_in = if joined { last.h_in } else { first.p };
    }
}

/// `l`, a path or compound path from [`leaves`], as the shape its paint draws: when all its fills and
/// strokes that paint have the same visible geometry effects and those make one shape of them, the
/// effects are applied to its geometry and removed from them. Otherwise (an inset fill in a plain
/// stroke) its fills and strokes draw different shapes around its path: `l` stays as it is, and the
/// shapes the operation leaves keep the effects. So it does with a live-effect plug-in that paints
/// its pieces.
fn shaped_by_paint(doc: Option<&Document>, mut l: Node) -> Node {
    let items = &l.appearance.items;
    let mut painting = items.iter().filter(|i| paints(i));
    let Some(fx) = painting.next().map(item_geometry).filter(|fx| !fx.is_empty()) else { return l };
    if painting.any(|i| item_geometry(i) != fx) || crate::has_painted_effects(&l) {
        return l;
    }
    let Some((path, rule)) = geometry(&l) else { return l };
    let ctx = crate::GeomContext { doc, ..crate::GeomContext::of(&l) };
    let mut shape: Option<PathData> = None;
    let mut shaped = vec![];
    for i in items {
        if !paints(i) {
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
        return empty_operand(&l);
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
        leaves(doc, &art, None, &SymbolNodes::default(), None, &mut pieces);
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

/// `l`, one of [`leaves`], as the shape its paint draws ([`shaped_by_paint`]), with its segments
/// added to `segments`. Once those pass [`PATHFINDER_MAX_SEGMENTS`], the operation does not run and
/// `l` stays as it is.
fn shaped_leaf(doc: Option<&Document>, l: Node, segments: &mut usize) -> Node {
    if *segments > PATHFINDER_MAX_SEGMENTS {
        return l;
    }
    let l = shaped_by_paint(doc, l);
    *segments += segment_count(&l);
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
/// own fills and strokes, so that each path of `n` carries the transparency it is drawn with. With
/// `operands`, those with fills and strokes of their own keep theirs, which [`leaves`] gives their
/// paths once those have the fills and strokes.
fn transparency_into_members(n: &mut Node, operands: bool) {
    let Some(ch) = n.children_mut() else { return };
    for c in ch.iter_mut() {
        if !is_container(c) || c.is_compound_shape() {
            continue;
        }
        let c = Arc::make_mut(c);
        if operands && has_own_paint(c) {
            transparency_into_members(c, operands);
            continue;
        }
        let (opacity, blend) = (c.opacity, c.blend);
        if has_own_paint(c) {
            c.appearance.items.iter_mut().for_each(|i| item_drawn_in(i, opacity, blend));
        }
        if let Some(inner) = c.children_mut() {
            for g in inner.iter_mut() {
                drawn_in(Arc::make_mut(g), opacity, blend);
            }
        }
        (c.opacity, c.blend) = (1.0, BlendMode::Normal);
        transparency_into_members(c, operands);
    }
}

/// `n` as the art its visible geometry gives a compound shape or a Pathfinder operation, where that
/// is not its own paths: a live object evaluated (a blend's steps, an envelope's distorted art,
/// type inside it outlined), and a path, compound path, group, compound shape, live object, type or
/// symbol instance with visible geometry effects (such as a warp) reshaped by them, as the renderer
/// draws it. A group or layer with a Pathfinder effect holds the shapes the operation leaves, which
/// its geometry effects then reshape; a compound shape with one is a group of those shapes, each
/// with the compound shape's fills and strokes. A Trap effect adds nothing. Type and symbol
/// instances inside the art are given as their art by `hook` (without one, type is outlined and
/// symbol instances stay as they are); [`outline_object`](crate::outline_object) gives a symbol instance its symbol's art. The art
/// keeps the effects of `n` other than its geometry effects, and the groups inside it pass their
/// opacity and blend mode to the objects they hold. `None` when `n` is none of these, for images,
/// for symbol instances without geometry effects, and for one without art from `hook`. A
/// live-effect plug-in that paints its pieces makes a path, and each path of a group's or symbol's
/// art, a group of its pieces, whose swatches and patterns must be in `doc` (without one, pieces
/// that name one are refused and the path stays as it is).
pub fn shape_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Option<Node> {
    shape_art_in(doc, n, hook, &SymbolNodes::default(), false)
}

/// [`shape_art`], with the symbol art given so far counted in `nodes`. `operands` is as
/// [`transparency_into_members`] takes it.
fn shape_art_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, operands: bool) -> Option<Node> {
    let _paths = crate::reshape::PathShapes::enter();
    let mut art = reshaped_art(doc, n, hook, nodes)?;
    transparency_into_members(&mut art, operands);
    Some(art)
}

/// [`shape_art_in`] before the groups inside the art pass on their transparency.
fn reshaped_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<Node> {
    let fx = crate::reshape::geometry_effects(n);
    let marked = |m: &Node| outline_marked(hook.unwrap_or(&crate::outline_text), m);
    let outline: OutlineHook = &marked;
    // A Pathfinder operation runs before the geometry effects of its group, as on the canvas.
    if let Some((mut m, painted)) = operated(doc, n, hook, nodes) {
        if !fx.is_empty() {
            let mut owner = m.appearance.effects.clone();
            let carry;
            (m, carry) = reshaped_members(doc, &m, outline, nodes);
            if n.is_compound_shape() {
                // So do the raster effects of its fills and strokes, as in [`reshaped`].
                carry.hide_skipped(&mut owner);
                crate::raster::follow_items_of(&mut m, &owner, n.id.0);
            }
        }
        if painted {
            paint_members(&mut m, nodes.takes_own_paint());
        }
        return Some(m);
    }
    match &n.kind {
        // A path with a live-effect plug-in that paints its pieces: the group of its pieces, each
        // with its own paints, as the renderer draws it.
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } if !fx.is_empty() => {
            let painted = crate::reshape::has_painted_effects(n).then(|| crate::reshape::reshape(doc, n, None)).flatten();
            Some(painted.unwrap_or_else(|| reshaped(n, n, doc)))
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } if !fx.is_empty() => match compound_shape_art_in(doc, n, hook, nodes) {
            Some(area) => Some(reshaped(&area, n, doc)),
            None => Some(reshaped_members(doc, n, outline, nodes).0),
        },
        // A symbol instance with a warp: its symbol's art placed by the instance, with the type
        // inside it outlined, reshaped as one piece, as the renderer draws it. The fills and strokes
        // of the art then carry the geometry effects of the instance's active fill and stroke.
        NodeKind::SymbolInstance { symbol, .. } if !fx.is_empty() => {
            let h = hook?;
            let art = h(n).filter(|art| nodes.charge(art))?;
            // The raster effects in the art then follow the instance's own Transform effects as well.
            let later = crate::raster::LaterGroups::enter(n);
            let mut art = instance_art(doc, &art, h, nodes, symbol);
            crate::reshape::outline_nested_text(doc, &mut art, false);
            members_as_drawn(doc, &mut art);
            crate::reshape::add_instance_row_effects(doc, n, &mut art);
            drop(later);
            let carry = crate::reshape::reshape_leaves_carrying(&mut art, &fx, &n.appearance.effects, doc);
            // The art's own fills and strokes follow the effects as its members do.
            if carry.moves(&art.appearance) {
                carry.apply(&mut art.appearance);
            }
            (art.opacity, art.blend, art.isolate) = (n.opacity, n.blend, n.isolate);
            art.appearance.effects = n.appearance.effects.clone();
            without_geometry_effects(&mut art, n.id.0);
            Some(art)
        }
        NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => None,
        _ if crate::needs_outline(n) && (vectorcraft_doc::live::is_live(n) || !fx.is_empty()) => {
            crate::reshape::as_art_with(None, doc, n, None, outline, nodes)
        }
        _ => None,
    }
}

/// `n`, a group or layer, with its members, given as their art by `outline`, reshaped as one piece by
/// its visible geometry effects and without those effects, and how its gradients followed them. The
/// symbol art is counted in `nodes`.
fn reshaped_members(doc: Option<&Document>, n: &Node, outline: OutlineHook, nodes: &SymbolNodes) -> (Node, crate::Carry) {
    let fx = crate::reshape::geometry_effects(n);
    // The members' raster effects then follow the group's own Transform effects as well.
    let later = crate::raster::LaterGroups::enter(n);
    let mut m = crate::reshape::outlined_members_with(None, doc, n, outline, nodes);
    // The members' own effects run first, as on the canvas.
    members_as_drawn(doc, &mut m);
    drop(later);
    let carry = crate::reshape::reshape_leaves_carrying(&mut m, &fx, &n.appearance.effects, doc);
    // The group's own fills and strokes follow the effects as its members do.
    if carry.moves(&m.appearance) {
        carry.apply(&mut m.appearance);
    }
    without_geometry_effects(&mut m, n.id.0);
    (m, carry)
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
/// compound shape, or its members are past a live Pathfinder's budget ([`PATHFINDER_MAX_SEGMENTS`],
/// [`PATHFINDER_MAX_OVERLAPS`], [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES)).
pub fn compound_shape_area(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Option<PathData> {
    compound_shape_area_in(doc, n, hook, &SymbolNodes::default())
}

/// [`compound_shape_area`], with the symbol art given so far counted in `nodes`.
fn compound_shape_area_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<PathData> {
    n.is_compound_shape().then(|| compound_area(doc, n, hook, nodes).ok()).flatten()
}

/// The area compound shape `n` draws ([`compound_shape_area`]), or past the budget the shapes its
/// members take part as ([`leaves`]). The symbol art is counted in `nodes`.
fn compound_area(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Result<PathData, Vec<Node>> {
    let mut all: Vec<Node> = vec![];
    // Each member that has a shape: its operation and how many of the leaves are its.
    let mut members: Vec<(po::BoolOp, usize)> = vec![];
    for c in n.children().into_iter().flatten() {
        let before = all.len();
        leaves(doc, c, hook, nodes, None, &mut all);
        if all.len() > before {
            members.push((shape_op(c.extras().shape_mode), all.len() - before));
        }
    }
    if nodes.spent() || !within_budget(&all) {
        return Err(all);
    }
    if all.is_empty() {
        return Ok(PathData::default());
    }
    let parts: Vec<(PathData, FillRule)> = all.iter().map(|l| geometry(l).unwrap_or_default()).collect();
    let refs: Vec<(&PathData, FillRule)> = parts.iter().map(|(p, r)| (p, *r)).collect();
    Ok(po::boolean_n(&refs, |inside| {
        let (mut start, mut area) = (0, false);
        for (k, (op, count)) in members.iter().enumerate() {
            // `inside` is ascending: the first leaf at or after `start` tells whether one of this member's is in it.
            let here = inside.get(inside.partition_point(|&i| i < start)).is_some_and(|&i| i < start + count);
            start += count;
            area = if k == 0 { here } else { op.apply(area, here) };
        }
        area
    }))
}

/// Compound shape `n` as one path of its area ([`compound_shape_area`]) with its appearance,
/// opacity and blend mode: how it takes part in a Pathfinder operation.
pub fn compound_shape_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Option<Node> {
    compound_shape_art_in(doc, n, hook, &SymbolNodes::default())
}

/// [`compound_shape_art`], with the symbol art given so far counted in `nodes`.
fn compound_shape_art_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<Node> {
    let area = compound_shape_area_in(doc, n, hook, nodes)?;
    let mut art = Node::path(n.id, area, Appearance { items: n.appearance.items.clone(), ..Default::default() });
    (art.opacity, art.blend) = (n.opacity, n.blend);
    Some(art)
}

/// A result path styled like `src` (its appearance, opacity and blend mode).
fn styled(src: &Node, path: PathData, outline: bool) -> Node {
    let mut appearance = Appearance { items: src.appearance.items.clone(), ..Default::default() };
    if outline {
        // The edges take the paint, opacity, blend mode and overprint of the top fill that paints,
        // or of the top stroke that paints when no fill does.
        let layer = shown_item(&src.appearance);
        let mut stroke = StrokeLayer::new(layer.map_or(Paint::None, |i| i.paint().clone()), 1.0);
        if let Some(i) = layer {
            (stroke.opacity, stroke.blend, stroke.overprint) = (i.opacity(), i.blend(), i.overprint());
        }
        appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
    }
    let mut n = Node::path(src.id, path, appearance);
    n.opacity = src.opacity;
    n.blend = src.blend;
    n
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
    let mut segments = 0usize;
    let mut boxes: Vec<Rect> = vec![];
    for l in leaves {
        let Some((path, _)) = geometry(l) else { continue };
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

/// Evaluate the visible Pathfinder effects of `group` in order: the resulting child objects.
/// `None` when the group has no Pathfinder effect. Past the budget ([`PATHFINDER_MAX_SEGMENTS`],
/// [`PATHFINDER_MAX_OVERLAPS`], [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES) for
/// each effect) it returns the children as they are, and a Trap effect with too many shapes near each
/// other ([`crate::trap::try_traps`]) adds no traps; both fail an evaluation that requires whole
/// effects ([`crate::try_whole_effects`]). The geometry effects that all the fills and strokes of a
/// member share reshape it before the operation, and a group, layer or compound shape with a
/// Pathfinder effect of its own takes part as the shapes that effect leaves. The swatches and
/// patterns that live-effect plug-ins painting their pieces name are looked up in `doc`
/// ([`shape_art`]).
pub fn pathfinder_children(doc: Option<&Document>, group: &Node, hook: Option<OutlineHook>) -> Option<Vec<Arc<Node>>> {
    if !has_pathfinder(group) {
        return None;
    }
    let source: &[Arc<Node>] = group.children()?;
    // A layer's ruler guides take no part in the operation: they stay above its result.
    let art = Node::guide_run_start(source);
    if art < source.len() {
        let mut without = group.clone();
        if let Some(ch) = without.children_mut() {
            ch.truncate(art);
        }
        let mut out = pathfinder_children(doc, &without, hook)?;
        out.extend(source.iter().skip(art).cloned());
        return Some(out);
    }
    let area = if group.is_compound_shape() {
        let Some(area) = compound_shape_area(doc, group, hook) else {
            crate::note_incomplete_effect();
            return Some(source.to_vec());
        };
        Some(area)
    } else {
        None
    };
    Some(pathfinder_pieces(doc, group, area, hook, None).unwrap_or_else(|_| source.to_vec()))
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

/// The shapes the visible Pathfinder effects of `group` leave ([`pathfinder_children`]), or past the
/// budget the shapes its members take part as ([`leaves`]), so that an operation around it does not
/// work them out again. `area` is the area of a compound shape ([`compound_shape_area`]), whose
/// effects take that area instead of the members. With `shared`, the symbol art is counted there
/// instead of afresh for each effect.
fn pathfinder_pieces(
    doc: Option<&Document>,
    group: &Node,
    area: Option<PathData>,
    hook: Option<OutlineHook>,
    shared: Option<&SymbolNodes>,
) -> Result<Vec<Arc<Node>>, Vec<Node>> {
    // The members' shapes, kept for a later effect that passes the budget.
    let mut members: Option<Vec<Node>> = None;
    let several = shared.is_some() && group.appearance.effects.iter().filter(|e| e.visible && op_of(&e.id).is_some()).count() > 1;
    let for_mix = MIXING.get();
    let past_budget = |shapes: Vec<Node>, members: Option<Vec<Node>>, nodes: &SymbolNodes| {
        crate::note_incomplete_effect();
        // The shapes of a mix are not for an operation around it that is none: that one takes them
        // with their transparency on their own fills and strokes ([`add_group_paint`]). A compound
        // shape among them is painted as it is drawn ([`member_leaves_in_own_paint`]).
        if shared.is_some() && MIXING.get() && !for_mix && !nodes.spent() && !group.is_compound_shape() {
            let _drawn = Mixing(MIXING.replace(false));
            let nodes = SymbolNodes::default();
            let (mut lv, paint) = (vec![], OwnPaint::default());
            for c in group.children().into_iter().flatten() {
                leaves(doc, c, hook, &nodes, Some(&paint), &mut lv);
            }
            return Err(shaped_leaves(doc, lv, &mut 0));
        }
        Err(members.unwrap_or(shapes))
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
        Node::path(group.id, PathData::default(), Appearance { items, ..Default::default() })
    });
    let style_of = |s: &Node| -> Option<Node> {
        let a = area_style.as_ref().filter(|_| s.id == group.id && s.appearance.items.is_empty())?;
        let mut a = a.clone();
        (a.opacity, a.blend) = (s.opacity, s.blend);
        Some(a)
    };
    let mut stack: Vec<Arc<Node>> = match area {
        Some(area) if area.is_empty() => vec![],
        // The group's own appearance paints the area ([`evaluate_container`]), so the art has none.
        Some(area) => vec![Arc::new(Node::path(group.id, area, Appearance::default()))],
        None => group.children().cloned().unwrap_or_default(),
    };
    for (at, e) in group.appearance.effects.iter().enumerate().filter(|(_, e)| e.visible) {
        let mixes = |e: &Effect| e.visible && matches!(op_of(&e.id), Some(PathfinderOp::HardMix | PathfinderOp::SoftMix));
        let _mixing = Mixing::enter(group.appearance.effects.iter().skip(at).any(mixes));
        if e.id == crate::trap::TRAP {
            let (mut lv, own) = (vec![], SymbolNodes::default());
            let nodes = shared.unwrap_or(&own);
            let paint = OwnPaint::default();
            for c in &stack {
                leaves(doc, c, hook, nodes, Some(&paint), &mut lv);
            }
            let lv = shaped_leaves(doc, lv, &mut 0);
            if nodes.spent() || !within_budget(&lv) {
                return past_budget(lv, members, nodes);
            }
            let (ids, srcs): (Vec<NodeId>, Vec<crate::trap::TrapSource>) = lv
                .iter()
                .filter_map(|l| {
                    let (path, rule) = geometry(l)?;
                    let fill = top_painting_fill(&l.appearance).map_or(Paint::None, |i| i.paint().clone());
                    Some((l.id, crate::trap::TrapSource { path, rule, fill }))
                })
                .unzip();
            let Some(made) = crate::trap::try_traps(&srcs, &crate::trap::TrapOptions::from_params(&e.params)) else {
                crate::note_incomplete_effect();
                continue;
            };
            stack.extend(made.into_iter().map(|p| Arc::new(crate::trap::trap_node(ids.get(p.from).copied().unwrap_or(NodeId(0)), p))));
            continue;
        }
        let Some(op) = op_of(&e.id) else { continue };
        let options = PathfinderEffectOptions::from_params(&e.params);
        let shape_mode =
            matches!(op, PathfinderOp::Unite | PathfinderOp::MinusFront | PathfinderOp::Intersect | PathfinderOp::Exclude | PathfinderOp::MinusBack);
        let own = SymbolNodes::default();
        let nodes = shared.unwrap_or(&own);
        let (mut segments, paint) = (0, OwnPaint::default());
        // The leaves of each member, and their places in the order of the objects.
        let (mut all, mut orders): (Vec<Vec<Node>>, Vec<Vec<usize>>) = (vec![], vec![]);
        for c in &stack {
            let mut lv = vec![];
            leaves(doc, c, hook, nodes, Some(&paint), &mut lv);
            orders.push(paint.take_order(lv.len()));
            all.push(shaped_leaves(doc, lv, &mut segments));
        }
        if nodes.spent() || !within_budget(all.iter().flatten()) {
            return past_budget(all.into_iter().flatten().collect(), members, nodes);
        }
        if several && members.is_none() {
            members = Some(all.iter().flatten().cloned().collect());
        }
        // In the region of a clipping path, only Remove Unpainted Artwork of Divide goes by the shapes'
        // paint. The other operations take them in the order of the objects, whose effects they keep.
        if ON_SHAPES_ONLY.get() && !(op == PathfinderOp::Divide && options.remove_unpainted) {
            for (lv, order) in all.iter_mut().zip(&mut orders) {
                let mut stacked: Vec<(usize, Node)> = std::mem::take(order).into_iter().zip(std::mem::take(lv)).collect();
                stacked.sort_by_key(|(at, _)| *at);
                (*order, *lv) = stacked.into_iter().unzip();
            }
        }
        // Crop cuts to the frontmost object, whatever paints it, and to nothing when its effects leave
        // nothing of that object. The paths that [`add_own_paint`] adds are no objects.
        if op == PathfinderOp::Crop {
            let front_of = |(lv, order): (&Vec<Node>, &Vec<usize>)| -> Option<usize> {
                let objects = lv.iter().zip(order).enumerate().filter(|(_, (l, at))| **at > 0 && (is_empty_operand(l) || !has_no_points(l)));
                objects.max_by_key(|(_, (_, at))| **at).map(|(i, _)| i)
            };
            let front = all.iter().zip(&orders).enumerate().rev().find_map(|(k, member)| Some((k, front_of(member)?)));
            if let Some((k, i)) = front {
                let l = all[k].remove(i);
                all.push(vec![l]);
            }
        }
        // (style source, shape) per stack entry; keys index `sources`.
        let mut sources: Vec<Node> = vec![];
        let mut shapes: Vec<po::Shape> = vec![];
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
                let parts: Vec<(PathData, FillRule)> = lv.iter().filter_map(geometry).collect();
                let refs: Vec<(&PathData, FillRule)> = parts.iter().map(|(p, r)| (p, *r)).collect();
                let key = sources.len() as u64;
                let mark = lv.iter().flat_map(|l| l.appearance.items.iter()).find(|i| is_region_mark(i)).cloned();
                if let Some(mut top) = lv.pop() {
                    if let Some(mark) = mark.filter(|_| !has_visible_fill(&top)) {
                        top.appearance.items.push(mark);
                    }
                    let united = po::unite_all_with(&refs, options.precision);
                    if united.is_empty() && !parts.is_empty() {
                        collapsed.push(key);
                    }
                    shapes.push(po::Shape::new(united, FillRule::NonZero, key));
                    sources.push(top);
                }
            } else {
                for l in lv {
                    if is_empty_operand(&l) {
                        let key = sources.len() as u64;
                        collapsed.push(key);
                        shapes.push(po::Shape::new(PathData::default(), FillRule::NonZero, key));
                        sources.push(l);
                    } else if let Some((p, r)) = geometry(&l) {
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
            return Ok(vec![]);
        }
        shapes.retain(|s| !s.path.is_empty() && s.path.subpaths.iter().all(|sp| sp.anchors.iter().all(|a| a.p.x.is_finite() && a.p.y.is_finite())));
        if shapes.is_empty() {
            return Ok(vec![]);
        }
        // Remove Redundant Points: each result loses the anchors that don't change its shape.
        let tidy = |path: PathData| if options.remove_redundant_points { po::remove_redundant_points(&path, options.precision) } else { path };
        stack = if op == PathfinderOp::SoftMix {
            let rate = mixing_rate(&e.params);
            po::regions_with(&shapes, options.precision)
                .into_iter()
                .filter(|r| !r.path.is_empty())
                .map(|r| Arc::new(soft_mix_face(tidy(r.path), &r.sources, rate, &shapes, &sources)))
                .collect()
        } else if op == PathfinderOp::HardMix {
            po::regions_with(&shapes, options.precision)
                .into_iter()
                .filter(|r| !r.path.is_empty())
                .map(|r| Arc::new(hard_mix_face(tidy(r.path), &r.sources, &shapes, &sources)))
                .collect()
        } else {
            // Divide and Outline Will Remove Unpainted Artwork: the pieces of members with no
            // visible fill go.
            let unpainted = options.remove_unpainted
                && match op {
                    PathfinderOp::Divide => !own_fill,
                    PathfinderOp::Outline => true,
                    _ => false,
                };
            let fill_sources: Vec<Option<Node>> = sources.iter().map(style_of).collect();
            let fill_source = |k: u64| fill_sources[k as usize].as_ref().unwrap_or(&sources[k as usize]);
            po::pathfinder_with(op, &shapes, options.precision)
                .into_iter()
                .filter(|r| !r.path.is_empty() && !(unpainted && !has_visible_fill(fill_source(r.key))))
                .map(|r| {
                    let outline = op == PathfinderOp::Outline;
                    let src = if outline { fill_source(r.key) } else { &sources[r.key as usize] };
                    Arc::new(styled(src, tidy(r.path), outline))
                })
                .collect()
        };
    }
    Ok(stack)
}

fn mixing_rate(params: &Value) -> f64 {
    params.get("mixingRate").and_then(|v| v.as_f64()).filter(|r| r.is_finite() && *r > 0.0 && *r <= 100.0).map(|r| r / 100.0).unwrap_or(0.5)
}

fn fill_cmyk(src: &Node) -> Option<[f32; 4]> {
    // The top fill that paints: a hidden fill adds no color.
    let paint = top_painting_fill(&src.appearance)?.paint().clone();
    let color = paint.color()?;
    let tinted = match paint {
        Paint::Solid { tint, .. } => color.tinted(tint),
        _ => color,
    };
    Some(tinted.to_cmyk())
}

/// One face of a Soft Mix: CMYK blended bottom to top at `rate`; no stroke.
fn soft_mix_face(path: PathData, covering: &[usize], rate: f64, shapes: &[po::Shape], sources: &[Node]) -> Node {
    let rate = rate as f32;
    let mut cmyk: Option<[f32; 4]> = None;
    for &si in covering {
        let Some(ch) = fill_cmyk(&sources[shapes[si].key as usize]) else { continue };
        cmyk = Some(match cmyk {
            None => ch,
            Some(acc) => {
                let t = rate;
                let u = 1.0 - t;
                [acc[0] * u + ch[0] * t, acc[1] * u + ch[1] * t, acc[2] * u + ch[2] * t, acc[3] * u + ch[3] * t]
            }
        });
    }
    let fill = cmyk.map(|c| Paint::solid(Color::cmyk(c[0], c[1], c[2], c[3]))).unwrap_or(Paint::None);
    soft_mix_styled(path, covering, shapes, sources, fill)
}

/// One face of a Hard Mix: the max of each CMYK channel over every covering shape's fill; no stroke.
fn hard_mix_face(path: PathData, covering: &[usize], shapes: &[po::Shape], sources: &[Node]) -> Node {
    let mut cmyk = [0.0f32; 4];
    let mut painted = false;
    for &si in covering {
        let Some(ch) = fill_cmyk(&sources[shapes[si].key as usize]) else { continue };
        for (out, v) in cmyk.iter_mut().zip(ch) {
            *out = out.max(v);
        }
        painted = true;
    }
    let fill = if painted { Paint::solid(Color::cmyk(cmyk[0], cmyk[1], cmyk[2], cmyk[3])) } else { Paint::None };
    soft_mix_styled(path, covering, shapes, sources, fill)
}

fn soft_mix_styled(path: PathData, covering: &[usize], shapes: &[po::Shape], sources: &[Node], fill: Paint) -> Node {
    let top = covering.last().and_then(|&si| sources.get(shapes[si].key as usize));
    let mut n = Node::path(top.map_or(NodeId(0), |s| s.id), path, Appearance::basic(fill, Paint::None, 0.0));
    if let Some(src) = top {
        n.opacity = src.opacity;
        n.blend = src.blend;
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
    item.visible()
        && !item.paint().is_none()
        && match item {
            AppearanceItem::Stroke(s) => s.width > 0.0,
            AppearanceItem::Fill(_) => true,
        }
}

/// Does `item` make a piece of its own when a path's fills and strokes are taken apart: does it
/// paint, or does it stand for an open path that a vector file holds unpainted
/// ([`vectorcraft_doc::open_fills::OpenFill::Outline`])?
pub(crate) fn makes_piece(item: &AppearanceItem) -> bool {
    paints(item) || matches!(item, AppearanceItem::Fill(f) if f.open == vectorcraft_doc::open_fills::OpenFill::Outline)
}

/// Can the effects of `item`, a fill or stroke of `n`, change what `n` draws? Those of a visible
/// one that has a paint can, a stroke of no weight included (Rasterize's white background draws
/// for it), and those of any visible one of a symbol instance, whose art takes them on its own
/// fills and strokes.
pub fn draws_effects(n: &Node, item: &AppearanceItem) -> bool {
    item.visible() && (!item.paint().is_none() || matches!(n.kind, NodeKind::SymbolInstance { .. }))
}

/// Has `n` a visible fill that paints, as the Pathfinder panel's Remove Unpainted Artwork counts it?
pub(crate) fn has_visible_fill(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !f.paint.is_none()))
}

/// Do the own fills or strokes of `n`, a group or layer, paint anything?
pub(crate) fn has_own_paint(n: &Node) -> bool {
    is_container(n) && n.appearance.items.iter().any(paints)
}

/// Does `n`, a group or layer, have an appearance of its own to evaluate: a fill or stroke that
/// paints, or a visible effect other than Pathfinder (evaluated by [`pathfinder_children`])?
pub fn has_container_appearance(n: &Node) -> bool {
    is_container(n) && (has_own_paint(n) || n.appearance.effects.iter().any(|e| e.visible && !is_pathfinder(&e.id)))
}

/// The regions a group's or layer's own fills and strokes paint, in document space, each with its
/// fill rule: every visible member path and compound path, type as its glyph outlines and live
/// objects evaluated; a compound shape as its area, with the symbol instances among its members
/// as their symbols' art from `doc`; a clip group or clipping layer (`n` itself or one among its
/// members) as the region its clipping path clips to ([`crate::clip::clip_outline`]), so members
/// it hides add nothing. Images, other symbol instances, the art marked as that of an instance
/// ([`vectorcraft_doc::NodeExtras::instance_art`]) and guides add nothing. A Repeat counts the
/// Repeats in the art of `doc`'s symbols that its instances show toward its instance budget.
pub fn member_shapes(doc: Option<&Document>, n: &Node) -> Vec<(PathData, FillRule)> {
    shapes_in(doc, n, None)
}

/// [`member_shapes`], or with `paint` the shapes for [`add_own_paint`]: type without a fill or stroke
/// of its own above its characters is then one path for each run, as its art has them, and the
/// objects of each compound shape count in `paint`. A compound shape is worked out once more here than
/// for its own part in the operation, so nested ones multiply; past the budget they add nothing.
fn shapes_in(doc: Option<&Document>, n: &Node, paint: Option<&SymbolNodes>) -> Vec<(PathData, FillRule)> {
    fn push(doc: Option<&Document>, n: &Node, paint: Option<&SymbolNodes>, out: &mut Vec<(PathData, FillRule)>) {
        if !n.visible || n.extras().instance_art {
            return;
        }
        match &n.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => out.extend(crate::reshape::leaf_geometry(n)),
            NodeKind::Group { .. } if n.is_compound_shape() => {
                let hook = |c: &Node| crate::outline_object(doc, c);
                let area = match paint {
                    Some(nodes) if !nodes.charge(n) => return,
                    Some(nodes) => compound_shape_area_in(doc, n, Some(&hook), nodes),
                    None => compound_shape_area(doc, n, Some(&hook)),
                };
                match area {
                    Some(area) => out.push((area, FillRule::NonZero)),
                    None => members(doc, n, paint, out),
                }
            }
            NodeKind::Text(t) => {
                let (each, all) = crate::reshape::glyph_outlines(t);
                let paths = if paint.is_some() && !n.appearance.split_contents().1.iter().any(paints) { each } else { vec![all] };
                for path in paths.iter().filter(|p| !p.elements().is_empty()) {
                    out.push((PathData::from_bezpath(path).transformed(t.xf), FillRule::NonZero));
                }
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } => members(doc, n, paint, out),
            _ if vectorcraft_doc::live::is_live(n) => members(doc, &crate::reshape::outlined_members(doc, n), paint, out),
            _ => {}
        }
    }
    fn members(doc: Option<&Document>, n: &Node, paint: Option<&SymbolNodes>, out: &mut Vec<(PathData, FillRule)>) {
        // A clip group whose clipping type's strokes paint around it is outlined as that clip
        // group: the strokes outside the clip add nothing.
        if let Some(inner) = crate::reshape::painted_clip_inner(n) {
            return members(doc, inner, paint, out);
        }
        // A clip group shows its members only inside its clipping path: its outline is that
        // region, not the clipped members' own shapes, which may reach far outside it (#7289).
        let clip = n.children().and_then(|ch| ch.first());
        if n.clips() {
            // The clipping path takes part in an operation as its own shapes, and the region it clips
            // to can have them in another form.
            if ON_SHAPES_ONLY.get() {
                clip.into_iter().for_each(|c| push(doc, c, paint, out));
                return;
            }
            out.extend(clip.and_then(|c| crate::clip::clip_outline(c)).map(|(bp, rule)| (PathData::from_bezpath(&bp), rule)));
            return;
        }
        let stored = n.clip_paint_bounds();
        // The original shapes of a Shaper group are not drawn, so they are no part of a region.
        let sources = usize::from(ON_SHAPES_ONLY.get() && n.extras().shaper.is_some());
        for c in n.children().into_iter().flatten().skip(sources).filter(|c| stored.is_none_or(|bounds| !bounds.excludes_node(c))) {
            push(doc, c, paint, out);
        }
    }
    let _paths = crate::reshape::PathShapes::enter();
    let mut out = vec![];
    members(doc, n, paint, &mut out);
    out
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
/// mix ([`Mixing`]), whose faces do not take them. `None` when it paints nothing.
fn item_art(id: NodeId, item: &AppearanceItem, shapes: &[(PathData, FillRule)], bounds: Option<Rect>) -> Option<Node> {
    if !paints(item) || shapes.is_empty() {
        return None;
    }
    let mut ap = Appearance { items: vec![item.clone()], ..Default::default() };
    if let Some(b) = bounds {
        ap.pin_gradients(b);
    }
    if let [(path, rule)] = shapes {
        return Some(shape_node(id, path.clone(), *rule, ap));
    }
    let mixing = MIXING.get();
    if !mixing {
        match &mut ap.items[0] {
            AppearanceItem::Fill(f) => (f.opacity, f.blend) = (1.0, Default::default()),
            AppearanceItem::Stroke(s) => (s.opacity, s.blend) = (1.0, Default::default()),
        }
    }
    let children = shapes.iter().map(|(p, r)| Arc::new(shape_node(id, p.clone(), *r, ap.clone()))).collect();
    let mut g = Node::group(id, children);
    if !mixing {
        (g.opacity, g.blend) = (item.opacity(), item.blend());
    }
    Some(g)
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

struct PreparedContainer {
    m: Node,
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
    let (before, from) = fx.split_at(first);
    crate::reshape::reshape_leaves_carrying(&mut m, before, &n.appearance.effects, doc);
    clear_open_marks(&mut m);
    mark_open_parts(&mut m);
    crate::reshape::reshape_leaves_carrying(&mut m, from, &n.appearance.effects, doc);
    if hide_open_parts(&mut m) { member_shapes(doc, &m) } else { vec![] }
}

/// Take the name off the members of `n` whose own name is the mark of [`mark_open_parts`].
fn clear_open_marks(n: &mut Node) {
    let marked = |c: &Node| c.name.as_deref() == Some(open_fills::OPEN_PARTS);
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
/// subpaths becomes a group of the two. A group that is a clipping path stays as it is: its members
/// make one area together.
fn mark_open_parts(n: &mut Node) {
    let clip = n.clips();
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        if is_container(c) {
            if !c.is_compound_shape() && !(clip && i == 0) {
                mark_open_parts(Arc::make_mut(c));
            }
            continue;
        }
        if matches!(c.kind, NodeKind::Path { guide: true, .. }) {
            continue;
        }
        let Some((path, rule)) = crate::reshape::leaf_geometry(c) else { continue };
        let (Some(open), Some(closed)) = (open_fills::parts(open_fills::OPEN_PARTS, &path), open_fills::parts(open_fills::CLOSED_PARTS, &path))
        else {
            continue;
        };
        if open.subpaths.is_empty() {
            continue;
        }
        let mark = Some(open_fills::OPEN_PARTS.to_string());
        if closed.subpaths.is_empty() {
            Arc::make_mut(c).name = mark;
            continue;
        }
        let part = |path: PathData| {
            let mut p = shape_node(c.id, path, rule, (*c.appearance).clone());
            p.visible = c.visible;
            p
        };
        let mut open = part(open);
        open.name = mark;
        *c = Arc::new(Node::group(c.id, vec![Arc::new(open), Arc::new(part(closed))]));
    }
}

/// Hide the paths in `n` that [`mark_open_parts`] marked, and the clip groups whose clipping path is
/// one. False when that is the clipping path of `n` itself.
fn hide_open_parts(n: &mut Node) -> bool {
    let clip = n.clips();
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        let marked = c.name.as_deref() == Some(open_fills::OPEN_PARTS);
        if marked && clip && i == 0 {
            return false;
        }
        if marked || (is_container(c) && !c.is_compound_shape() && !hide_open_parts(Arc::make_mut(c))) {
            Arc::make_mut(c).visible = false;
        }
    }
    true
}

/// The existing container pass up to its own rows becoming art. Keep its carried appearance for
/// rendering, and retain the same Carry for freezing only missing stored placements separately.
fn prepare_container(doc: Option<&Document>, n: &Node) -> Option<PreparedContainer> {
    if !is_container(n) {
        return None;
    }
    let pathfinder = has_pathfinder(n);
    let fx = crate::reshape::geometry_effects(n);
    let paint = has_own_paint(n);
    if !pathfinder && fx.is_empty() && !paint {
        return None;
    }
    let mut m = n.clone();
    let mut carry = crate::Carry::default();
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
        let hook = |c: &Node| crate::outline_object(doc, c);
        let result = pathfinder_children(doc, &m, Some(&hook)).unwrap_or_default();
        if let Some(ch) = m.children_mut() {
            *ch = result;
        }
        // The area is art now: drawn again, it is no compound shape of its own.
        m.extras_mut().compound_shape = false;
    }
    if !fx.is_empty() {
        {
            // The members' raster effects then follow the group's own Transform effects as well.
            let _later = crate::raster::LaterGroups::enter(n);
            // The live members with their own effects, then the other members with theirs.
            m = crate::reshape::outlined_members(doc, &m);
            members_as_drawn(doc, &mut m);
        }
        // An effect that can close an open subpath runs on the members before the group's own fills
        // paint them, so which subpaths those fills leave out is settled before the first such effect.
        if n.appearance.items.iter().any(open_fills::fills_only_closed) && fx.iter().any(|e| !open_fills::keeps_ends(&e.id)) {
            before_effects = Some((m.clone(), vectorcraft_doc::live::generation_refusals()));
        }
        carry = crate::reshape::reshape_leaves_carrying(&mut m, &fx, &n.appearance.effects, doc);
        // The group's own fills and strokes paint the members as a whole: their gradients follow
        // the effects as the members' do.
        if paint && carry.moves(&m.appearance) {
            carry.apply(&mut m.appearance);
        }
    }
    m.appearance.effects = crate::raster::without_geometry(&m.appearance.effects, n.id.0);
    m.appearance.effects.retain(|e| !is_pathfinder(&e.id));
    Some(PreparedContainer { m, guides, paint, carry, before_effects })
}

/// `n`, a group or layer, as plain art: its Pathfinder effects evaluated, its geometry effects
/// reshaping all its members as one piece (the whole art's bounds as their reference box) after
/// the members' own geometry and Pathfinder effects ([`members_as_drawn`]), and its
/// own fills and strokes turned into art painting the members' geometry ([`member_shapes`]) below
/// the members (after a clipping path) or above them, as its contents slot says. Its
/// transparency, opacity mask and raster effects stay. `None` when it has none of these. Live
/// objects among the members are evaluated with the symbols of `doc` (see [`member_shapes`]), and
/// a Pathfinder operation or compound shape takes the symbol instances among its members as their
/// symbols' art from `doc`. A Transform effect that makes copies with raster effects listed before
/// it gives each copy those raster effects ([`copied_container`]).
pub fn evaluate_container(doc: Option<&Document>, n: &Node) -> Option<Node> {
    if !is_container(n) {
        return None;
    }
    if let Some(t) = crate::reshape::copied_container_raster_at(n) {
        return Some(copied_container(doc, n, t));
    }
    let PreparedContainer { mut m, guides, paint, before_effects, .. } = prepare_container(doc, n)?;
    if paint {
        // A clip group whose clipping type paints strokes is now a group of a clip group and those
        // strokes ([`crate::reshape::paint_type_clip`]): its own fills and strokes paint inside
        // that clip group. Such groups among the members are measured as their clip groups.
        let wrapped = n.clips() && crate::reshape::painted_clip_inner(&m).is_some();
        let (shapes, bounds) = (member_shapes(doc, &m), crate::reshape::clip_bounds(&m));
        // The members went through the effects once already, and the budgets were charged for it.
        let closed = before_effects.map(|(m, refusals)| vectorcraft_doc::live::without_second_charge(refusals, || closed_shapes(doc, n, m)));
        let painted = |i: &AppearanceItem| match &closed {
            Some(closed) if open_fills::fills_only_closed(i) => {
                // Settled before the effects, which can open a closed subpath too (Dashes).
                let mut i = i.clone();
                i.effects_mut().retain(|e| e.id != open_fills::CLOSED_PARTS);
                item_art(n.id, &i, closed, bounds)
            }
            _ => item_art(n.id, i, &shapes, bounds),
        };
        let art = |items: &[AppearanceItem]| -> Vec<Arc<Node>> { items.iter().filter_map(painted).map(Arc::new).collect() };
        let (below, above) = m.appearance.split_contents();
        let (below, above) = (art(below), art(above));
        let at = usize::from(wrapped || m.clips());
        let inner_id = wrapped.then(|| crate::reshape::painted_clip_inner(&m).map(|inner| inner.id)).flatten();
        let target = if let Some(id) = inner_id {
            m.children_mut().and_then(|ch| ch.iter_mut().find(|c| c.clips() && c.id == id)).map(Arc::make_mut)
        } else {
            Some(&mut m)
        };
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
    Some(m)
}

/// The exact pre-copy source shared by rendering and stored gradient placement.
fn copied_container_source(doc: Option<&Document>, n: &Node, t: usize) -> (Node, Vec<Arc<Node>>, Node) {
    let mut m = n.clone();
    let mut guides = vec![];
    take_sublayer_guides(&mut m, &mut guides, &Node::is_ruler_guide);
    let mut source = m.clone();
    source.appearance.effects = n.appearance.effects.get(..t).unwrap_or_default().to_vec();
    // With no geometry effect before the Transform effect, `evaluate_container` leaves the members'
    // own effects live (it only paints the group's own fills and strokes): the members are drawn
    // first, so their effects apply before the copies are made.
    if crate::reshape::geometry_effects(&source).is_empty() {
        // The members' raster effects follow the group's own Transform effects as well.
        let _later = crate::raster::LaterGroups::enter(n);
        source = crate::reshape::outlined_members(doc, &source);
        members_as_drawn(doc, &mut source);
    }
    (m, guides, source)
}

/// `n`, a group or layer whose own effects split at `t` ([`crate::reshape::copied_container_raster_at`]),
/// as plain art: the effects before the Transform effect at `t` evaluated on its members as one
/// piece ([`evaluate_container`]), with the raster effects among them, and that piece copied by the
/// Transform effect, each copy a group of its own carrying those raster effects moved, turned,
/// reflected and scaled with it ([`crate::reshape::copied_container_art`]). The art keeps the kind,
/// transparency and opacity mask of `n` and the raster effects from `t` on, which paint once around
/// all the copies; a clip group's or clipping layer's copies each clip, and the art itself does not.
/// Its ruler guides, those in its sublayers and groups included, go once above the copies, hidden
/// and locked as their containers were.
fn copied_container(doc: Option<&Document>, n: &Node, t: usize) -> Node {
    let (mut m, guides, source) = copied_container_source(doc, n, t);
    let mut piece = evaluate_container(doc, &source).unwrap_or_else(|| {
        let mut p = source.clone();
        p.appearance.effects = crate::raster::without_geometry(&p.appearance.effects, n.id.0);
        p
    });
    // The piece is one copy: the transparency, opacity mask and guides stay on the art.
    piece.name = None;
    piece.visible = true;
    piece.locked = false;
    (piece.opacity, piece.blend, piece.isolate) = (1.0, Default::default(), false);
    piece.extras_mut().mask = None;
    // The copies are made about the piece's bounds, measured first: a layer leaves its hidden
    // members out of them, and a group does not.
    let bounds = piece.geometric_bounds();
    // A layer's copies are groups in it.
    if let NodeKind::Layer { children, clip, .. } = &mut piece.kind {
        piece.kind = NodeKind::Group { children: std::mem::take(children), clip: *clip };
    }
    let (art, effects) = crate::reshape::copied_container_art(doc, n, t, piece, bounds);
    let copies = art.children().cloned().unwrap_or_default();
    if let NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } = &mut m.kind {
        *children = copies;
        *clip = false;
    }
    m.appearance.items.clear();
    m.appearance.contents_index = None;
    m.appearance.effects = effects;
    if let Some(ch) = m.children_mut() {
        ch.extend(guides);
    }
    m
}

/// Freeze representable fitted own paints to the box the container pass gives them, retaining
/// every live effect and already explicit placement. Hidden-only containers the pass does not
/// evaluate stay unchanged; this does not add a different fallback to `evaluate_container`.
pub fn pinned_container_appearance(doc: &Document, n: &Node) -> Option<Appearance> {
    if !n.appearance.has_unplaced_gradient() {
        return None;
    }
    if let Some(t) = crate::reshape::copied_container_raster_at(n) {
        let (_, _, source) = copied_container_source(Some(doc), n, t);
        let pinned = pinned_container_appearance(doc, &source)?;
        let mut out = (*n.appearance).clone();
        out.items = pinned.items;
        return Some(out);
    }
    let PreparedContainer { m, carry, .. } = prepare_container(Some(doc), n)?;
    let bounds = crate::reshape::clip_bounds(&m)?;
    let mut out = (*n.appearance).clone();
    let mut changed = false;
    for (item, original) in out.items.iter_mut().zip(&n.appearance.items) {
        if paints(original)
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
/// draw. A clip group's clipping path only takes the geometry effects in it into its geometry
/// ([`crate::clip::with_clip_effects_applied_while`]), and the members of a clipping group or
/// compound path count toward the limit below. A group or layer in a clipping path that has
/// geometry effects of its own is walked twice, once for its members' effects and once for its
/// own, and its members count each time. Images, symbol instances and the other objects
/// that `own_effects_art` leaves alone stay as they are, and so does a group or layer with a 3D
/// effect with everything in it. Calls nested in one another, through the
/// groups and layers it walks and the art it evaluates (symbol art and Pathfinder members
/// included), stop at [`vectorcraft_doc::depth::MAX_DEPTH`] deep, and together they replace at
/// most [`crate::SYMBOL_ART_MAX_NODES`] members: past either limit, members stay as they are. Once
/// a placement limit ([`vectorcraft_doc::live::reserve_placement_work`]) refuses art, the members
/// left stay as they are too. One left with an effect this applies ([`is_undrawn`]) in an inline
/// graphic makes that graphic incomplete ([`crate::reshape::note_inline_art_left`]). A limit on the
/// work ([`vectorcraft_doc::live::counts_work`]) also takes the objects that each replacement adds
/// and making it did not reserve.
pub(crate) fn members_as_drawn(doc: Option<&Document>, n: &mut Node) {
    let refused = || !vectorcraft_doc::live::reserve_placement_work(|| 0);
    let frame = if refused() { None } else { DrawnFrame::enter() };
    let Some(_frame) = frame else {
        crate::reshape::note_inline_art_left(|| holds_undrawn(n));
        return;
    };
    let clip = usize::from(n.clips());
    let Some(ch) = n.children_mut() else { return };
    // The art `make` gives in place of `was`; `None` as well when the placement limit refuses it.
    let replaced = |was: &Node, make: &dyn Fn() -> Option<Node>| {
        if !vectorcraft_doc::live::counts_work() {
            return make();
        }
        let added = |art: &Option<Node>| art.as_ref().map_or(0, |a| a.count_with_masks().saturating_sub(was.count_with_masks()));
        vectorcraft_doc::live::charging_unreserved(make, added).flatten()
    };
    // The clipping path's own geometry effects shape it before the effects around it do.
    if clip == 1
        && let Some(first) = ch.first_mut()
        && let Some(applied) = replaced(first, &|| crate::clip::with_clip_effects_applied_while(first, DrawnFrame::take_member))
    {
        *first = Arc::new(applied);
    }
    let mut members = ch.iter_mut().skip(clip).filter(|c| c.visible);
    while let Some(c) = members.next() {
        if refused() || !DrawnFrame::take_member() {
            crate::reshape::note_inline_art_left(|| is_undrawn(c) || members.any(|c| is_undrawn(c)));
            return;
        }
        // A group or layer with a 3D effect stays whole: the geometry effects listed after its 3D
        // effect reshape its 3D art.
        if is_container(c) && (crate::has_solid(c) || crate::has_revolve(c)) {
            continue;
        }
        let art = replaced(c, &|| {
            if !is_container(c) {
                crate::reshape::own_effects_art(doc, c)
            } else if has_pathfinder(c) || !crate::reshape::geometry_effects(c).is_empty() {
                evaluate_container(doc, c)
            } else {
                None
            }
        });
        match art {
            Some(a) => *c = Arc::new(a),
            None if is_container(c) => members_as_drawn(doc, Arc::make_mut(c)),
            None => {}
        }
    }
}

/// Is `n`, a member of a group or layer, one that [`members_as_drawn`] replaces, or does it hold one?
fn is_undrawn(n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    if !is_container(n) {
        return crate::reshape::has_own_effects_art(n);
    }
    !crate::has_solid(n) && !crate::has_revolve(n) && (has_pathfinder(n) || !crate::reshape::geometry_effects(n).is_empty() || holds_undrawn(n))
}

/// Does `n` have a member that [`members_as_drawn`] replaces, at any depth of its groups and layers?
fn holds_undrawn(n: &Node) -> bool {
    let mut members = n.children().into_iter().flatten();
    members.by_ref().take(usize::from(n.clips())).any(|c| crate::clip::clip_takes_geometry(c, true)) || members.any(|c| is_undrawn(c))
}

thread_local! {
    /// How many [`members_as_drawn`] calls are running, one inside another, and how many members
    /// they have visited since the outermost one started.
    static DRAWN: std::cell::Cell<(usize, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// One running [`members_as_drawn`] call, counted in [`DRAWN`] until it is dropped.
struct DrawnFrame;

impl DrawnFrame {
    /// Count one more call; `None` when [`vectorcraft_doc::depth::MAX_DEPTH`] are running. The
    /// outermost call starts the count of members again.
    fn enter() -> Option<Self> {
        let (frames, members) = DRAWN.with(|d| d.get());
        if frames >= vectorcraft_doc::depth::MAX_DEPTH {
            return None;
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
}

impl Drop for DrawnFrame {
    fn drop(&mut self) {
        DRAWN.with(|d| {
            let (frames, members) = d.get();
            d.set((frames.saturating_sub(1), members));
        });
    }
}

/// Run `f` as if the [`members_as_drawn`] call running had visited all the members it may.
#[cfg(test)]
pub(crate) fn with_members_spent<T>(f: impl FnOnce() -> T) -> T {
    let before = DRAWN.replace((1, crate::SYMBOL_ART_MAX_NODES));
    let out = f();
    DRAWN.set(before);
    out
}

#[cfg(test)]
mod tests;
