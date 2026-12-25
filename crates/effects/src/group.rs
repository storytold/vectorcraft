//! The appearance of groups and layers.
//!
//! **Effect → Pathfinder**: live Pathfinder operations on a group (or layer). The group's direct
//! children are the Pathfinder stack (back → front). In the shape modes (Add, Subtract, Intersect,
//! Exclude, Minus Back) a child group acts as one shape — the union of its leaves, styled like its
//! top leaf — as in the Pathfinder panel. The result replaces the children at render time; each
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

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Rect};
use craft_pathops::{self as po, PathfinderOp};
use serde_json::Value;
use vectorcraft_doc::color::{BlendMode, Color, Paint};
use vectorcraft_doc::open_fills;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeId, NodeKind, ShapeMode, StrokeLayer};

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

/// The parameters of a Pathfinder effect other than Soft Mix.
pub const PATHFINDER_PARAMS_DOC: &str = concat!("{", options_doc!(), "} (groups and layers: live Pathfinder over the members)");

/// The parameters of Effect › Pathfinder › Soft Mix.
pub const SOFT_MIX_PARAMS_DOC: &str = concat!(
    "{mixingRate?: 1..100 % (50), ",
    options_doc!(),
    "} blend overlapping fills in CMYK bottom to top (groups and layers: live Pathfinder over the members)"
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

/// Does `n` (a group or layer) carry a visible Pathfinder effect, or is it a compound shape?
pub fn has_pathfinder(n: &Node) -> bool {
    n.is_compound_shape()
        || (matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. })
            && n.appearance.effects.iter().any(|e| e.visible && is_pathfinder(&e.id)))
}

/// Does a Pathfinder operation replace the members of `n`: is it a compound shape, or a group or layer
/// with a visible Pathfinder effect other than Trap, which only adds traps over its members?
pub(crate) fn cuts_members(n: &Node) -> bool {
    n.is_compound_shape() || (has_pathfinder(n) && n.appearance.effects.iter().any(|e| e.visible && op_of(&e.id).is_some()))
}

/// Converts objects that aren't paths (e.g. text) to outline art, if possible. The paths and
/// compound paths in that art, at every depth of its groups, take part in the Pathfinder operation
/// with the object's opacity and blend mode.
pub type OutlineHook<'a> = &'a dyn Fn(&Node) -> Option<Node>;

/// The paths and compound paths `n` takes part in a compound shape or a Pathfinder operation as,
/// back to front: a compound shape as its area, a blend, an envelope or an object with a warp as
/// the art it draws, and type and symbol instances as their art through `hook`. Past
/// [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES) objects of symbol art, further
/// instances add nothing. The swatches and patterns that live-effect plug-ins painting their
/// pieces name are looked up in `doc` ([`shape_art`]).
pub fn member_leaves(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Vec<Node> {
    let mut out = vec![];
    leaves(doc, n, hook, &SymbolNodes::default(), &mut out);
    out
}

/// [`member_leaves`], with the symbol art given so far counted in `nodes`, inside the art of the
/// symbols that `n` names ([`vectorcraft_doc::NodeExtras::inside_symbols`]).
fn leaves(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, out: &mut Vec<Node>) {
    let _operand = OperandArt::enter();
    let _refused = RefusedScope::enter(doc);
    let around = n.extras().inside_symbols.as_deref().unwrap_or_default();
    in_symbols(around, || leaves_inside(doc, n, hook, nodes, out));
}

fn leaves_inside(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes, out: &mut Vec<Node>) {
    #[cfg(test)]
    OBJECTS_WALKED.with(|w| w.set(w.get() + 1));
    // An image drawn with its own effects adds nothing, as one without effects does.
    if !n.visible || crate::reshape::is_drawn_image(n) {
        return;
    }
    // A blend, an envelope or an object with a warp takes part as the art it draws.
    if let Some(art) = shape_art_in(doc, n, hook, nodes) {
        let first = out.len();
        in_symbol_of(n, || leaves(doc, &art, hook, nodes, out));
        // Every path of a live object's, type's or symbol instance's art, and every piece of a path
        // or compound shape whose live-effect plug-in paints its pieces, is drawn inside the object's
        // opacity and blend mode. A compound shape past the budget is still one, with its members.
        let one_path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || n.is_compound_shape();
        let pieces = one_path && matches!(art.kind, NodeKind::Group { .. }) && !art.is_compound_shape();
        if pieces && out.len() == first {
            nodes.note_emptied();
        }
        if crate::needs_outline(n) || pieces {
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
            Ok(art) => out.push(art),
            // Past the budget its members take part, as those of a group do.
            Err(Some(members)) => out.extend(members),
            Err(None) => {
                for c in children {
                    leaves(doc, c, hook, nodes, out);
                }
            }
        },
        _ => {
            // Every path of the outline art, at any depth, is drawn inside the object's opacity
            // and blend mode. A symbol's art has nothing left for `hook` to give.
            let art = |h: OutlineHook| match &n.kind {
                NodeKind::SymbolInstance { .. } => plain_instance_art(doc, n, h, nodes),
                _ => h(n),
            };
            if let Some(art) = hook.and_then(art) {
                let first = out.len();
                in_symbol_of(n, || leaves(doc, &art, None, nodes, out));
                for l in out.iter_mut().skip(first) {
                    within(l, n);
                }
            }
        }
    }
}

/// The art `hook` gives symbol instance `n`, with the live objects and the instances of other symbols
/// inside it given as their art ([`crate::reshape::symbol_art_with`]). The art of each of those
/// instances carries the geometry effects of its own active fill and stroke ([`art_with_rows`]), and
/// one with geometry effects of its own or in perspective is drawn with them, as it is outside a
/// symbol ([`instance_as_drawn`]). An instance that [`stays_with_effects`] stays in the art, for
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
            return instance_as_drawn(doc, m, hook, nodes);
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
    Some(crate::reshape::symbol_art_with(doc, &art, &|m: &Node| art_with_rows(doc, m, hook, nodes), &draw, nodes, &shown))
}

/// The art `hook` gives `m`. That of a symbol instance carries the geometry effects of the instance's
/// active fill and stroke ([`crate::reshape::add_instance_row_effects`]), except for an envelope
/// ([`SymbolNodes::in_envelope`]).
fn art_with_rows(doc: Option<&Document>, m: &Node, hook: OutlineHook, nodes: &SymbolNodes) -> Option<Node> {
    let mut art = hook(m)?;
    if !nodes.in_envelope() {
        crate::reshape::add_instance_row_effects(doc, m, &mut art);
    }
    Some(art)
}

/// The art of symbol instance `n` before its own geometry effects ([`instance_art`]), with the type
/// inside it outlined, projected onto the plane of `n` when it is in perspective, and the opacity and
/// blend mode of its groups moved onto the objects they hold. Its fills and strokes carry the geometry
/// effects of the instance's active fill and stroke, as the canvas draws them.
fn plain_instance_art(doc: Option<&Document>, n: &Node, hook: OutlineHook, nodes: &SymbolNodes) -> Option<Node> {
    // As in `shape_art_in`: an envelope in the art takes part as its paths.
    let _paths = crate::reshape::PathShapes::enter();
    let mut art = instance_art(doc, n, hook, nodes)?;
    crate::reshape::add_instance_row_effects(doc, n, &mut art);
    crate::reshape::outline_nested_text(doc, &mut art, false);
    crate::reshape::project_onto_plane(&mut art, n, doc);
    in_symbol_of(n, || draw_left_instances(doc, &mut art, hook, nodes));
    transparency_into_members(&mut art);
    Some(art)
}

/// The art symbol instance `n` takes part in a Pathfinder operation as, its own geometry effects
/// applied ([`shape_art_in`]).
fn instance_as_drawn(doc: Option<&Document>, n: &Node, hook: OutlineHook, nodes: &SymbolNodes) -> Option<Node> {
    if crate::reshape::geometry_effects(n).is_empty() { plain_instance_art(doc, n, hook, nodes) } else { shape_art_in(doc, n, Some(hook), nodes) }
}

/// Replace the visible symbol instances with geometry effects of their own that evaluation left in the
/// groups and layers of `n` by the art they draw ([`instance_as_drawn`]): those whose effects run
/// after the ones of the group or instance around them. Each is drawn inside the art of the symbols
/// that it names ([`vectorcraft_doc::NodeExtras::inside_symbols`]), and one without art draws nothing.
/// A group or layer with geometry effects that holds one is reshaped by them first.
fn draw_left_instances(doc: Option<&Document>, n: &mut Node, hook: OutlineHook, nodes: &SymbolNodes) {
    fn holds_left(n: &Node) -> bool {
        let mut members = n.children().into_iter().flatten().filter(|c| c.visible);
        is_container(n) && members.any(|c| crate::reshape::has_instance_geometry(c) || holds_left(c))
    }
    if !is_container(n) {
        return;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| c.visible) {
        if is_container(c)
            && !c.is_compound_shape()
            && !crate::reshape::geometry_effects(c).is_empty()
            && holds_left(c)
            && let Some(art) = reshaped_art(doc, c, None, nodes)
        {
            *c = Arc::new(art);
        }
        if crate::reshape::has_instance_geometry(c) {
            let around = c.extras().inside_symbols.clone().unwrap_or_default();
            let art = in_symbols(&around, || instance_as_drawn(doc, c, hook, nodes));
            let mut art = crate::reshape::in_place_of(art.unwrap_or_else(|| Node::group(c.id, vec![])), c);
            transparency_onto_members(&mut art);
            *c = Arc::new(art);
        } else if is_container(c) {
            draw_left_instances(doc, Arc::make_mut(c), hook, nodes);
        }
    }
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

/// Move the opacity and blend mode of every group and layer inside `n` (not `n` itself, and not
/// compound shapes, which take part with their own) onto the objects it holds ([`drawn_in`]), so
/// that each path of `n` carries the transparency it is drawn with.
fn transparency_into_members(n: &mut Node) {
    let Some(ch) = n.children_mut() else { return };
    for c in ch.iter_mut() {
        if !is_container(c) || c.is_compound_shape() {
            continue;
        }
        let c = Arc::make_mut(c);
        transparency_onto_members(c);
        transparency_into_members(c);
    }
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
/// draws it. Type and symbol instances inside the art are given as their art by `hook` (without
/// one, type is outlined and symbol instances stay as they are);
/// [`outline_object`](crate::outline_object) gives a symbol instance its symbol's art. The art
/// keeps the effects of `n` other than its geometry effects and, for a symbol instance, its visible
/// Pathfinder effects ([`effects_for_art`]). The groups inside it pass their opacity and blend mode
/// to the objects they hold. `None` when `n` is none of these, for images,
/// for symbol instances without geometry effects, and for one without art from `hook`. A
/// live-effect plug-in that paints its pieces makes a path, a compound shape's area (from the shape's
/// own effect list, without a visible Pathfinder effect there other than Trap), and each path of a
/// group's or symbol's art, a group of its pieces, whose swatches and patterns must be in `doc`
/// (without one, pieces that name one are refused and the path stays as it is).
pub fn shape_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>) -> Option<Node> {
    let _operand = OperandArt::enter();
    shape_art_in(doc, n, hook, &SymbolNodes::default())
}

/// [`shape_art`], with the symbol art given so far counted in `nodes`.
fn shape_art_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<Node> {
    let _paths = crate::reshape::PathShapes::enter();
    let _refused = RefusedScope::enter(doc);
    let mut art = reshaped_art(doc, n, hook, nodes)?;
    if let Some(h) = hook {
        in_symbol_of(n, || draw_left_instances(doc, &mut art, h, nodes));
    }
    transparency_into_members(&mut art);
    Some(art)
}

/// [`shape_art_in`] before the groups inside the art pass on their transparency.
fn reshaped_art(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Option<Node> {
    let fx = crate::reshape::geometry_effects(n);
    let outline = hook.unwrap_or(&crate::outline_text);
    match &n.kind {
        // A path with a live-effect plug-in that paints its pieces: the group of its pieces, each
        // with its own paints, as the renderer draws it.
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } if !fx.is_empty() => {
            let painted = crate::reshape::has_painted_effects(n).then(|| crate::reshape::reshape(doc, n, None)).flatten();
            Some(painted.unwrap_or_else(|| reshaped(n, n, doc)))
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } if !fx.is_empty() => match compound_shape_art_in(doc, n, hook, nodes).ok() {
            // An empty area adds nothing, whatever a plug-in makes of an empty path.
            Some(area) if area.path_data().is_some_and(PathData::is_empty) => Some(area),
            // With a plug-in in its own list that paints its pieces, as a path takes part (above). One
            // that only its fills or strokes have stays on them.
            Some(area) => {
                let painted = own_effects_of_area(n).filter(|fx| crate::reshape::paints_pieces(fx)).and_then(|effects| {
                    let mut path = area.clone();
                    path.appearance = Appearance { effects, ..(*area.appearance).clone() }.into();
                    if doc.is_some() {
                        return crate::reshape::reshape(doc, &path, None);
                    }
                    // Without a document, pieces that name a swatch are refused, which `reshaped` does
                    // not count as an incomplete effect.
                    let (made, incomplete) = crate::geometry::trial_effects(|| crate::reshape::reshape(None, &path, None));
                    made.filter(|_| !incomplete)
                });
                Some(painted.unwrap_or_else(|| reshaped(&area, n, doc)))
            }
            None => {
                // The members' raster effects then follow the group's own Transform effects as well.
                let later = crate::raster::LaterGroups::enter(n);
                let mut m = crate::reshape::outlined_members_with(None, doc, n, &|m: &Node| art_with_rows(doc, m, outline, nodes), nodes);
                // The members' own effects run first, as on the canvas.
                counted_in(nodes, || members_as_drawn(doc, &mut m));
                drop(later);
                let carry = crate::reshape::reshape_leaves_carrying(&mut m, &fx, &n.appearance.effects, doc);
                // The group's own fills and strokes follow the effects as its members do.
                if carry.moves(&m.appearance) {
                    carry.apply(&mut m.appearance);
                }
                carry.hide_skipped(&mut m.appearance.effects);
                without_geometry_effects(&mut m, n.id.0);
                Some(m)
            }
        },
        // A symbol instance with a warp: its symbol's art placed by the instance, with the type
        // inside it outlined, reshaped as one piece, as the renderer draws it. The fills and strokes
        // of the art then carry the geometry effects of the instance's active fill and stroke. In the
        // art of another symbol, where copies multiply at each level, those that its Transform
        // effects ask for are counted before they are made.
        NodeKind::SymbolInstance { .. } if !fx.is_empty() => {
            // The raster effects in the art then follow the instance's own Transform effects as well.
            let later = crate::raster::LaterGroups::enter(n);
            let mut art = instance_art(doc, n, hook?, nodes)?;
            crate::reshape::outline_nested_text(doc, &mut art, false);
            counted_in(nodes, || instance_members_as_drawn(doc, n, &mut art));
            crate::reshape::add_instance_row_effects(doc, n, &mut art);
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
            let carry = crate::reshape::reshape_leaves_carrying(&mut art, &fx, &n.appearance.effects, doc);
            if let Some(copied) = copied {
                nodes.charge_count((art.count_with_masks() as u64).saturating_sub(copied));
            }
            crate::reshape::project_onto_plane(&mut art, n, doc);
            // The art's own fills and strokes follow the effects as its members do.
            if carry.moves(&art.appearance) {
                carry.apply(&mut art.appearance);
            }
            (art.opacity, art.blend, art.isolate) = (n.opacity, n.blend, n.isolate);
            // `carry` tells the skipped effects by their index in `n`'s list, before the Pathfinder effects
            // leave it.
            let mut shown = n.clone();
            carry.hide_skipped(&mut shown.appearance.effects);
            art.appearance.effects = effects_for_art(&shown);
            without_geometry_effects(&mut art, n.id.0);
            Some(art)
        }
        NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => None,
        _ if crate::needs_outline(n) && (vectorcraft_doc::live::is_live(n) || !fx.is_empty()) => {
            crate::reshape::as_art_with(None, doc, n, None, &|m: &Node| art_with_rows(doc, m, outline, nodes), nodes)
        }
        _ => None,
    }
}

/// The effects of symbol instance `n` for the group of its art: all but its visible Pathfinder effects,
/// which do nothing on an instance and would combine the members of the group.
pub(crate) fn effects_for_art(n: &Node) -> Vec<vectorcraft_doc::Effect> {
    n.appearance.effects.iter().filter(|e| !(e.visible && is_pathfinder(&e.id))).cloned().collect()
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
    compound_shape_area_in(doc, n, hook, &SymbolNodes::default()).ok()
}

/// [`compound_shape_area`], with the symbol art given so far counted in `nodes`. Where that gives
/// `None`, this gives what [`leaves`] gives for the members one after another, or nothing when they
/// were not all gathered here: for an object that is not a compound shape, for one refused before
/// ([`refused_before`]), and once `nodes` has refused symbol art, which it then does for all the
/// members.
fn compound_shape_area_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Result<PathData, Option<Vec<Node>>> {
    let _refused = RefusedScope::enter(doc);
    let Some(children) = n.children().filter(|_| n.is_compound_shape() && !nodes.spent()) else { return Err(None) };
    if refused_before(n, None, hook.is_some(), nodes) {
        return Err(None);
    }
    let (counted, emptied_before) = (CountedArt::now(nodes), nodes.emptied());
    let mut all: Vec<Node> = vec![];
    // Each member that has a shape: its operation and how many of the leaves are its.
    let mut members: Vec<(po::BoolOp, usize)> = vec![];
    for c in children {
        let (before, emptied) = (all.len(), nodes.emptied());
        leaves(doc, c, hook, nodes, &mut all);
        // A member left without a shape because the live-effect plug-in of a path or compound shape
        // returned no pieces to paint has no area and no leaf, and its shape mode counts. Inside a
        // group or symbol instance with geometry effects of its own, such a shape is not counted: the
        // art of that object no longer holds it ([`members_as_drawn`]).
        if all.len() > before || nodes.emptied() > emptied {
            members.push((shape_op(c.extras().shape_mode), all.len() - before));
        }
    }
    let spent = nodes.spent();
    if spent || !within_budget(&all) {
        note_refused(n, None, hook.is_some(), nodes, counted, nodes.emptied() > emptied_before);
        return Err((!spent).then_some(all));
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
    compound_shape_art_in(doc, n, hook, &SymbolNodes::default()).ok()
}

/// [`compound_shape_art`], with the symbol art given so far counted in `nodes`, or the members' leaves
/// where [`compound_shape_area_in`] gives them.
fn compound_shape_art_in(doc: Option<&Document>, n: &Node, hook: Option<OutlineHook>, nodes: &SymbolNodes) -> Result<Node, Option<Vec<Node>>> {
    let area = compound_shape_area_in(doc, n, hook, nodes)?;
    let mut art = Node::path(n.id, area, Appearance { items: n.appearance.items.clone(), ..Default::default() });
    (art.opacity, art.blend) = (n.opacity, n.blend);
    Ok(art)
}

/// A compound shape, or a group or layer with Pathfinder effects, past the budget of a live
/// Pathfinder, with what its answer depends on.
struct RefusedShape {
    members: Vec<Arc<Node>>,
    /// The effects of a group or layer, `None` for the area of a compound shape.
    effects: Option<Vec<vectorcraft_doc::Effect>>,
    /// Did the group or layer have a visible fill of its own, which keeps unpainted pieces?
    own_fill: bool,
    /// Were type and symbol instances given as art?
    hooked: bool,
    /// Was it found while art was drawn ([`RefusedScope::enter_drawing`])?
    drawing: bool,
    /// Was it in the art that an envelope maps ([`SymbolNodes::in_envelope`])?
    in_envelope: bool,
    /// The symbols around it ([`SHOWN`]).
    around: Vec<String>,
    /// The art counted before its members were gathered.
    counted: CountedArt,
    /// Did its symbol art pass [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES)?
    spent: bool,
    /// Did a live-effect plug-in leave a shape in it without a piece ([`SymbolNodes::note_emptied`])?
    emptied: bool,
    /// Had a limit stopped the drawing of members by then ([`DrawnFrame::cut_short`])?
    cut_short: bool,
    /// How many [`members_as_drawn`] calls were running: nested too deep, they leave members as they are.
    frames: usize,
}

/// How much of the room for symbol art is taken at one moment.
#[derive(Clone, Copy)]
struct CountedArt {
    /// Counted in the [`SymbolNodes`] of the operation.
    nodes: u64,
    /// Counted by the [`members_as_drawn`] calls around it ([`DrawnPlaced::around`]).
    placed: u64,
}

impl CountedArt {
    fn now(nodes: &SymbolNodes) -> Self {
        Self { nodes: crate::SYMBOL_ART_MAX_NODES.saturating_sub(nodes.left()), placed: DrawnPlaced::around() }
    }

    /// Is a shape refused with `self` counted refused with `now` counted too? One whose symbol art did
    /// not fit (`spent`) is when no more room is left now. A total that is past the limit leaves symbol
    /// art out without refusing the shape ([`counted_in`]), so it needs an answer found with one.
    fn refuses(self, now: Self, spent: bool) -> bool {
        (now.placed != u64::MAX || self.placed == u64::MAX) && (!spent || self.nodes <= now.nodes && self.placed <= now.placed)
    }
}

/// The [`RefusedShape`]s of one evaluation with `doc`, by their id and how many objects they hold.
pub(crate) struct RefusedShapes {
    doc: Option<*const Document>,
    /// Is art being drawn now ([`RefusedScope::enter_drawing`])?
    drawing: bool,
    shapes: HashMap<(NodeId, usize), Vec<RefusedShape>>,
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

/// The key of `n` in [`RefusedShapes`].
fn refused_key(n: &Node) -> (NodeId, usize) {
    (n.id, n.children().into_iter().flatten().map(|c| c.count()).sum())
}

/// Did the evaluation that is running find `n`, with the same members, past the budget already: its area
/// as a compound shape, or with `effects`, the result of its Pathfinder effects? Counts in `nodes` that
/// its symbol art passed the limit and that a plug-in left a shape in it without a piece, as gathering
/// its members does. An answer found where a limit can have left members without their own effects does
/// not count where they still get them ([`DrawnFrame::cut_short`], [`RefusedShape::frames`]).
fn refused_before(n: &Node, effects: Option<&[vectorcraft_doc::Effect]>, hooked: bool, nodes: &SymbolNodes) -> bool {
    let found = REFUSED.with_borrow(|refused| {
        let RefusedShapes { drawing, shapes, .. } = refused.as_ref().filter(|r| !r.shapes.is_empty())?;
        let members = n.children()?;
        let counted = CountedArt::now(nodes);
        let same = |r: &&RefusedShape| {
            r.counted.refuses(counted, r.spent)
                && (!r.cut_short || DrawnFrame::cut_short())
                && r.frames <= DRAWN.get().0
                && r.effects.as_deref() == effects
                && r.own_fill == (effects.is_some() && has_visible_fill(n))
                && (r.hooked, r.drawing) == (hooked, *drawing)
                && r.in_envelope == nodes.in_envelope()
                && SHOWN.with_borrow(|shown| r.around == *shown)
                && r.members == *members
        };
        shapes.get(&refused_key(n))?.iter().find(same).map(|r| (r.spent, r.emptied))
    });
    let Some((spent, emptied)) = found else { return false };
    if spent {
        nodes.charge_count(u64::MAX);
    }
    if emptied {
        nodes.note_emptied();
    }
    true
}

/// Keep `n` for [`refused_before`]. `nodes` counted the symbol art of its members, starting with
/// `counted`, and `emptied` tells whether a plug-in left a shape in it without a piece.
fn note_refused(n: &Node, effects: Option<&[vectorcraft_doc::Effect]>, hooked: bool, nodes: &SymbolNodes, counted: CountedArt, emptied: bool) {
    let Some(members) = n.children().cloned() else { return };
    let shape = RefusedShape {
        members,
        effects: effects.map(<[_]>::to_vec),
        own_fill: effects.is_some() && has_visible_fill(n),
        hooked,
        drawing: false,
        in_envelope: nodes.in_envelope(),
        around: SHOWN.with_borrow(Vec::clone),
        counted,
        spent: nodes.spent(),
        emptied,
        cut_short: DrawnFrame::cut_short(),
        frames: DRAWN.get().0,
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
    /// How many objects [`leaves`] and [`members_as_drawn`] have looked at on this thread.
    static OBJECTS_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

thread_local! {
    /// Is the art being made what an object takes part in a Pathfinder operation or a compound shape
    /// as ([`OperandArt`])?
    static OPERAND_ART: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Until it is dropped, [`members_as_drawn`] gives a compound shape as the one path it takes part in
/// an operation as ([`compound_shape_operand`]), not as the art it draws. [`leaves`] and [`shape_art`]
/// hold it for all the art they make, the inline graphics of type and the live objects in a symbol
/// included.
struct OperandArt(bool);

impl OperandArt {
    fn enter() -> Self {
        Self(OPERAND_ART.replace(true))
    }
}

impl Drop for OperandArt {
    fn drop(&mut self) {
        OPERAND_ART.set(self.0);
    }
}

/// The effects in compound shape `n`'s own list for the path of its area to take part with, each at
/// its place in the list, by which a deferred live-effect plug-in is listed. The Pathfinder effects
/// are hidden: Trap does nothing on a single path. `None` for a compound shape with a visible
/// Pathfinder effect other than Trap, which can make several shapes of the area.
fn own_effects_of_area(n: &Node) -> Option<Vec<vectorcraft_doc::Effect>> {
    let mut effects = n.appearance.effects.clone();
    if effects.iter().any(|e| e.visible && op_of(&e.id).is_some()) {
        return None;
    }
    for e in effects.iter_mut().filter(|e| is_pathfinder(&e.id)) {
        e.visible = false;
    }
    Some(effects)
}

/// While the art of an operand is made ([`OperandArt`]): compound shape `n` as one path of its area,
/// reshaped by its own geometry effects, with its fills and strokes, its opacity mask and its other
/// attributes, for the effects around it to reshape. [`evaluate_container`] gives the area without
/// paint and a path for each fill and stroke instead, and each of them would be a shape of its own in
/// the operation. A live-effect plug-in in its own effect list that paints its pieces gives a group of
/// them ([`crate::reshape::own_effects_art`]); one on a fill or stroke stays on it. An empty area gives
/// a group without objects, which the effects around it leave empty. Past the budget
/// ([`compound_shape_area`]), its members take part as those of a group do, without the fills and
/// strokes of the compound shape. `None` for a compound shape with a visible Pathfinder effect of its
/// own other than Trap ([`own_effects_of_area`]).
fn compound_shape_operand(doc: Option<&Document>, n: &Node) -> Option<Node> {
    if !OPERAND_ART.get() || !n.is_compound_shape() {
        return None;
    }
    let effects = own_effects_of_area(n)?;
    let hook = |c: &Node| crate::outline_object(doc, c);
    let area = compound_shape_area(doc, n, Some(&hook));
    let mut m = n.clone();
    m.extras_mut().compound_shape = false;
    m.appearance.effects = effects;
    // Neither a path nor the members alone have contents between the fills and strokes.
    m.appearance.contents_index = None;
    let Some(path) = area else {
        crate::note_incomplete_effect();
        m.appearance.items.clear();
        return Some(evaluate_container(doc, &m).unwrap_or_else(|| {
            members_as_drawn(doc, &mut m);
            m
        }));
    };
    if path.is_empty() {
        return Some(Node::group(n.id, vec![]));
    }
    m.kind = NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false };
    if crate::reshape::geometry_effects(&m).is_empty() {
        return Some(m);
    }
    if crate::reshape::paints_pieces(&m.appearance.effects) {
        return crate::reshape::own_effects_art(doc, &m);
    }
    Some(reshaped(&m, &m, doc))
}

/// A result path styled like `src` (its appearance, opacity and blend mode).
fn styled(src: &Node, path: PathData, outline: bool) -> Node {
    let mut appearance = Appearance { items: src.appearance.items.clone(), ..Default::default() };
    if outline {
        // The edges take the paint, opacity, blend mode and overprint of the top fill that paints,
        // or of the top stroke that paints when no fill does.
        let layer = top_painting_fill(&src.appearance).or_else(|| src.appearance.items.iter().rev().find(|i| paints(i)));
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
/// effects ([`crate::try_whole_effects`]). The swatches and patterns that live-effect
/// plug-ins painting their pieces name are looked up in `doc` ([`shape_art`]).
pub fn pathfinder_children(doc: Option<&Document>, group: &Node, hook: Option<OutlineHook>) -> Option<Vec<Arc<Node>>> {
    if !has_pathfinder(group) {
        return None;
    }
    let source: &[Arc<Node>] = group.children()?;
    let as_they_are = || {
        crate::note_incomplete_effect();
        Some(source.to_vec())
    };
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
    // The area of a compound shape is looked up on its own ([`compound_shape_area_in`]).
    let _refused = RefusedScope::enter(doc);
    let effects = (!group.is_compound_shape()).then_some(group.appearance.effects.as_slice());
    if effects.is_some() && refused_before(group, effects, hook.is_some(), &SymbolNodes::default()) {
        return as_they_are();
    }
    let counted = CountedArt::now(&SymbolNodes::default());
    let past_budget = |nodes: &SymbolNodes| {
        if effects.is_some() {
            note_refused(group, effects, hook.is_some(), nodes, counted, false);
        }
        as_they_are()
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
    let mut stack: Vec<Arc<Node>> = if group.is_compound_shape() {
        // The group's own appearance paints the area ([`evaluate_container`]), so the art has none.
        match compound_shape_area(doc, group, hook) {
            Some(area) if area.is_empty() => vec![],
            Some(area) => vec![Arc::new(Node::path(group.id, area, Appearance::default()))],
            None => return as_they_are(),
        }
    } else {
        source.to_vec()
    };
    for e in group.appearance.effects.iter().filter(|e| e.visible) {
        if e.id == crate::trap::TRAP {
            let (mut lv, nodes) = (vec![], SymbolNodes::default());
            for c in &stack {
                leaves(doc, c, hook, &nodes, &mut lv);
            }
            if nodes.spent() || !within_budget(&lv) {
                return past_budget(&nodes);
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
        let nodes = SymbolNodes::default();
        let all: Vec<Vec<Node>> = stack
            .iter()
            .map(|c| {
                let mut lv = vec![];
                leaves(doc, c, hook, &nodes, &mut lv);
                lv
            })
            .collect();
        if nodes.spent() || !within_budget(all.iter().flatten()) {
            return past_budget(&nodes);
        }
        // (style source, shape) per stack entry; keys index `sources`.
        let mut sources: Vec<Node> = vec![];
        let mut shapes: Vec<po::Shape> = vec![];
        // Keys of the group operands whose art has no area left at the precision.
        let mut collapsed: Vec<u64> = vec![];
        for mut lv in all {
            if shape_mode && lv.len() > 1 {
                let parts: Vec<(PathData, FillRule)> = lv.iter().filter_map(geometry).collect();
                let refs: Vec<(&PathData, FillRule)> = parts.iter().map(|(p, r)| (p, *r)).collect();
                let key = sources.len() as u64;
                if let Some(top) = lv.pop() {
                    let united = po::unite_all_with(&refs, options.precision);
                    if united.is_empty() && !parts.is_empty() {
                        collapsed.push(key);
                    }
                    shapes.push(po::Shape::new(united, FillRule::NonZero, key));
                    sources.push(top);
                }
            } else {
                for l in lv {
                    if let Some((p, r)) = geometry(&l) {
                        shapes.push(po::Shape::new(p, r, sources.len() as u64));
                        sources.push(l);
                    }
                }
            }
        }
        // An operand with no area still takes part: Intersect, and Minus Front or Minus Back when
        // it is the shape the others are cut from, then leave nothing.
        let is_collapsed = |s: &po::Shape| collapsed.contains(&s.key);
        let nothing_left = match op {
            PathfinderOp::Intersect => shapes.iter().any(is_collapsed),
            PathfinderOp::MinusFront => shapes.first().is_some_and(is_collapsed),
            PathfinderOp::MinusBack => shapes.last().is_some_and(is_collapsed),
            _ => false,
        };
        if nothing_left {
            return Some(vec![]);
        }
        shapes.retain(|s| !s.path.is_empty() && s.path.subpaths.iter().all(|sp| sp.anchors.iter().all(|a| a.p.x.is_finite() && a.p.y.is_finite())));
        if shapes.is_empty() {
            return Some(vec![]);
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
    Some(stack)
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
fn has_visible_fill(n: &Node) -> bool {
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
/// it hides add nothing. Images and other symbol instances, also those drawn with their own effects
/// ([`crate::reshape::is_drawn_image`], [`vectorcraft_doc::NodeExtras::drawn_instance`]), and guides
/// add nothing. A Repeat
/// counts the Repeats in the art of `doc`'s symbols that its instances show toward its instance
/// budget.
pub fn member_shapes(doc: Option<&Document>, n: &Node) -> Vec<(PathData, FillRule)> {
    fn push(doc: Option<&Document>, n: &Node, out: &mut Vec<(PathData, FillRule)>) {
        if !n.visible || n.extras().drawn_instance || crate::reshape::is_drawn_image(n) {
            return;
        }
        match &n.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => out.extend(crate::reshape::leaf_geometry(n)),
            NodeKind::Group { .. } if n.is_compound_shape() => {
                let hook = |c: &Node| crate::outline_object(doc, c);
                match compound_shape_area(doc, n, Some(&hook)) {
                    Some(area) => out.push((area, FillRule::NonZero)),
                    None => members(doc, n, out),
                }
            }
            NodeKind::Text(t) => {
                let (_, all) = crate::reshape::glyph_outlines(t);
                if !all.elements().is_empty() {
                    out.push((PathData::from_bezpath(&all).transformed(t.xf), FillRule::NonZero));
                }
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } => members(doc, n, out),
            _ if vectorcraft_doc::live::is_live(n) => members(doc, &crate::reshape::outlined_members(doc, n), out),
            _ => {}
        }
    }
    fn members(doc: Option<&Document>, n: &Node, out: &mut Vec<(PathData, FillRule)>) {
        // A clip group whose clipping type's strokes paint around it is outlined as that clip
        // group: the strokes outside the clip add nothing.
        if let Some(inner) = crate::reshape::painted_clip_inner(n) {
            return members(doc, inner, out);
        }
        // A clip group shows its members only inside its clipping path: its outline is that
        // region, not the clipped members' own shapes, which may reach far outside it (#7289).
        if n.clips() {
            let clip = n.children().and_then(|ch| ch.first());
            out.extend(clip.and_then(|c| crate::clip::clip_outline(c)).map(|(bp, rule)| (PathData::from_bezpath(&bp), rule)));
            return;
        }
        let stored = n.clip_paint_bounds();
        for c in n.children().into_iter().flatten().filter(|c| stored.is_none_or(|bounds| !bounds.excludes_node(c))) {
            push(doc, c, out);
        }
    }
    let _refused = RefusedScope::enter_drawing(doc);
    let _paths = crate::reshape::PathShapes::enter();
    let mut out = vec![];
    members(doc, n, &mut out);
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
/// opacity and blend mode as one layer, as one fill would. `None` when it paints nothing.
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
    let (opacity, blend) = (item.opacity(), item.blend());
    match &mut ap.items[0] {
        AppearanceItem::Fill(f) => (f.opacity, f.blend) = (1.0, Default::default()),
        AppearanceItem::Stroke(s) => (s.opacity, s.blend) = (1.0, Default::default()),
    }
    let children = shapes.iter().map(|(p, r)| Arc::new(shape_node(id, p.clone(), *r, ap.clone()))).collect();
    let mut g = Node::group(id, children);
    (g.opacity, g.blend) = (opacity, blend);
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
    // The effects from `first` on measure the raster effects as the Transform effects that ran left
    // them, as in the pass that draws the members.
    let mut ran = n.appearance.effects.clone();
    crate::reshape::reshape_leaves_carrying(&mut m, before, &n.appearance.effects, doc).hide_skipped(&mut ran);
    let place = |e: &&vectorcraft_doc::Effect| n.appearance.effects.iter().position(|x| std::ptr::eq(x, *e));
    let from: Vec<_> = from.iter().filter_map(place).filter_map(|i| ran.get(i)).collect();
    clear_open_marks(&mut m);
    mark_open_parts(&mut m);
    crate::reshape::reshape_leaves_carrying(&mut m, &from, &ran, doc);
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
            // What the live members draw and the other members share one total of placed art.
            let _total = PlacedTotal::enter();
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
        // Its raster effects follow only the Transform effects that ran.
        carry.hide_skipped(&mut m.appearance.effects);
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
    evaluate_container_carrying(doc, n).map(|(art, _)| art)
}

/// [`evaluate_container`], and the Transform effects of `n` left out of the art
/// ([`crate::Carry::hide_skipped`]).
fn evaluate_container_carrying(doc: Option<&Document>, n: &Node) -> Option<(Node, crate::Carry)> {
    if !is_container(n) {
        return None;
    }
    let _refused = RefusedScope::enter_drawing(doc);
    if let Some(t) = crate::reshape::copied_container_raster_at(n) {
        return Some(copied_container(doc, n, t));
    }
    let PreparedContainer { mut m, guides, paint, carry, before_effects } = prepare_container(doc, n)?;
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
    Some((m, carry))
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
        // What the live members draw and the other members share one total of placed art.
        let _total = PlacedTotal::enter();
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
/// and locked as their containers were. The [`crate::Carry`] with the art lists the Transform
/// effects of `n` left out of it ([`crate::Carry::hide_skipped`]).
fn copied_container(doc: Option<&Document>, n: &Node, t: usize) -> (Node, crate::Carry) {
    let (mut m, guides, source) = copied_container_source(doc, n, t);
    let (mut piece, mut left) = evaluate_container_carrying(doc, &source).unwrap_or_else(|| {
        let mut p = source.clone();
        p.appearance.effects = crate::raster::without_geometry(&p.appearance.effects, n.id.0);
        (p, crate::Carry::default())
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
    let (art, effects) = crate::reshape::copied_container_art(doc, n, t, piece, bounds, &mut left);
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
    (m, left)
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
/// draw. The art of a member's linked opacity mask that holds an object with such effects is
/// replaced the same way ([`has_undrawn_mask`]), as the effects of `n` reshape the mask with the
/// member. A clip group's clipping path only takes the geometry effects in it into its geometry
/// ([`crate::clip::with_clip_effects_applied_while`]), and the members of a clipping group or
/// compound path count toward the limit below. A group or layer in a clipping path that has
/// geometry effects of its own is walked twice, once for its members' effects and once for its
/// own, and its members count each time. Symbol instances without geometry effects of their own and
/// the other objects that `own_effects_art` leaves alone stay as they are, and so does a group or
/// layer with a 3D effect with everything in it. Without `doc`, which evaluates only the region that
/// clipping art covers, images and all symbol instances stay too. Calls nested in one another,
/// through the groups and layers it walks and the art it evaluates (symbol art, Pathfinder members and
/// mask art included), stop at [`vectorcraft_doc::depth::MAX_DEPTH`] deep, and together they replace at
/// most [`crate::SYMBOL_ART_MAX_NODES`] members, those in the art of a symbol instance counted apart
/// ([`counting_own_members`]): past either limit, members stay as they are. Once a placement limit
/// ([`vectorcraft_doc::live::reserve_placement_work`]) refuses art, the members left stay as they are
/// too. The art of the images and symbol instances among them keeps to a total of its own
/// ([`DrawnPlaced`]), and one it has no room for keeps its effects and those in its mask. A member that
/// a limit leaves with an effect this applies ([`is_undrawn`]) in an inline graphic makes that graphic
/// incomplete ([`crate::reshape::note_inline_art_left`]). An image or symbol instance that stays by
/// rule, without `doc` or for a mask or the effects of an instance around it ([`DrawnPlaced::stays`],
/// [`drawn_instance`]), does not: its effects run after those of `n`. A limit on the work
/// ([`vectorcraft_doc::live::counts_work`]) also takes the objects that each replacement adds, those in
/// a mask included, and making it did not reserve.
pub(crate) fn members_as_drawn(doc: Option<&Document>, n: &mut Node) {
    draw_members(doc, n, true);
}

/// [`members_as_drawn`] that leaves the opacity masks of the members of `n`, and of those of the plain
/// groups in it, as they are, for a caller that draws the ones that show before any effect around `n`.
pub(crate) fn members_as_drawn_without_masks(doc: Option<&Document>, n: &mut Node) {
    draw_members(doc, n, false);
}

/// [`members_as_drawn`], or with `masks` off [`members_as_drawn_without_masks`].
fn draw_members(doc: Option<&Document>, n: &mut Node, masks: bool) {
    let _refused = RefusedScope::enter_drawing(doc);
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
        #[cfg(test)]
        OBJECTS_WALKED.with(|w| w.set(w.get() + 1));
        let image = matches!(c.kind, NodeKind::Image(_)) && crate::reshape::has_own_effects_art(c);
        let instance = matches!(c.kind, NodeKind::SymbolInstance { .. }) && crate::reshape::has_own_effects_art(c);
        if (image || instance) && (doc.is_none() || DrawnPlaced::stays(c)) {
            continue;
        }
        if instance {
            if let Some(art) = replaced(c, &|| drawn_instance(doc?, c, masks)) {
                *c = Arc::new(art);
            }
            continue;
        }
        if image {
            if let Some(art) = replaced(c, &|| drawn_image(doc, c, masks)) {
                *c = Arc::new(art);
            }
            continue;
        }
        if masks && has_undrawn_mask(c) {
            let masked = replaced(c, &|| {
                let mut masked = (**c).clone();
                draw_mask(doc, &mut masked);
                Some(masked)
            });
            // Refused: the members left stay as they are, this one included.
            let Some(masked) = masked else {
                crate::reshape::note_inline_art_left(|| true);
                return;
            };
            *c = Arc::new(masked);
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
                compound_shape_operand(doc, c).or_else(|| evaluate_container(doc, c))
            } else {
                None
            }
        });
        match art {
            Some(a) => *c = Arc::new(a),
            None if is_container(c) => draw_members(doc, Arc::make_mut(c), masks),
            None => {}
        }
    }
}

/// The art of image `n` with its own geometry effects applied ([`crate::reshape::own_effects_art`]),
/// its linked opacity mask drawn as those of other members are ([`has_undrawn_mask`]). `None`, for an
/// image that stays as it is with its effects and those in its mask, when that art, its mask included,
/// would pass the total of [`DrawnPlaced`]: checked before it is made
/// ([`crate::reshape::image_art_nodes`]) and again after, as the effects of its fills and strokes and
/// those in its mask can make more objects. Art that is made counts toward the total even when it does
/// not fit, so the images after it do not make more. With `masks` off, its mask stays as it is.
fn drawn_image(doc: Option<&Document>, n: &Node, masks: bool) -> Option<Node> {
    let fits = |nodes: u64| {
        let fits = DrawnPlaced::has_image_room(nodes);
        if !fits {
            crate::reshape::note_inline_art_left(|| true);
        }
        fits
    };
    if !fits(crate::reshape::image_art_nodes(n)) {
        return None;
    }
    let mut source = std::borrow::Cow::Borrowed(n);
    if masks && has_undrawn_mask(n) {
        draw_mask(doc, source.to_mut());
    }
    let art = crate::reshape::own_effects_art(doc, &source)?;
    let nodes = art.count_with_masks() as u64;
    let fits = fits(nodes);
    DrawnPlaced::take(nodes);
    fits.then_some(art)
}

/// The art of symbol instance `n` with its own geometry effects applied
/// ([`crate::reshape::own_effects_art`]), its linked opacity mask drawn as those of other members are
/// ([`has_undrawn_mask`]). The art that its symbol places counts toward the total of
/// [`DrawnPlaced`] before it is made, and what the instance's effects make of it after, with the
/// instances nested in the symbol counting their own art. `None`, for an instance that stays as it is
/// with its effects and those in its mask, when `doc` has no such symbol, when the art would pass
/// that total, which then takes no more art, and when an effect around the art could not reach every
/// object in it ([`crate::reshape::holds_placed_mask`]). The same goes for an instance inside the art
/// of its own symbol ([`SHOWN`]), and for one inside the art of another symbol whose art would pass the
/// limit of an export on such art ([`crate::bake::nested_reaches`]). A limit on the work
/// ([`vectorcraft_doc::live::counts_work`]) stands in for both: it takes the symbol's art before that is
/// made and each copy as it is made, so copies that the effects ask for and do not make do not count.
/// With `masks` off, the instance's mask stays as it is.
fn drawn_instance(doc: &Document, n: &Node, masks: bool) -> Option<Node> {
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
    if !fits(nodes, false) {
        return None;
    }
    // The symbol's art goes in a group for the instance.
    let source_nodes = || doc.symbols.iter().find(|s| s.name == *symbol).map_or(0, |s| s.art.count_with_masks().saturating_add(1));
    if work && !vectorcraft_doc::live::reserve_placement_work(source_nodes) {
        return None;
    }
    let images = DRAWN_IMAGES.get();
    let mut source = std::borrow::Cow::Borrowed(n);
    if masks && has_undrawn_mask(n) {
        draw_mask(Some(doc), source.to_mut());
    }
    let art = crate::reshape::own_effects_art(Some(doc), &source);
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

/// [`members_as_drawn`] of `art`, the art that symbol instance `n` places, before the effects of
/// `n`'s active fill and stroke are added to it ([`crate::reshape::add_instance_row_effects`]). When
/// those give images a shape to paint, an image with a fill or stroke that has none of its own
/// stays as it is: its drawn art would leave that fill or stroke out.
pub(crate) fn instance_members_as_drawn(doc: Option<&Document>, n: &Node, art: &mut Node) {
    let (made, outer) = DrawnPlaced::state();
    DRAWN_PLACED.set((made, outer || crate::reshape::instance_shapes_images(n)));
    in_symbol_of(n, || members_as_drawn(doc, art));
    DRAWN_PLACED.set((DrawnPlaced::state().0, outer));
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

/// Does the art of the linked opacity mask of `n`, or of a mask inside it, hold a live object or an
/// object with geometry or Pathfinder effects of its own? `false` when `n` itself keeps its own
/// geometry effects past the effects around it (3D art), so that its mask keeps its effects as `n`
/// does. The callers ask only about the images and symbol instances with effects of their own that
/// take them first ([`DrawnPlaced::stays`]).
fn has_undrawn_mask(n: &Node) -> bool {
    let Some(mask) = n.extras().mask.as_deref().filter(|m| m.linked) else { return false };
    let keeps = crate::has_solid(n)
        || crate::has_revolve(n)
        || (!is_container(n)
            && !crate::reshape::has_own_effects_art(n)
            && (!crate::reshape::geometry_effects(n).is_empty() || crate::reshape::has_item_geometry(n)));
    if keeps {
        return false;
    }
    let mut any = false;
    vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |c| {
        any |= if vectorcraft_doc::live::is_live(c) {
            true
        } else if is_container(c) {
            has_pathfinder(c) || !crate::reshape::geometry_effects(c).is_empty()
        } else {
            crate::reshape::has_own_effects_art(c)
        };
    });
    any
}

/// Replace the art of the linked opacity mask of `n` by the art it draws, type and live objects
/// outlined and evaluated, with the own effects of its objects applied ([`members_as_drawn`]). An
/// enabled mask draws a hidden root too ([`vectorcraft_doc::OpacityMask::drawn_art`]), which stays
/// hidden with its effects applied.
fn draw_mask(doc: Option<&Document>, n: &mut Node) {
    let Some(mask) = n.extras_if_any().and_then(|x| x.mask.as_mut()) else { return };
    let source = if mask.disabled { mask.art.clone() } else { mask.drawn_art() };
    let art = crate::reshape::outlined_mask_art(doc, &source, None);
    let mut holder = Node::group(art.id, vec![Arc::new(art)]);
    members_as_drawn(doc, &mut holder);
    if let Some([drawn]) = holder.children().map(Vec::as_slice) {
        let mut drawn = drawn.clone();
        if !mask.art.visible {
            Arc::make_mut(&mut drawn).visible = false;
        }
        mask.art = drawn;
    }
}

/// Is `n`, a member of a group or layer, one that [`members_as_drawn`] replaces, or does it hold one?
fn is_undrawn(n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    if has_undrawn_mask(n) {
        return true;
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

    /// How many objects the art of images and symbol instances has that those calls made, and whether
    /// images whose fills and strokes wait for the effects of a symbol instance stay as they are
    /// ([`instance_members_as_drawn`]).
    static DRAWN_PLACED: std::cell::Cell<(u64, bool)> = const { std::cell::Cell::new((0, false)) };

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
            return None;
        }
        if !DrawnPlaced::counting() {
            DrawnPlaced::start();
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

    /// Do the members that are left stay as they are now, because the calls running have visited all
    /// they may or a placement limit has refused art?
    fn cut_short() -> bool {
        let (frames, members) = DRAWN.get();
        frames > 0 && members >= crate::SYMBOL_ART_MAX_NODES || !vectorcraft_doc::live::reserve_placement_work(|| 0)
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

/// The total of the art that the [`members_as_drawn`] calls running, or those in one [`PlacedTotal`],
/// make of images and symbol instances ([`DRAWN_PLACED`]).
struct DrawnPlaced;

impl DrawnPlaced {
    fn state() -> (u64, bool) {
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
        has_placed_mask(n) || Self::state().1 && matches!(n.kind, NodeKind::Image(_)) && crate::reshape::has_shapeless_row(n)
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
    }
}

/// Run `f` as if the [`members_as_drawn`] call running had visited all the members it may.
#[cfg(test)]
pub(crate) fn with_members_spent<T>(f: impl FnOnce() -> T) -> T {
    with_members_left(0, f)
}

/// Run `f` as if the [`members_as_drawn`] call running may visit `left` more members.
#[cfg(test)]
fn with_members_left<T>(left: u64, f: impl FnOnce() -> T) -> T {
    let before = DRAWN.replace((1, crate::SYMBOL_ART_MAX_NODES - left));
    let out = f();
    DRAWN.set(before);
    out
}

/// Run `f` inside a [`members_as_drawn`] call that has room for `left` more objects in the art of
/// images and symbol instances.
#[cfg(test)]
pub(crate) fn with_placed_room<T>(left: u64, f: impl FnOnce() -> T) -> T {
    let before = (DRAWN.replace((1, 0)), DRAWN_PLACED.replace((crate::SYMBOL_ART_MAX_NODES - left, false)));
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
