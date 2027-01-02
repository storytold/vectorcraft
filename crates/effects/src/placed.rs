//! The art of placed documents evaluated in the coordinates of their files, in which the art of
//! their symbols is stored: its strokes, effects, pattern tiles and unlinked opacity masks take the
//! placement's scale with the rest of the art, as when the file's art is drawn under the placement.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::placed_document::{FileArt, start_brush_spaces};
use vectorcraft_doc::swatches::{node_paints, override_paints, walk_with_masks};
use vectorcraft_doc::{
    Appearance, ChangedMasks, Document, Effect, Node, NodeId, NodeKind, PatternDef, PlacedDocument, Scaling, SymbolBoxes, symbol_overrides,
};

use crate::OutlineHook;
use crate::reshape::{SymbolNodes, instance_as_art};

/// The largest absolute row sum of the placement's linear part bounds effect reach along both
/// document axes. For axis-aligned scales, reflections and quarter turns, it equals the larger axis scale.
pub fn effect_reach(xf: Affine) -> f64 {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    (a.abs() + c.abs()).max(b.abs() + d.abs())
}

/// The largest singular value of the placement's linear part scales effect distances.
fn effect_scale(xf: Affine) -> f64 {
    vectorcraft_doc::image_quad::max_stretch(xf)
}

/// Places the geometry, strokes, pattern tiles and opacity masks of `n` by `xf` and scales its effect
/// distances by `effect_scale` so the bounds cover the effects along both document axes. The symbol
/// instances in `n` scale the strokes in their symbols' art too ([`Node::scale_art_strokes`]), and the
/// cut corners of live shapes stretch as the placement does ([`Scaling::stretch_corners`]).
pub fn place_from_file(n: &mut Node, xf: Affine, effect_scale: f64) {
    use vectorcraft_doc::pattern::place_art;

    let scaling = Scaling { strokes: true, symbol_art_strokes: true, patterns: true, stretch_corners: true, ..Default::default() };
    if effect_scale == 0.0 || !effect_scale.is_finite() || !(1.0 / effect_scale).is_finite() {
        place_art(n, xf, scaling);
        return;
    }
    let with_effects = Scaling { effects: Some(crate::scale_effect), ..scaling };
    if vectorcraft_doc::node::keeps_gradient_fit(xf) {
        place_art(n, xf, with_effects);
    } else {
        place_art(n, Affine::scale(effect_scale), with_effects);
        place_art(n, xf * Affine::scale(1.0 / effect_scale), scaling);
    }
}

/// What scales with art whose effects stay live where it is placed: its strokes, those in the art of its
/// symbols, its pattern tiles, the cut corners of its live shapes, and the distances of its effects.
fn placed_live() -> Scaling {
    Scaling {
        strokes: true,
        symbol_art_strokes: true,
        patterns: true,
        stretch_corners: true,
        effects: Some(scale_for_placement),
        ..Default::default()
    }
}

/// Places `n`, art of the document, by `xf` with everything it draws: its strokes, pattern tiles and
/// opacity masks, and its effects as those in the art of a placed document follow the placement
/// ([`follow_effects`]). The distances of the effects that do not follow it take its mean scale.
pub(crate) fn place_drawn(n: &mut Node, xf: Affine) {
    vectorcraft_doc::pattern::place_art(n, xf, placed_live());
    let turn = xf.with_translation(Vec2::ZERO);
    if turn != Affine::IDENTITY {
        follow_placement(n, turn, Later::NONE);
    }
}

/// The art of a placed document that live evaluation reshapes ([`crate::reshape`],
/// [`crate::evaluate_container`]), placed: its members' own geometry effects applied
/// ([`crate::group::members_as_drawn`]) before its symbol instances become the art they draw,
/// including in opacity masks, all at the file's size. The effects of objects around an instance
/// leave its art as the canvas draws it. `outline` supplies art, `nodes`
/// bounds expansion and `shown` names the enclosing symbols. An instance `outline` leaves alone
/// gives [`instance_as_art`]. The caller expands the remaining live art. `None` for
/// art that placing alone draws right: without symbol instances, and without effects or at the
/// file's size. In art that another placed document shows, the geometry effects first take the
/// correction that [`live_art`] gives them for the Transform effects around the placed document.
/// Raster effects stay live and only take the scale of the placement, and symbol instances with
/// geometry effects of their own or around them in the file take no correction in their art.
pub(crate) fn file_art(doc: &Document, file: &FileArt<'_>, outline: OutlineHook, nodes: &SymbolNodes, shown: &[String]) -> Option<Node> {
    let resized = resized(file);
    let around = Later::around(file);
    let art = file.source();
    let corrected = around != Later::NONE && follows_around(art);
    if !(holds_instance(art) || resized && holds_sized_effect(art) || corrected) {
        return None;
    }
    // The file's art is evaluated in the file's coordinates, so its symbols keep their own origin.
    let _origin = crate::live::Mounted::enter(Vec2::ZERO);
    // The instances in it that nothing in the file reshapes become art below, for the effects around it.
    let _instances = crate::reshape::ReshapedInstances::leave();
    let host = file.resources(doc);
    let symbols = host.symbol_boxes();
    let drawn = |n: &Node| outline(n).or_else(|| drawn_instance(&symbols, n));
    // The file's art can itself be an object that evaluation replaces.
    let mut art = Node::group(NodeId(0), vec![Arc::new(file.art())]);
    if around != Later::NONE {
        // The art of these symbols counts as that of the others does.
        if nodes.left() > 0 {
            let live = LiveInstances { leave_reshaped: true, ..LiveInstances::new(&host, placed_symbols(&host, file, true)) };
            live.nodes.restart_with(nodes.left());
            live.outline_in(&mut art, &mut shown.to_vec(), 0, false);
            nodes.restart_with(live.nodes.left());
        }
        // The art is placed after its geometry effects are applied here, so they take the
        // correction in the file's coordinates.
        follow_placement(&mut art, Affine::IDENTITY, around.placed_in(file.xf));
    }
    crate::group::counted_in(nodes, || crate::group::members_as_drawn(Some(&host), &mut art));
    crate::group::limiting_dropped_work(|| {
        members_as_art(&host, &mut art, &drawn, nodes, shown, (0, None));
        masks_as_art(&host, &mut art, &drawn, nodes, &mut MaskOwner::any(), (0, None));
    });
    file.show_unsliced(&mut art);
    start_brush_spaces(&mut art);
    place_from_file(&mut art, file.xf, effect_scale(file.xf));
    art.children_mut()?.pop().map(Arc::unwrap_or_clone)
}

/// The art of a placed document that live evaluation gives as it is, its effects live. They follow
/// the placement: raster effects as they follow a Transform effect, Transform and Twist effects with
/// the art ([`follow_effects`]), and the distances of the other effects by its mean scale. Plain
/// paths whose effects cannot follow the placement are evaluated in the file's coordinates. Symbol
/// instances stay live, except those that placing alone would draw differently
/// ([`symbols_to_place`]): with a document, they become their art where [`LiveInstances`] can
/// replace them. In art that another placed document shows, the effects also follow the Transform
/// effects around the placed document, as those of the objects beside it do ([`Later::around`]).
/// `None` for art that placing alone draws right.
pub(crate) fn live_art(doc: Option<&Document>, file: &FileArt<'_>) -> Option<Node> {
    let around = Later::around(file);
    let resized = resized(file) || around != Later::NONE;
    let shown = file.source();
    let sized = resized && holds_sized_effect(shown) || around != Later::NONE && follows_around(shown);
    let placed = doc.filter(|_| resized || file.xf != Affine::IDENTITY).map(|doc| (doc, placed_symbols(doc, file, resized)));
    let placed = placed.filter(|(_, symbols)| !symbols.is_empty());
    if !sized && placed.is_none() {
        return None;
    }
    let art = file.art();
    let mut art = if let Some((doc, symbols)) = placed {
        // The file's art can itself be an instance.
        let mut root = Node::group(NodeId(0), vec![Arc::new(art)]);
        let host = file.resources(doc);
        let [sx, _, _, sy, _, _] = file.xf.as_coeffs();
        let live = LiveInstances { grid_sources: resized && sx > 0.0 && sy > 0.0 && keeps_axes(file.xf), ..LiveInstances::new(&host, symbols) };
        live.outline_in(&mut root, &mut vec![], 0, false);
        root.children_mut()?.pop().map(Arc::unwrap_or_clone)?
    } else {
        art
    };
    file.show_unsliced(&mut art);
    let linear = file.xf.with_translation(Vec2::ZERO);
    if resized
        && around == Later::NONE
        && let Some(materialized) = drawn_before_placement(&art, doc.unwrap_or(&file.read.doc), linear)
    {
        art = materialized;
    }
    // Only values that Random no longer takes shares of can follow a turn ([`Turn::placed`]).
    if !keeps_axes(linear) && !swaps_axes(linear) {
        let mut settled = [Arc::new(art)];
        vectorcraft_doc::random_transform::settle_before_new_ids(&mut settled, &mut 0, &|_| true);
        let [turned] = settled;
        art = Arc::unwrap_or_clone(turned);
    }
    start_brush_spaces(&mut art);
    vectorcraft_doc::pattern::place_art(&mut art, file.xf, placed_live());
    if resized {
        follow_placement(&mut art, linear, around);
    }
    Some(art)
}

/// The art of placed document `p`, which `n` shows in `doc`, with its effects live and as large as the canvas
/// draws them under the placement ([`live_art`]). The effects of `n` are left out. Empty when the file isn't read.
/// The copies of the plain grids in the art come off `copies`; `None` when they are more than it has left.
pub fn placed_art_as_drawn(doc: &Document, n: &Node, p: &PlacedDocument, copies: &Cell<usize>) -> Option<Vec<Node>> {
    let refused = Cell::new(false);
    let take = |count: usize| {
        let taken = take_copies(copies, count);
        refused.set(refused.get() || !taken);
        taken
    };
    let art = p.art_placed_by(n, Some(doc), &|file| live_art(Some(doc), file), &take);
    (!refused.get()).then_some(art)
}

/// Takes `count` copies off `left`, and returns whether it had that many. A grid asks for 0 before it is laid out,
/// which an empty `left` refuses.
fn take_copies(left: &Cell<usize>, count: usize) -> bool {
    let rest = left.get().checked_sub(count).filter(|_| left.get() > 0);
    left.set(rest.unwrap_or(0));
    rest.is_some()
}

/// Places `n`, art read from a file, by `xf` as objects that a document keeps, with their effects as the
/// canvas draws those of a placed document ([`live_art`]). `place` moves the art and scales the distances
/// of its effects by the function it gets. `doc` has the resources that the art uses. `within` is the
/// placed document that shows the art, when the effects around it or its own reshape the art: the effects
/// in the art then follow those too ([`vectorcraft_doc::NodeExtras::placed_around`]), and `doc` holds that
/// document. Returns whether paths became the art of their effects, whose pieces share ids.
pub fn place_as_objects(
    n: &mut Node,
    doc: &Document,
    xf: Affine,
    within: Option<&Node>,
    place: impl FnOnce(&mut Node, fn(&mut Effect, f64)),
) -> bool {
    let linear = xf.with_translation(Vec2::ZERO);
    let around = within.map_or(Later::NONE, |shown| match &shown.kind {
        NodeKind::PlacedDocument(p) => Later::on_art(saved_around(doc, shown), p, xf),
        _ => Later::NONE,
    });
    let follows =
        if around == Later::NONE { linear != Affine::IDENTITY && holds_placeable_effect(n) } else { holds_placeable_effect(n) || holds_placed(n) };
    if !follows {
        place(n, crate::scale_effect);
        return false;
    }
    let drawn = if around == Later::NONE { drawn_before_placement(n, doc, linear) } else { None };
    let evaluated = drawn.is_some();
    if let Some(art) = drawn {
        *n = art;
    }
    place(n, scale_for_placement);
    follow_placement(n, linear, around);
    plain_transforms(n);
    evaluated
}

/// [`materialize_path_effects`] for a placement that turns `n` or scales it unevenly.
fn drawn_before_placement(n: &Node, doc: &Document, linear: Affine) -> Option<Node> {
    let even = same_linear(linear, Affine::scale(effect_scale(linear)));
    if even || !linear.inverse().is_finite() { None } else { materialize_path_effects(n, doc, linear) }
}

/// Evaluate a simple path's own geometry before placement when moving its effect parameters
/// cannot reproduce what the file draws. Use the ordinary path evaluator for bounds, paint and
/// work accounting. Live sources and clipping paths keep their own evaluation order. The evaluated
/// paths of `n` hold at most `left` objects and anchors together. The path that would pass that and
/// those after it keep their effects live, and an export warns of them ([`crate::ART_LEFT_OUT`]).
pub(crate) fn materialize_within(n: &Node, doc: &Document, linear: Affine, left: &Cell<u64>) -> Option<Node> {
    if !n.visible || n.opacity <= 0.0 || n.projection().is_some() || n.extras().mask.is_some() {
        return None;
    }
    if matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. }) {
        let mut visible = n.appearance.effects.iter().filter(|e| e.visible);
        let effect = visible.next()?;
        if visible.next().is_some()
            || n.appearance.items.iter().any(|i| {
                !i.effects().is_empty()
                    || !matches!(i.paint(), Paint::Solid { .. } | Paint::None)
                    || matches!(i, vectorcraft_doc::AppearanceItem::Stroke(stroke) if stroke.brush.is_some())
            })
        {
            return None;
        }
        if effect.id == TRANSFORM {
            // Each copy takes the map once more than the one before it, so one step stands for them all.
            let step = |e: &Effect| crate::distort::transform_map(Rect::ZERO, &crate::merged_params(&e.id, &e.params), n.id.0).0;
            let mut followed = effect.clone();
            follow_transform_effect(&mut followed, linear, linear);
            if same_linear(linear * step(effect) * linear.inverse(), step(&followed)) {
                return None;
            }
        } else if !matches!(effect.id.as_str(), "distort.freeDistort" | "distort.tweak") && !effect.id.starts_with("warp.") {
            return None;
        }
        if left.get() == 0 {
            crate::bake::count_left_out_art();
            return None;
        }
        let mut art = crate::try_whole_effects(|| crate::reshape::own_effects_art(Some(doc), n)).ok()??;
        let size = crate::group::objects_and_anchors(&art);
        if size > left.get() {
            left.set(0);
            crate::bake::count_left_out_art();
            return None;
        }
        left.set(left.get() - size);
        art.stand_in_for(n);
        // The evaluated art has none of the geometry effects, hidden ones included.
        art.appearance.effects.extend(n.appearance.effects.iter().filter(|e| !e.visible && crate::is_geometry(&e.id)).cloned());
        return Some(art);
    }
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || n.appearance.effects.iter().any(|e| e.visible) {
        return None;
    }
    let children = n.children()?;
    let clip = n.clipping_path_index();
    let mut changed = None;
    for (i, c) in children.iter().enumerate().filter(|(i, _)| Some(*i) != clip) {
        if let Some(art) = materialize_within(c, doc, linear, left) {
            changed.get_or_insert_with(|| children.clone())[i] = Arc::new(art);
        }
    }
    let mut out = n.clone();
    *out.children_mut()? = changed?;
    Some(out)
}

/// [`materialize_within`] for the art of a whole file: its evaluated paths hold at most
/// [`vectorcraft_doc::live::MAX_GENERATED`] objects and anchors together.
pub(crate) fn materialize_path_effects(n: &Node, doc: &Document, linear: Affine) -> Option<Node> {
    materialize_within(n, doc, linear, &Cell::new(vectorcraft_doc::live::max_generated() as u64))
}

/// [`symbols_to_place`] for the art of `file`, by the names the symbols have in that art. Art that
/// `doc` shows in place of the file's ([`FileArt::made`]) names the symbols of `doc`.
fn placed_symbols(doc: &Document, file: &FileArt<'_>, resized: bool) -> HashSet<String> {
    if let Some(art) = file.made() {
        return symbols_to_place(doc, art, resized, file).into_iter().map(str::to_owned).collect();
    }
    let prefix = file.resource_prefix();
    let symbols = symbols_to_place(&file.read.doc, &file.read.art, resized, file);
    symbols.into_iter().map(|name| format!("{prefix}{name}")).collect()
}

/// Whether the art of a placed document has anything that takes the correction for the Transform
/// effects around it: effects, or a placed document, whose file can hold them.
fn follows_around(art: &Node) -> bool {
    holds_sized_effect(art) || holds_placed(art)
}

/// The symbols of `doc` that `art` shows, in the art of other symbols too, whose art depends on
/// more of the placement of `file` than its instances carry: their art or that of symbols within them
/// has pattern paints, unlinked opacity masks, or, when `resized`, effects that have distances or
/// placed documents, whose files can hold such effects, or, when the placement stretches the art,
/// live shapes with cut corners, which an instance cuts again, or, when
/// [`FileArt::changes_slices`], they have 9-slice guides. So do the symbols with an instance that
/// puts a pattern paint of its own on their art.
fn symbols_to_place<'d>(doc: &'d Document, art: &'d Node, resized: bool, file: &FileArt<'_>) -> HashSet<&'d str> {
    fn shown<'d>(n: &'d Node, out: &mut Vec<&'d str>, found: &mut HashSet<&'d str>) {
        walk_with_masks(n, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                out.push(symbol);
                if override_paints(n).any(|p| matches!(p, Paint::Pattern { .. })) {
                    found.insert(symbol);
                }
            }
        });
    }
    let mut left = vec![];
    let mut found = HashSet::new();
    shown(art, &mut left, &mut found);
    if left.is_empty() {
        return HashSet::new();
    }
    let sliced = if file.changes_slices() { doc.symbols_with_slices() } else { HashSet::new() };
    let stretched = !crate::reshape::is_similarity(file.xf);
    let symbols: HashMap<&str, &Node> = doc.symbols.iter().map(|s| (s.name.as_str(), &*s.art)).collect();
    let mut shows: HashMap<&str, Vec<&str>> = HashMap::new();
    while let Some(name) = left.pop() {
        let Some(art) = symbols.get(name).filter(|_| !shows.contains_key(name)) else { continue };
        let mut depends = sliced.contains(name) || resized && follows_around(art);
        walk_with_masks(art, &mut |n| {
            depends |= has_fixed_art(n) || stretched && n.live_shape().is_some_and(vectorcraft_doc::LiveShape::cuts_corners);
        });
        if depends {
            found.insert(name);
        }
        let mut inside = vec![];
        shown(art, &mut inside, &mut found);
        left.extend(&inside);
        shows.insert(name, inside);
    }
    // A symbol that shows one of them depends on the placement too.
    loop {
        let before = found.len();
        for (name, inside) in &shows {
            if inside.iter().any(|s| found.contains(s)) {
                found.insert(*name);
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Checks whether a node has paint or a mask that inline placement leaves in place.
fn has_fixed_art(n: &Node) -> bool {
    n.extras().mask.as_ref().is_some_and(|m| !m.linked && !m.disabled)
        || node_paints(n).chain(override_paints(n)).any(|p| matches!(p, Paint::Pattern { .. }))
}

/// Checks whether the art and the definitions it shows draw the same when translated by inline placement.
pub fn inline_art_moves(d: &Document, art: &Node) -> bool {
    // Vector Halftone uses the document origin and De-Interlace uses the document's raster lines.
    let reads_position = |e: &Effect| e.visible && matches!(e.id.as_str(), crate::addons::halftone::HALFTONE | "video.deinterlace");
    let has_fixed_effect = |look: &Appearance| look_holds(look, reads_position);
    let mut left = vec![art];
    let mut nodes = HashSet::new();
    let mut symbols = HashSet::new();
    while let Some(n) = left.pop() {
        if !nodes.insert(std::ptr::from_ref(n)) {
            continue;
        }
        if has_fixed_art(n)
            || has_fixed_effect(&n.appearance)
            || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(has_fixed_effect))
        {
            return false;
        }
        if let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled) {
            left.push(&mask.art);
        }
        left.extend(n.children().into_iter().flatten().map(AsRef::as_ref));
        let instance = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => Some(symbol.as_str()),
            _ => None,
        };
        for name in instance.into_iter().chain(crate::inline_symbols(n)).filter(|name| symbols.insert(*name)) {
            if let Some(s) = d.symbols.iter().find(|s| s.name == name) {
                left.push(&s.art);
            }
        }
    }
    true
}

/// Gives the instances of `symbols` as the art of `doc`'s symbols, up to `nodes`.
struct LiveInstances<'a> {
    doc: &'a Document,
    symbols: HashSet<String>,
    nodes: SymbolNodes,
    /// The objects that `nodes` counted before it refused some art.
    given: Cell<u64>,
    /// Whether instances with geometry effects stay, and those in a group or layer with some: the
    /// effects are applied next, and they leave the instances' art as the canvas draws it.
    leave_reshaped: bool,
    /// Whether directly repeated symbols of a placed Grid may be outlined in the file's frame.
    grid_sources: bool,
    /// Objects made for Grid candidates whose outlines were discarded. They have their own allowance.
    discarded_grid_nodes: Cell<u64>,
    /// The art is a placed tile of a pattern: its instances are cut before the tile is placed.
    tile: Option<Tile>,
    /// The transform that the patterns and unlinked masks of the art given in a tile move by
    /// ([`vectorcraft_doc::placed_document::place_materialized_art`]).
    frame: Cell<Affine>,
    /// Instances whose art did not fit in a tile, as [`moved_to_origin`] gives them, with what
    /// `nodes` had left. Every tile holds the same ones, and the next does not measure them again.
    refused: RefCell<Vec<(Node, u64)>>,
}

/// The most instances that [`LiveInstances::refused`] keeps.
const MAX_REFUSED: usize = 64;

/// Symbol instance `n` without its position and id, and without the mask and paint that its symbol's
/// art does not take: the same for its copies in every tile.
fn moved_to_origin(n: &Node) -> Node {
    let mut n = n.clone();
    n.id = NodeId(0);
    if let NodeKind::SymbolInstance { xf, .. } = &mut n.kind {
        *xf = xf.with_translation(Vec2::ZERO);
    }
    if symbol_overrides::stain(&n).is_none() {
        n.appearance = Appearance::default().into();
    }
    if let Some(e) = n.extras_if_any() {
        e.mask = None;
    }
    n
}

impl<'a> LiveInstances<'a> {
    /// For the instances of `symbols` in art that isn't a pattern's tile.
    fn new(doc: &'a Document, symbols: HashSet<String>) -> Self {
        Self {
            doc,
            symbols,
            nodes: SymbolNodes::default(),
            given: Cell::new(0),
            leave_reshaped: false,
            grid_sources: false,
            discarded_grid_nodes: Cell::new(0),
            tile: None,
            frame: Cell::new(Affine::IDENTITY),
            refused: RefCell::default(),
        }
    }

    /// The art of instance `n`, once `nodes` counts it: `None` when it refuses the art, and from then
    /// on. Its 9-slice cells are clipped only for a writer that clips ([`crate::bake::clips_slices`]).
    /// Every tile of a pattern holds the same instances, so there the most objects that the art can have
    /// must fit, and art past that is not placed.
    fn art_of(&self, n: &Node) -> Option<Node> {
        // Counting `u64::MAX` refuses the art.
        let refuse = || self.nodes.charge_count(u64::MAX);
        let left = self.nodes.left();
        let in_tile = self.tile.is_some().then(|| moved_to_origin(n));
        if let Some(n) = &in_tile
            && self.refused.borrow().iter().any(|(refused, had)| left <= *had && refused == n)
        {
            refuse();
            return None;
        }
        // The group around the art counts too.
        let fits = |most: u64| most < self.nodes.left() || refuse();
        let fits = self.tile.is_some().then_some(&fits as &dyn Fn(u64) -> bool);
        let placement = vectorcraft_doc::live::PlacementCharges::now();
        let clip_slices = crate::bake::clips_slices();
        let art = crate::live::outline_placed(Some(self.doc), n, clip_slices, fits).filter(|art| self.nodes.charge_with_masks(art));
        let Some(art) = art else {
            // Art that `nodes` refuses once it is placed is dropped, so it takes no placement work.
            placement.take_back_unrefused();
            let mut refused = self.refused.borrow_mut();
            if let Some(n) = in_tile.filter(|_| self.nodes.spent() && refused.len() < MAX_REFUSED) {
                refused.push((n, left));
            }
            return None;
        };
        self.given.set(crate::SYMBOL_ART_MAX_NODES - self.nodes.left());
        Some(art)
    }

    /// Replaces the instances in `n`, its opacity masks included, by their art with their look and
    /// live effects. Live objects keep their instances except direct symbols in a Grid source this
    /// placement expands. Clip groups keep the instances that clip, and an
    /// instance in perspective or with paint or effects on fills and strokes of its own stays too.
    /// The art keeps the instance's attributes and its shape mode in a compound shape. `shown`
    /// names the enclosing symbols.
    fn outline_in(&self, n: &mut Node, shown: &mut Vec<String>, depth: usize, grid_source: bool) {
        if depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH || !holds_instance(n) {
            return;
        }
        let stays = self.leave_reshaped && reshaped(n);
        // The art within an instance is in the pattern's space until the instance is placed again.
        let tile = self.tile.filter(|_| shown.is_empty());
        let outlined = |n: &Node| match tile {
            Some(tile) => {
                let mut n = n.clone();
                n.transform(tile.inverse, false);
                self.art_of(&n)
            }
            None => self.art_of(n),
        };
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && !stays
            && self.symbols.contains(symbol)
            && shown.len() < vectorcraft_doc::depth::MAX_DEPTH
            && !shown.contains(symbol)
            && self.nodes.left() > 0
            && n.projection().is_none()
            && !n.appearance.items.iter().any(|i| !i.effects().is_empty() || !i.is_fill() && crate::paints(i))
            && let Some(mut art) = outlined(n)
        {
            shown.push(symbol.clone());
            self.outline_in(&mut art, shown, depth + 1, false);
            shown.pop();
            if let Some(tile) = tile {
                // Patterns and unlinked masks stay in the symbol's coordinates, and move by the frame
                // from there, as those of other instances do.
                art.transform(tile.xf, Scaling { stretch_corners: true, ..Default::default() });
                vectorcraft_doc::placed_document::place_materialized_art(&mut art, self.frame.get());
            }
            art = crate::reshape::dressed(art, n);
            art.extras_mut().instance_art = true;
            art.appearance.effects = symbol_overrides::art_effects(n);
            art.stand_in_for(n);
            if grid_source {
                // The grid arranges the square that stands for the instance, even when its art
                // reaches farther than that square or the nine-slice guides cut it.
                art.extras_mut().laid_out_as = Some(Arc::new(Node::clone(n)));
            }
            *n = art;
        } else if self.grid_sources
            && !stays
            && self.nodes.left() > 0
            && self.discarded_grid_nodes.get() < crate::SYMBOL_ART_MAX_NODES
            && !n.appearance.effects.iter().any(|e| e.visible)
            && let NodeKind::Repeat(r) = &mut n.kind
            && matches!(r.kind, vectorcraft_doc::RepeatKind::Grid { flip_rows: false, flip_cols: false, .. })
        {
            let before = self.nodes.left();
            let given = self.given.get();
            let placement = vectorcraft_doc::live::PlacementCharges::now();
            let mut outlined = r.clone();
            for c in &mut outlined.source {
                if matches!(&c.kind, NodeKind::SymbolInstance { xf, .. } if keeps_axes(*xf)) {
                    self.outline_in(Arc::make_mut(c), shown, depth + 1, true);
                }
            }
            // The art keeps the layout square, but its paths can cost more than an instance.
            // Keep the live source if that would change the placements retained by the Grid.
            if !self.nodes.spent()
                && vectorcraft_doc::live::fits_placement_work(0)
                && [None, Some(self.doc)].into_iter().all(|doc| r.instances(doc) == outlined.instances(doc))
            {
                r.source = outlined.source;
            } else {
                let discarded = before.saturating_sub(self.nodes.left()).max(1);
                self.discarded_grid_nodes.set(self.discarded_grid_nodes.get().saturating_add(discarded));
                self.nodes.restart_with(before);
                self.given.set(given);
                placement.take_back();
            }
        } else if !vectorcraft_doc::live::is_live(n) && !stays {
            let clip = n.clipping_path_index();
            for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
                if Some(i) != clip && holds_instance(c) {
                    self.outline_in(Arc::make_mut(c), shown, depth + 1, false);
                }
            }
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| holds_instance(&m.art)) {
            self.outline_in(Arc::make_mut(&mut mask.art), shown, depth + 1, false);
        }
    }
}

/// Where the tiles of a pattern are placed.
#[derive(Clone, Copy)]
struct Tile {
    xf: Affine,
    inverse: Affine,
}

/// Cuts the symbol instances in a pattern's tiles that are written or reshaped as objects
/// ([`PatternDef::instances_in`]) at the size they have in the pattern, as the canvas draws them.
/// The 9-slice guides of their symbols would otherwise cut the scale of the pattern too, and live shapes
/// in their art would cut their corners again under a pattern that is stretched.
pub struct TileSlices<'d>(Option<LiveInstances<'d>>);

impl<'d> TileSlices<'d> {
    /// For the tiles of pattern `def` of `doc` placed by `xf`.
    pub fn new(doc: &'d Document, def: &PatternDef, xf: Affine) -> Self {
        let inverse = xf.inverse();
        let placed_alike = vectorcraft_doc::keeps_slices(xf) || !inverse.as_coeffs().iter().all(|c| c.is_finite());
        if placed_alike || !def.art.iter().any(|a| holds_instance(a)) {
            return Self(None);
        }
        let mut symbols = doc.symbols_with_slices();
        if !crate::reshape::is_similarity(xf) {
            symbols.extend(doc.symbols_with_cut_corners());
        }
        let symbols: HashSet<String> = symbols.into_iter().map(str::to_owned).collect();
        let tile = Some(Tile { xf, inverse });
        Self((!symbols.is_empty()).then(|| LiveInstances { tile, ..LiveInstances::new(doc, symbols) }))
    }

    /// Placed tile art `n` with the instances that 9-slice guides cut, or whose corners the pattern
    /// stretches, given as their art. The patterns and unlinked masks of that art move by `frame` as the
    /// writer moves those of the art of other instances
    /// ([`vectorcraft_doc::placed_document::place_materialized_art`]): the transform that
    /// placed the tile ([`PatternDef::instance_xf`]) where its patterns moved with it. The
    /// instances that [`LiveInstances`] leaves alone and the inline symbols of type stay as they
    /// are. So does an instance whose art would take the art given past
    /// [`SYMBOL_ART_MAX_NODES`](crate::SYMBOL_ART_MAX_NODES) objects, with those after it. `None` when
    /// all of them do.
    pub fn cut(&self, n: &Node, frame: Affine) -> Option<Node> {
        let live = self.0.as_ref()?;
        live.given.set(0);
        live.frame.set(frame);
        if !holds_instance(n) {
            return None;
        }
        live.nodes.restart_with(crate::SYMBOL_ART_MAX_NODES);
        let mut n = n.clone();
        live.outline_in(&mut n, &mut vec![], 0, false);
        (self.objects() > 0).then_some(n)
    }

    /// The objects of the symbol art that the last [`Self::cut`] gave, without art it dropped for
    /// passing the limit.
    pub fn objects(&self) -> u64 {
        self.0.as_ref().map_or(0, |live| live.given.get())
    }
}

/// Whether `n` is a compound shape or has geometry effects of its own.
fn reshaped(n: &Node) -> bool {
    crate::group::has_pathfinder(n) || !crate::reshape::geometry_effects(n).is_empty()
}

/// Scales the distances of the effects that [`follow_placement`] leaves alone.
fn scale_for_placement(e: &mut Effect, s: f64) {
    if e.id != TRANSFORM {
        crate::reshape::scale_unfollowed(e, s);
    }
}

const TRANSFORM: &str = "distort.transform";

/// How close, relative to their largest coefficient, two linear maps are taken as the same.
const SAME: f64 = 1e-9;

/// What the Transform effects that apply after an effect do to it: the linear part of their maps in
/// the file, and once they follow the placement.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Later {
    file: Affine,
    placed: Affine,
    /// The linear part of the maps that the effects have in the document. `placed` differs from it when
    /// the placed document they are around was turned or scaled on its own ([`Self::on_art`]).
    made: Affine,
    /// Whether raster effects are left as they are: the art is placed once its geometry effects are
    /// applied, and its raster effects then take the scale of the placement ([`file_art`]).
    geometry_only: bool,
}

impl Later {
    pub(crate) const NONE: Self = Self::new(Affine::IDENTITY, Affine::IDENTITY);

    const fn new(file: Affine, placed: Affine) -> Self {
        Self { file, placed, made: placed, geometry_only: false }
    }

    /// What the Transform effects around the placed document of `file` do to its art when another
    /// placed document shows it ([`Self::stored`]), in the coordinates of `file`.
    fn around(file: &FileArt<'_>) -> Self {
        Self::on_art(file.around, file.placed, file.xf)
    }

    /// What `around`, the [`vectorcraft_doc::NodeExtras::placed_around`] of placed document `p`, does to
    /// its art, in the coordinates of the file, whose art `xf` places.
    fn on_art(around: Option<[Affine; 3]>, p: &PlacedDocument, xf: Affine) -> Self {
        let Some([map, placed, made]) = around else { return Self::NONE };
        let to_document = p.xf.inverse();
        let around = Self { made, ..Self::new(seen_from(map, to_document * xf), seen_from(placed, to_document)) };
        if around.file.is_finite() && around.placed.is_finite() { around } else { Self::NONE }
    }

    /// These effects, those around placed document `p` and its own in the art that another placed
    /// document shows, for [`vectorcraft_doc::NodeExtras::placed_around`]. `a` is the linear part
    /// of that document's placement, which `p` has taken already. `own` is what `p` has there in its
    /// file: the art then follows both, that one first.
    fn stored(self, p: &PlacedDocument, a: Affine, own: Option<[Affine; 3]>) -> Option<Box<[Affine; 3]>> {
        if self == Self::NONE {
            return own.map(Box::new);
        }
        let [mut file, placed] = [seen_from(self.file, a.inverse() * p.xf), seen_from(self.placed, p.xf)];
        if let Some([own_file, own_placed, _]) = own
            && own_placed.inverse().is_finite()
        {
            file = file * own_placed.inverse() * own_file;
        }
        let around = [file, placed, self.made];
        around.iter().all(|map| map.is_finite()).then(|| Box::new(around))
    }

    /// These effects, whose `file` is in the coordinates of a file that `xf` places, for art that
    /// `xf` places after the geometry effects before them are applied.
    fn placed_in(self, xf: Affine) -> Self {
        let placed = seen_from(self.placed, xf);
        let placed = if placed.is_finite() { Self { placed, ..self } } else { Self::NONE };
        Self { geometry_only: true, ..placed }
    }

    /// These effects after those of `inner`.
    fn after(self, inner: Self) -> Self {
        Self { file: self.file * inner.file, placed: self.placed * inner.placed, made: self.made * inner.made, ..self }
    }

    /// The linear map an effect before them takes to draw, once they have transformed it, as `a`
    /// places what it drew in the file. `a` itself where they follow the placement exactly.
    fn placement(self, a: Affine) -> Affine {
        let det = self.placed.determinant();
        if !(det.is_finite() && det.abs() > 1e-12) {
            return a;
        }
        let c = self.placed.inverse() * a * self.file;
        if same_linear(c, a) { a } else { c }
    }
}

/// Linear map `m` in the coordinates that the linear part of `from` takes to those of `m`.
fn seen_from(m: Affine, from: Affine) -> Affine {
    let from = from.with_translation(Vec2::ZERO);
    from.inverse() * m * from
}

/// Makes the raster, Transform and Twist effects of `effects` follow `a`, the linear part of the
/// placement. `outer` is what the Transform effects of the objects around them do to them. `seed`
/// names the object whose Random shares the Transform effects in `effects` take. The raster effects
/// stored on a Transform effect ([`crate::raster::pin_transforms`]) follow as if they were listed
/// before it.
pub(crate) fn follow_effects(effects: &mut [Effect], a: Affine, outer: Later, seed: u64) {
    crate::raster::follow_stored(effects, |list| {
        follow_effects(list, a, outer, seed);
        true
    });
    // `None` once a Transform effect with copies holds the effects before it back.
    let mut after = Some(Later::NONE);
    for e in effects.iter_mut().rev() {
        let later = outer.after(after.unwrap_or(Later::NONE));
        let c = later.placement(a);
        if e.id == TRANSFORM {
            let file = crate::raster::transform_step(e, Some(seed));
            follow_transform_effect(e, a, c);
            let step = file.zip(crate::raster::transform_step(e, Some(seed))).map(|(file, placed)| Later::new(file, placed));
            after = after.zip(step).map(|(after, step)| after.after(step));
        } else if e.id == "distort.twist" {
            if a.determinant() < 0.0 {
                let angle = crate::util::num(&crate::merged_params(&e.id, &e.params), "angle", 10.0);
                set_params(e, [("angle", 0.0 - angle)]);
            }
        } else if c.is_finite() && !outer.geometry_only {
            crate::raster::follow_transform(e, c, later.placed);
        }
    }
}

/// Sets the finite numbers of `values` in the parameters of `e`.
fn set_params<const N: usize>(e: &mut Effect, values: [(&str, f64); N]) {
    if !e.params.is_object() {
        e.params = serde_json::json!({});
    }
    for (key, value) in values.into_iter().filter(|(_, v)| v.is_finite()) {
        e.params[key] = serde_json::json!(value);
    }
}

/// Makes Transform effect `e` follow `a`, the linear part of the placement: it scales, turns and
/// reflects the placed art as it did the art of the file ([`Turn::placed`]), about the point that
/// its reference point is placed at ([`crate::distort::REFERENCE_MAP`] where the bounds of the
/// placed art do not have that point), and its move takes `moves`. A random move that turns, and one
/// longer than the effect takes once placed, keep the file's values and take `moves` as their
/// [`crate::distort::MOVE_MAP`]. A move that the file's own map takes past the largest reach
/// follows as the file draws it, except one that Random took ([`crate::distort::is_random`]), whose
/// limit then applies once placed.
fn follow_transform_effect(e: &mut Effect, a: Affine, moves: Affine) {
    let p = crate::merged_params(&e.id, &e.params);
    let num = |key, default| crate::util::num(&p, key, default);
    let flag = |key| crate::util::flag(&p, key, false);
    let random = flag("random");
    let mut offset = crate::distort::move_values(&p);
    let mut map = moves;
    // Art placed in a file that is itself placed can have a map already.
    if let Some(inner) = crate::distort::move_map(&p) {
        let drawn = crate::distort::mapped_move(inner, offset);
        if crate::distort::is_random(&p) || drawn.to_point() == inner * offset.to_point() {
            map = moves * inner;
        } else {
            // The file draws the move at the largest reach: the placement takes that move.
            let long = crate::distort::MAX_REACH / crate::distort::MAX_MOVE;
            offset = drawn / long;
            map = moves * Affine::scale(long);
        }
    }
    let to = map * offset.to_point();
    let fits = to.x.abs().max(to.y.abs()) <= crate::distort::MAX_MOVE;
    let [xx, xy, yx, yy, _, _] = map.as_coeffs();
    if fits && (!random || xy == 0.0 && yx == 0.0) {
        set_params(e, [("moveH", to.x), ("moveV", to.y)]);
        if let Some(p) = e.params.as_object_mut() {
            p.remove(crate::distort::MOVE_MAP);
        }
    } else if map.is_finite() {
        // Random takes its shares of the file's values, and the limit on moves is on those too.
        set_params(e, [("moveH", offset.x), ("moveV", offset.y)]);
        e.params[crate::distort::MOVE_MAP] = serde_json::json!([xx, xy, yx, yy]);
    }
    if random && swaps_axes(a) {
        let swapped = !flag(crate::distort::SCALE_SHARES_SWAPPED);
        set_params(e, []);
        e.params[crate::distort::SCALE_SHARES_SWAPPED] = serde_json::json!(swapped);
    }
    let limit = crate::distort::MAX_SCALE;
    let turn = Turn {
        rotate: num("rotate", 0.0),
        scale: [num("scaleH", 100.0).clamp(-limit, limit), num("scaleV", 100.0).clamp(-limit, limit)],
        reflect: [flag("reflectX"), flag("reflectY")],
    };
    let placed = turn.placed(a, random);
    if placed != turn {
        set_params(e, [("rotate", placed.rotate), ("scaleH", placed.scale[0]), ("scaleV", placed.scale[1])]);
        e.params["reflectX"] = serde_json::json!(placed.reflect[0]);
        e.params["reflectY"] = serde_json::json!(placed.reflect[1]);
    }
    // The bounds of the art keep their corners under reflections and quarter turns only. Under any
    // other placement the effect finds its point on the bounds that the art has in its file. A move
    // alone is the same about every point, but Random can take a part of a full turn.
    let whole = crate::distort::reference_map(&p).map_or(a, |inner| a * inner);
    if keeps_axes(whole) || swaps_axes(whole) {
        let at = crate::distort::reference(&p);
        let (x, y) = ((at % 3) as f64 - 1.0, (at / 3) as f64 - 1.0);
        let [xx, yx, xy, yy, _, _] = whole.as_coeffs();
        // Each axis goes by the sign of the one coefficient that scales it, however much more the
        // placement stretches the other axis. The other coefficients are rounding or a slight skew.
        let to = if keeps_axes(whole) { [xx * x, yy * y] } else { [xy * y, yx * x] };
        let step = |v: f64| if v == 0.0 { 1 } else { usize::from(v > 0.0) * 2 };
        let placed = step(to[1]) * 3 + step(to[0]);
        if placed != at {
            e.params["reference"] = serde_json::json!(placed);
        }
        if let Some(p) = e.params.as_object_mut() {
            p.remove(crate::distort::REFERENCE_MAP);
        }
    } else if whole.is_finite() && turn != Turn::NONE {
        let [xx, xy, yx, yy, _, _] = whole.as_coeffs();
        set_params(e, []);
        e.params[crate::distort::REFERENCE_MAP] = serde_json::json!([xx, xy, yx, yy]);
    }
}

/// The turn of a Transform effect in degrees counterclockwise, after its scales in percent and its
/// reflections, each across and down.
#[derive(Clone, Copy, PartialEq)]
struct Turn {
    rotate: f64,
    scale: [f64; 2],
    reflect: [bool; 2],
}

impl Turn {
    const NONE: Self = Self { rotate: 0.0, scale: [100.0, 100.0], reflect: [false, false] };

    fn linear(self) -> Affine {
        let [x, y] = self.signed();
        Affine::rotate(-self.rotate.to_radians()) * Affine::scale_non_uniform(x, y)
    }

    /// The scale factors, negative where the art flips.
    fn signed(self) -> [f64; 2] {
        let factor = |i: usize| self.scale[i] / 100.0 * if self.reflect[i] { -1.0 } else { 1.0 };
        [factor(0), factor(1)]
    }

    /// The turn that does to art placed by `a` what this one does to the art of the file. A placement
    /// that stretches one axis more than the other, or is turned by other than quarter turns, can
    /// need a skew, which a Transform effect does not have: the turn then follows only the
    /// reflection and quarter turn of `a`. So does that of an effect with `random` on, which
    /// applies a share of each value.
    fn placed(self, a: Affine, random: bool) -> Self {
        let mut t = self;
        if a.determinant() < 0.0 {
            t.rotate = 0.0 - t.rotate;
        }
        if swaps_axes(a) {
            t.scale.swap(0, 1);
            t.reflect.swap(0, 1);
        }
        let want = a * self.linear() * a.inverse();
        if random || !want.is_finite() || same_linear(want, t.linear()) {
            return t;
        }
        let [ux, uy, vx, vy, _, _] = want.as_coeffs();
        let (u, v) = (Vec2::new(ux, uy), Vec2::new(vx, vy));
        if u.dot(v).abs() > SAME * (u.hypot2() + v.hypot2()) {
            return t;
        }
        // The longer axis gives the turn: the other may have no length.
        let [x, y] = t.signed();
        let axis = if u.hypot2() >= v.hypot2() { u * x.signum() } else { Vec2::new(v.y, -v.x) * y.signum() };
        let exact = Self {
            rotate: -axis.y.atan2(axis.x).to_degrees(),
            scale: [(u.hypot() * 100.0).copysign(t.scale[0]), (v.hypot() * 100.0).copysign(t.scale[1])],
            reflect: t.reflect,
        };
        let fits = exact.scale.iter().all(|s| s.abs() <= crate::distort::MAX_SCALE);
        if fits && same_linear(want, exact.linear()) { exact } else { t }
    }
}

/// The largest absolute coefficient of the linear part of `a`.
fn largest(a: Affine) -> f64 {
    a.as_coeffs().iter().take(4).fold(0.0, |most: f64, v| most.max(v.abs()))
}

/// Whether the linear parts of `a` and `b` differ by rounding only.
fn same_linear(a: Affine, b: Affine) -> bool {
    let near = SAME * largest(a).max(largest(b));
    a.as_coeffs().iter().zip(b.as_coeffs()).take(4).all(|(x, y)| (x - y).abs() <= near)
}

/// Whether `a` keeps horizontal lines horizontal and vertical lines vertical.
fn keeps_axes(a: Affine) -> bool {
    let [_, b, c, _, _, _] = a.as_coeffs();
    b.abs().max(c.abs()) <= SAME * largest(a)
}

/// Whether `a` makes horizontal lines vertical and vertical lines horizontal.
fn swaps_axes(a: Affine) -> bool {
    let [a0, _, _, d, _, _] = a.as_coeffs();
    a0.abs().max(d.abs()) <= SAME * largest(a)
}

/// Makes the raster, Transform and Twist effects in `n`, its opacity masks included, follow `a`, the
/// linear part of the placement ([`follow_effects`]). `up` is what the Transform effects of the
/// objects around `n` do to its effects. The art of a placed document in `n` is evaluated later, so
/// the document keeps what the Transform effects do to it.
pub(crate) fn follow_placement(n: &mut Node, a: Affine, up: Later) {
    if !(holds_placeable_effect(n) || up != Later::NONE && holds_placed(n)) {
        return;
    }
    let seed = n.id.0;
    // The appearance is shared until it changes.
    let has_effects = !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty());
    let below = if has_effects { follow_look(&mut n.appearance, a, up, seed) } else { up };
    if let NodeKind::PlacedDocument(p) = &n.kind {
        let around = below.stored(p, a, n.extras().placed_around.as_deref().copied());
        n.extras_mut().placed_around = around;
    }
    // The type path of type is drawn with its own effects before those of the type.
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(path) = t.type_path_paint.as_deref_mut()
    {
        follow_look(path, a, below, seed);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        follow_placement(Arc::make_mut(&mut mask.art), a, Later::NONE);
    }
    for c in n.children_mut().into_iter().flatten() {
        follow_placement(Arc::make_mut(c), a, below);
    }
}

/// Drops [`vectorcraft_doc::NodeExtras::placed_around`] from the placed documents in `doc` that no longer
/// have the Transform effects around them that it was made for: their art is then drawn as that of any
/// other placed document. `before` is `doc` before the edit: only what the edit changed is searched for
/// them.
pub fn drop_stale_around(before: &Document, doc: &mut Document) {
    use std::slice::from_ref;
    let mut around = vec![];
    let was_symbols = before.symbols.iter().map(|s| from_ref(&s.art)).chain(std::iter::repeat(&[][..]));
    let was_designs = before.graph_designs.iter().map(|g| from_ref(&g.art)).chain(std::iter::repeat(&[][..]));
    let was_patterns = before.patterns.iter().map(|p| p.art.as_slice()).chain(std::iter::repeat(&[][..]));
    let found = change_holds_stale(&before.layers, &doc.layers, &mut around)
        || doc.symbols.iter().zip(was_symbols).any(|(s, was)| change_holds_stale(was, from_ref(&s.art), &mut around))
        || doc.graph_designs.iter().zip(was_designs).any(|(g, was)| change_holds_stale(was, from_ref(&g.art), &mut around))
        || doc.patterns.iter().zip(was_patterns).any(|(p, was)| change_holds_stale(was, &p.art, &mut around));
    if !found {
        return;
    }
    let definitions = doc.symbols.iter_mut().map(|s| &mut s.art).chain(doc.graph_designs.iter_mut().map(|g| &mut g.art));
    for root in doc.layers.iter_mut().chain(definitions).chain(doc.patterns.iter_mut().flat_map(|p| &mut p.art)) {
        drop_stale(root, &mut around);
    }
}

/// The linear part of what the Transform effects of `n` do to its art.
fn own_step(n: &Node) -> Affine {
    crate::raster::contents_step(&n.appearance.effects, n.id.0).unwrap_or(Affine::IDENTITY)
}

/// The first of `steps` that starts some in a row that make the map `made`.
fn first_making(steps: &[Affine], made: Affine) -> Option<usize> {
    let makes = |first: &usize| {
        let mut map = Affine::IDENTITY;
        steps.iter().skip(*first).any(|step| {
            map *= *step;
            same_linear(map, made)
        })
    };
    (0..steps.len()).find(makes)
}

/// Whether placed document `n` keeps what Transform effects around it did to its art, and those are gone
/// or changed. `steps` has the [`own_step`] of the objects around `n`, outermost first, and its own: some
/// of them in a row make the map that was kept, also with other Transform effects around those.
fn is_stale(n: &Node, steps: &[Affine]) -> bool {
    let around = n.extras().placed_around.as_deref().filter(|_| matches!(n.kind, NodeKind::PlacedDocument(_)));
    around.is_some_and(|&[_, _, made]| first_making(steps, made).is_none())
}

/// The [`vectorcraft_doc::NodeExtras::placed_around`] of placed document `shown` of `doc` for the objects
/// that its art becomes. The last map is that of all the Transform effects from the first one it was kept
/// for to those of `shown`: other ones added between them are around the objects too.
fn saved_around(doc: &Document, shown: &Node) -> Option<[Affine; 3]> {
    let [file, placed, made] = shown.extras().placed_around.as_deref().copied()?;
    let mut steps: Vec<Affine> = doc.stored_ancestors(shown.id).into_iter().map(own_step).collect();
    steps.push(own_step(shown));
    let all = first_making(&steps, made).map_or(made, |first| steps.iter().skip(first).fold(Affine::IDENTITY, |map, step| map * *step));
    Some([file, placed, all])
}

/// Whether an object in `n`, itself and opacity masks included, [`is_stale`]. `steps` has those of the
/// objects around `n`.
fn holds_stale(n: &Node, steps: &mut Vec<Affine>) -> bool {
    steps.push(own_step(n));
    let found = is_stale(n, steps)
        || n.extras().mask.as_deref().is_some_and(|m| holds_stale(&m.art, &mut vec![]))
        || n.children().into_iter().flatten().any(|c| holds_stale(c, steps));
    steps.pop();
    found
}

/// [`holds_stale`] for the objects of `after` that differ from `before`, the same list before an edit.
fn change_holds_stale(before: &[Arc<Node>], after: &[Arc<Node>], steps: &mut Vec<Affine>) -> bool {
    use std::slice::from_ref;
    vectorcraft_doc::changed_nodes(before, after).any(|(_, n, was)| {
        let step = own_step(n);
        let Some(was) = was.filter(|was| own_step(was) == step) else { return holds_stale(n, steps) };
        steps.push(step);
        let mask_was = was.extras().mask.as_deref().map_or(&[][..], |m| from_ref(&m.art));
        let found = is_stale(n, steps)
            || n.extras().mask.as_deref().is_some_and(|m| change_holds_stale(mask_was, from_ref(&m.art), &mut vec![]))
            || n.children().is_some_and(|now| change_holds_stale(was.children().map_or(&[][..], Vec::as_slice), now, steps));
        steps.pop();
        found
    })
}

/// Drops what [`holds_stale`] finds in `n`. Only the objects around it are copied.
fn drop_stale(n: &mut Arc<Node>, steps: &mut Vec<Affine>) {
    if !holds_stale(n, steps) {
        return;
    }
    let n = Arc::make_mut(n);
    steps.push(own_step(n));
    if is_stale(n, steps) {
        n.extras_mut().placed_around = None;
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        drop_stale(&mut mask.art, &mut vec![]);
    }
    for c in n.children_mut().into_iter().flatten() {
        drop_stale(c, steps);
    }
    steps.pop();
}

/// Makes the effects of `look` and of its fills and strokes follow `a` ([`follow_effects`]), and
/// gives what its Transform effects and `up` do to the effects of what is inside the object, which
/// `seed` names.
fn follow_look(look: &mut Appearance, a: Affine, up: Later, seed: u64) -> Later {
    let step = |fx: &[Effect]| crate::raster::contents_step(fx, seed).unwrap_or(Affine::IDENTITY);
    let file = step(&look.effects);
    follow_effects(&mut look.effects, a, up, seed);
    let below = up.after(Later::new(file, step(&look.effects)));
    for item in &mut look.items {
        follow_effects(item.effects_mut(), a, below, seed);
    }
    below
}

/// Makes the effects in `n`, the art of a symbol of a file, follow the placement `xf` of the file's art as
/// those of its objects do ([`place_as_objects`]). The instances of the symbol place the geometry of `n`, but
/// its effects draw in the coordinates of the file. An effect that cannot follow a turn or an uneven scale
/// stays live, its distances in the mean scale. A Transform effect with Random on, and one whose move gets too
/// long, keep how the placement maps them until [`plain_transforms`], so that Random still takes its shares of
/// the values in the file. Placed documents in `n` do not store the effects around them.
/// `masks` is for all the symbols placed by `xf`: the objects that share an opacity mask go on sharing it.
pub fn place_symbol_effects(n: &mut Node, xf: Affine, masks: &mut ChangedMasks) {
    let linear = xf.with_translation(Vec2::ZERO);
    if linear != Affine::IDENTITY && holds_effect(n, |_| true) {
        follow_in_symbol(n, linear, Later::NONE, masks);
    }
}

/// [`place_symbol_effects`] for `n` and the objects in it. `up` is what the Transform effects of the objects
/// around `n` do to its effects.
fn follow_in_symbol(n: &mut Node, a: Affine, up: Later, masks: &mut ChangedMasks) {
    let seed = n.id.0;
    let mut below = up;
    if look_holds(&n.appearance, |_| true) {
        below = place_look(&mut n.appearance, a, up, seed);
    }
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(path) = t.type_path_paint.as_deref_mut()
    {
        place_look(path, a, below, seed);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        let art = masks.changed(&mask.art, |art, masks| {
            if !holds_effect(art, |_| true) {
                return None;
            }
            let mut art = Node::clone(art);
            follow_in_symbol(&mut art, a, Later::NONE, masks);
            Some(Arc::new(art))
        });
        if let Some(art) = art {
            mask.art = art;
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        follow_in_symbol(Arc::make_mut(c), a, below, masks);
    }
}

/// Makes the effects of `look` and of its fills and strokes follow `a` ([`follow_look`]), with the distances
/// of the others in its mean scale.
fn place_look(look: &mut Appearance, a: Affine, up: Later, seed: u64) -> Later {
    if let Some(s) = Scaling::factor(a) {
        look.scale_effects(s, scale_for_placement);
    }
    follow_look(look, a, up, seed)
}

/// An appearance with effects in the art of a symbol.
pub struct SymbolLook<'a> {
    look: &'a Appearance,
    /// The id of its object.
    seed: u64,
    /// The place in the list of the closest one around it, whose Transform effects apply after its own.
    around: Option<usize>,
}

/// The appearances with effects in `n`, the art of a symbol, its opacity masks included.
pub fn symbol_looks(n: &Node) -> Vec<SymbolLook<'_>> {
    let mut looks = vec![];
    add_symbol_looks(n, None, &mut looks);
    looks
}

/// Adds the [`symbol_looks`] of `n`, in an object whose look is at `around`, to `looks`.
fn add_symbol_looks<'a>(n: &'a Node, mut around: Option<usize>, looks: &mut Vec<SymbolLook<'a>>) {
    let seed = n.id.0;
    let own: &'a Appearance = &n.appearance;
    let path = if let NodeKind::Text(t) = &n.kind { t.type_path_paint.as_deref() } else { None };
    if look_holds(own, |_| true) {
        looks.push(SymbolLook { look: own, seed, around });
        around = Some(looks.len() - 1);
    }
    if let Some(look) = path.filter(|look| look_holds(look, |_| true)) {
        looks.push(SymbolLook { look, seed, around });
    }
    if let Some(mask) = &n.extras().mask {
        add_symbol_looks(&mask.art, None, looks);
    }
    for c in n.children().into_iter().flatten() {
        add_symbol_looks(c, around, looks);
    }
}

/// The effects of `looks`, those in the art of a symbol, once [`place_symbol_effects`] with `xf` places them;
/// `None` when that changes none of them. A Transform effect keeps the map of its move here
/// ([`crate::distort::MOVE_MAP`]), so placements that turn a random move differently give different effects.
pub fn placed_symbol_effects(looks: &[SymbolLook<'_>], xf: Affine) -> Option<Vec<Effect>> {
    let linear = xf.with_translation(Vec2::ZERO);
    if linear == Affine::IDENTITY {
        return None;
    }
    let (mut below, mut effects, mut changed) = (Vec::<Later>::with_capacity(looks.len()), vec![], false);
    for SymbolLook { look, seed, around } in looks {
        let up = around.and_then(|i| below.get(i).copied()).unwrap_or(Later::NONE);
        let mut placed = Appearance::clone(look);
        below.push(place_look(&mut placed, linear, up, *seed));
        let own = |look: &Appearance| -> Vec<Effect> { look.effects.iter().chain(look.items.iter().flat_map(|i| i.effects())).cloned().collect() };
        let to = own(&placed);
        changed |= own(look).iter().zip(&to).any(|(from, to)| !crate::distort::same_params(from, to));
        effects.extend(to);
    }
    changed.then_some(effects)
}

/// [`plain_transform`] for the effects of `look` and of its fills and strokes.
fn plain_look(look: &mut Appearance) {
    look.effects.iter_mut().for_each(plain_transform);
    look.items.iter_mut().flat_map(|item| item.effects_mut()).for_each(plain_transform);
}

/// Gives the Transform effects in `n`, art of a placed document that joins a document, their moves
/// and scales in the parameters that the effect's dialog shows ([`plain_transform`]), in its opacity
/// masks too. An effect in turned or skewed art keeps its [`crate::distort::REFERENCE_MAP`], since the
/// bounds of the art do not have its reference point. Returns whether `n` has such an effect.
pub fn plain_transforms(n: &mut Node) -> bool {
    if !holds_placed_transform(n) {
        return false;
    }
    if look_holds(&n.appearance, is_placed_transform) {
        plain_look(&mut n.appearance);
    }
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(path) = t.type_path_paint.as_deref_mut()
    {
        plain_look(path);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        plain_transforms(Arc::make_mut(&mut mask.art));
    }
    for c in n.children_mut().into_iter().flatten() {
        plain_transforms(Arc::make_mut(c));
    }
    true
}

/// Puts the [`crate::distort::MOVE_MAP`] of Transform effect `e` into its move and drops
/// [`crate::distort::SCALE_SHARES_SWAPPED`]. A move over the longest one the effect takes becomes
/// that long in its own direction. With Random on, the move and scales then take shares of the
/// values they show.
fn plain_transform(e: &mut Effect) {
    if !is_placed_transform(e) {
        return;
    }
    if let Some(map) = crate::distort::move_map(&e.params) {
        let most = crate::distort::MAX_MOVE;
        let to = crate::distort::mapped_move(map, crate::distort::move_values(&e.params));
        let fit = most / to.x.abs().max(to.y.abs()).max(most);
        set_params(e, [("moveH", (to.x * fit).clamp(-most, most)), ("moveV", (to.y * fit).clamp(-most, most))]);
    }
    if let Some(p) = e.params.as_object_mut() {
        p.remove(crate::distort::MOVE_MAP);
        p.remove(crate::distort::SCALE_SHARES_SWAPPED);
    }
}

/// Whether `e` is a Transform effect with parameters that [`follow_transform_effect`] adds.
fn is_placed_transform(e: &Effect) -> bool {
    e.id == TRANSFORM && [crate::distort::MOVE_MAP, crate::distort::SCALE_SHARES_SWAPPED].iter().any(|key| e.params.get(*key).is_some())
}

/// Whether an effect of `look`, on the object or on a fill or stroke, is one that `is` finds.
fn look_holds(look: &Appearance, is: impl Fn(&Effect) -> bool) -> bool {
    look.effects.iter().chain(look.items.iter().flat_map(|item| item.effects())).any(is)
}

/// Whether `n`, its opacity masks included, holds an effect that [`plain_transform`] changes.
fn holds_placed_transform(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| {
        found |= look_holds(&n.appearance, is_placed_transform)
            || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(|path| look_holds(path, is_placed_transform)));
    });
    found
}

/// Whether the placement does more than move the file's art.
fn resized(file: &FileArt<'_>) -> bool {
    file.xf.with_translation(Vec2::ZERO) != Affine::IDENTITY
}

/// Applies the geometry effects of the objects in the opacity masks of `n` before replacing their
/// symbol instances by the art they draw, in the coordinates of the symbols' stored art, so that
/// placing `n` places what the masks show. Takes the objects that symbol and live art and geometry
/// effects make, opacity masks included, from `left`: those that an effect takes away again count
/// too. The symbol art limit applies to the mask of each object on its own. Copies past either limit
/// are refused before they are made, and replacements stop at the first mask that needs them, or that
/// has a live object that makes more objects than live evaluation takes.
/// → `false` then: that mask and those after it stay as they are.
/// Objects at 0% opacity, and their masks, stay as they are and take nothing from `left` where they
/// draw nothing: outside a knockout group. `parent_knockout` is whether `n` is in one. An object at 0%
/// opacity in a knockout group keeps its own mask as it is, but not the masks in it. The masks of
/// paths without paint and effects, and of clipping paths without paint, stay as they are too, and so
/// do the masks of the objects that `shown` turns down. It gets the object's place in `n`, as the
/// index of a member at each level: copies in a repeat share their ids. The 3D effects in Render
/// Settings › Rendered on the members of the groups that effects reshape give their image inside
/// [`crate::drawing_three_d_members`], and their shaded faces outside it.
pub fn draw_mask_art(doc: &Document, n: &mut Node, left: &mut u64, parent_knockout: bool, shown: &dyn Fn(&[usize]) -> bool) -> bool {
    draw_masks(doc, n, left, parent_knockout, shown, None)
}

/// [`draw_mask_art`] where the 3D effects in Render Settings › Rendered in a mask give their image, as
/// on the canvas ([`crate::drawing_three_d_members`]). They give their shaded faces where the effects around
/// the masked object need them ([`Around`]): those of `after`, applied to `n` later, and those of `n` and of
/// the objects in it around the masked one. `n` stands for a placed document, a live object or a symbol
/// instance.
pub fn draw_rendered_mask_art(
    doc: &Document,
    n: &mut Node,
    left: &mut u64,
    parent_knockout: bool,
    after: &[Effect],
    shown: &dyn Fn(&[usize]) -> bool,
) -> bool {
    draw_masks(doc, n, left, parent_knockout, shown, Some(Around { paths: reshapes_masks(after), ..Default::default() }))
}

/// What the effects around an object ask of the rendered 3D effects in its opacity mask.
#[derive(Clone, Copy, Default)]
struct Around {
    /// A group or layer around the object has geometry effects, a Transform included. They reshape the 3D art
    /// of its members, and that in their linked masks is then the shaded faces
    /// ([`crate::group::with_three_d_members_drawn`]).
    reshaped: bool,
    /// The members around the object keep their 3D effects past those effects, and so do those in its mask
    /// ([`crate::group::reshapes_three_d_members`]).
    kept: bool,
    /// An effect other than Transform reshapes the art around the object. It leaves a mask with an image as
    /// it is.
    paths: bool,
    /// The members of a group or layer around the object draw their shaded faces for its effects
    /// ([`crate::rendered::reshapes_paths_only`]).
    paths_only: bool,
}

impl Around {
    /// What is around the members of `n`, an object that this is around. The effects of `n` itself leave its
    /// own mask as it is. With `root`, `n` stands for a live object or symbol instance, whose Transform
    /// effects move the images of its members.
    fn inside(self, n: &Node, root: bool) -> Self {
        let effects = &n.appearance.effects;
        let reshapes = crate::group::reshapes_three_d_members(n);
        let has_effects = || crate::group::has_pathfinder(n) || !crate::reshape::geometry_effects(n).is_empty();
        let reshaped = self.reshaped || !root && has_effects();
        let kept = self.kept || reshaped && !reshapes;
        Self {
            reshaped,
            kept,
            paths: self.paths || reshapes_masks(effects),
            paths_only: !kept && (self.paths_only || reshapes && crate::rendered::reshapes_paths_only(effects)),
        }
    }

    /// What is around the members of the art given in place of an object that this is around, a live one or,
    /// with `placed`, an image or symbol instance. The effects around it do not draw the 3D art in it, and
    /// leave the masks in a placed one as they are.
    fn inside_apart(self, placed: bool) -> Self {
        Self { reshaped: false, paths: self.paths && !placed, ..self }
    }

    /// Do the rendered 3D effects in the mask of `n` give their shaded faces? An unlinked mask stays as it is
    /// under the effects around `n`. With `placed`, `n` is the art of an object that [`is_placed`].
    fn faces(self, doc: &Document, n: &Node, placed: bool) -> bool {
        if placed || is_placed(n) {
            return self.paths_only && n.extras().mask.as_ref().is_some_and(|m| m.linked);
        }
        // An object whose 3D effect makes no art keeps its mask as it is.
        let reshaped = || self.reshaped && !self.kept && !crate::group::stays(n) && crate::group::draws_as_member(doc, n);
        crate::group::drawn_mask_follows(n) && (self.paths || reshaped())
    }
}

/// Is `n` an image or a symbol instance without a 3D effect of its own? Its linked mask is not reshaped with
/// the paths around it.
fn is_placed(n: &Node) -> bool {
    match n.kind {
        NodeKind::Image(_) => true,
        NodeKind::SymbolInstance { .. } => !(crate::has_solid(n) || crate::has_revolve(n)),
        _ => false,
    }
}

/// Does a visible effect of `effects` reshape the paths in an opacity mask and leave a mask with an
/// image as it is?
fn reshapes_masks(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && e.id != "distort.transform" && (crate::is_geometry(&e.id) || crate::is_pathfinder(&e.id)))
}

/// [`draw_mask_art`] with the [`MaskOwner::around`] of `n`.
fn draw_masks(doc: &Document, n: &mut Node, left: &mut u64, parent_knockout: bool, shown: &dyn Fn(&[usize]) -> bool, around: Option<Around>) -> bool {
    if !masks_change(n, Some(parent_knockout)) {
        return true;
    }
    let symbols = doc.symbol_boxes();
    let drawn = |n: &Node| drawn_instance(&symbols, n);
    let nodes = SymbolNodes::default();
    let mut owner = MaskOwner { place: vec![], shown, left: Some(left), fits: true, around, apart: vec![] };
    crate::group::limiting_dropped_work(|| masks_as_art(doc, n, &drawn, &nodes, &mut owner, (0, Some(parent_knockout))));
    owner.fits
}

/// The object that [`masks_as_art`] looks at, and which objects it draws the masks of.
struct MaskOwner<'a> {
    /// The index of a member at each level from the art's root to the object.
    place: Vec<usize>,
    shown: &'a dyn Fn(&[usize]) -> bool,
    /// The objects that all the masks can still take, with a count of the symbol art for each mask
    /// from the start. With `None`, one count of the symbol art limits all of them.
    left: Option<&'a mut u64>,
    /// No mask has passed `left`, the symbol art limit or the limit of live evaluation yet.
    fits: bool,
    /// Whether the effects around the object have rendered 3D effects in its mask give their shaded faces
    /// ([`draw_rendered_mask_art`]). With `None` they give what they give around the call.
    around: Option<Around>,
    /// The objects in the art of an opacity mask that [`is_placed`] holds for, with `true`, and the live
    /// objects in it. Their art, which has their ids, can be in their place. Art without ids of its own, such
    /// as a copy in a repeat, has none here.
    apart: Vec<(NodeId, bool)>,
}

impl MaskOwner<'_> {
    /// The root of art whose masks are all drawn.
    fn any() -> Self {
        Self { place: vec![], shown: &|_| true, left: None, fits: true, around: None, apart: vec![] }
    }

    /// [`Self::any`] for `art`, that of an opacity mask before it is drawn, with `around` around it.
    fn in_mask(art: &Node, around: Option<Around>) -> Self {
        let mut apart = vec![];
        if around.is_some() {
            art.walk(&mut |c| {
                let placed = is_placed(c);
                if c.id != NodeId(0) && (placed || vectorcraft_doc::live::is_live(c)) {
                    apart.push((c.id, placed));
                }
            });
        }
        Self { around, apart, ..Self::any() }
    }
}

/// The `knockout` of [`draws`] for the art of an opacity mask, whatever object it masks: mask art is
/// drawn on its own, outside the knockout groups around the object.
const IN_MASK: Option<bool> = Some(false);

/// Whether `n` can draw. `knockout` tells whether the group around it is a knockout group, where an
/// object at 0% opacity removes the art below it. A path needs paint or effects to draw. With `None`
/// only the visibility counts.
fn draws(n: &Node, knockout: Option<bool>) -> bool {
    let effects = |fx: &[Effect]| fx.iter().any(|e| e.visible);
    let paints = || {
        !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            || effects(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| crate::paints(i) || crate::draws_effects(n, i) && effects(i.effects()))
    };
    n.visible && knockout.is_none_or(|knockout| (n.opacity > 0.0 || knockout) && paints())
}

/// Whether the opacity mask of `n`, which [`draws`] with `knockout`, can change what shows. An object
/// at 0% opacity in a knockout group removes the art below it by its shape without its mask, or, when
/// its opacity and mask define that shape ([`Node::knockout_shape`]), removes nothing.
fn shows_through_mask(n: &Node, knockout: Option<bool>) -> bool {
    knockout.is_none() || n.opacity > 0.0
}

/// The `knockout` of [`draws`] for the member of `n` at an index. It is `None` where a member at 0%
/// opacity or without paint still gives shape or paint: in a clipping path, a compound path, a live
/// object, a compound shape, and a group with effects or with a fill or stroke of its own.
fn member_knockout(n: &Node, knockout: Option<bool>) -> impl Fn(usize) -> Option<bool> + use<> {
    let effects = |fx: &[Effect]| fx.iter().any(|e| e.visible);
    let plain = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        && !n.is_compound_shape()
        && !effects(&n.appearance.effects)
        && !n.appearance.items.iter().any(|i| crate::paints(i) || effects(i.effects()));
    let (clip, inside) = (n.clipping_path_index(), knockout.filter(|_| plain).map(|k| n.knocks_out(k)));
    move |i| inside.filter(|_| Some(i) != clip)
}

/// [`member_knockout`] for the opacity masks on the members of `n`. A clipping path at 0% opacity
/// still gives its region, but what it paints does not show through its mask, as with an object at
/// 0% opacity in a knockout group. A geometry effect on `n`, such as a Pathfinder effect, can make
/// other art from the path, so `None` keeps its mask then.
fn mask_knockout(n: &Node, knockout: Option<bool>) -> impl Fn(usize) -> Option<bool> + use<> {
    let (clip_at, inside) = (n.clipping_path_index(), member_knockout(n, knockout));
    let clip = knockout.filter(|_| !crate::has_geometry(&n.appearance.effects)).map(|_| true);
    move |i| if Some(i) == clip_at { clip } else { inside(i) }
}

/// [`draw_mask_art`] with the instances' art from `outline`, `depth` masks deep, for the objects that
/// [`draws`] keeps with `knockout` and `owner` shows. Once `nodes` refuses art or a mask does not fit
/// ([`MaskOwner::fits`]), the masks left stay as they are.
fn masks_as_art(
    doc: &Document,
    n: &mut Node,
    outline: OutlineHook,
    nodes: &SymbolNodes,
    owner: &mut MaskOwner<'_>,
    (depth, knockout): (usize, Option<bool>),
) {
    // A symbol whose art is masked by an instance of itself gives masks in masks without end.
    if !owner.fits || nodes.spent() || depth >= vectorcraft_doc::depth::MAX_DEPTH || !masks_change(n, knockout) {
        return;
    }
    let inside = mask_knockout(n, knockout);
    let shows = shows_through_mask(n, knockout);
    let around = owner.around;
    let apart = owner.apart.iter().find(|(id, _)| *id == n.id).map(|(_, placed)| *placed);
    let faces = around.map(|around| around.faces(doc, n, apart == Some(true)));
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| shows && !m.disabled && (owner.shown)(&owner.place)) {
        let _shapes = crate::TypeOnOnePath::separate();
        if let Some(left) = owner.left.as_deref() {
            nodes.restart_with(*left);
        }
        let available = nodes.left();
        let refusals = vectorcraft_doc::live::generation_refusals();
        let mut art = Node::group(NodeId(0), vec![mask.drawn_art()]);
        // What reshapes this mask reshapes the linked masks in its art too.
        let around_art = around.zip(faces).map(|(around, faces)| Around { reshaped: faces, kept: false, paths: faces && around.paths, ..around });
        let mut masked = MaskOwner::in_mask(&art, around_art);
        let mut draw = || {
            // The mask is painted art, also that of an object in a clipping path.
            crate::group::as_painted(|| {
                if members_as_drawn(doc, &mut art, nodes, IN_MASK) {
                    members_as_art(doc, &mut art, outline, nodes, &[], (0, IN_MASK));
                    masks_as_art(doc, &mut art, outline, nodes, &mut masked, (depth + 1, IN_MASK));
                }
            });
        };
        if faces == Some(false) {
            crate::drawing_three_d_members(false, draw)
        } else {
            draw()
        }
        let art = art.children_mut().and_then(Vec::pop);
        if let Some(left) = owner.left.as_deref_mut() {
            // The objects the mask gains, where that is more than `nodes` took for them.
            let gained = art.as_ref().map_or(0, |art| art.count_with_masks().saturating_sub(mask.art.count_with_masks()) as u64);
            let used = (available - nodes.left()).max(gained);
            owner.fits = !nodes.spent() && used <= *left && vectorcraft_doc::live::generation_refusals() == refusals;
            *left = left.saturating_sub(used);
        }
        // Refused part of the way: the mask stays whole as it is.
        if nodes.spent() || !owner.fits {
            return;
        }
        if let Some(mut art) = art {
            if !mask.art.visible {
                Arc::make_mut(&mut art).visible = false;
            }
            mask.art = art;
        }
    }
    let clip = n.clipping_path_index().filter(|_| knockout.is_some());
    let root = depth == 0 && owner.place.is_empty();
    let around_members = around.map(|around| apart.map_or_else(|| around.inside(n, root), |placed| around.inside_apart(placed)));
    let source = crate::group::source_member(n);
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        if masks_change(c, inside(i)) && (Some(i) != clip || paints_as_clip(c)) {
            // A clipping path, or the source art of a Shaper group, keeps its 3D effects.
            owner.around = around_members.map(|around| Around { kept: around.kept || around.reshaped && Some(i) == source, ..around });
            owner.place.push(i);
            masks_as_art(doc, Arc::make_mut(c), outline, nodes, owner, (depth, inside(i)));
            owner.place.pop();
        }
    }
    owner.around = around;
}

/// The art `make` gives, with what `nodes` has left as its placement limit
/// ([`vectorcraft_doc::live::reserve_placement_work`]). Takes the objects it reserves from `nodes`, or
/// the count it gives with the art when that is more. `None` when they do not fit: `nodes` then
/// refuses all art.
fn within<T>(nodes: &SymbolNodes, make: impl FnOnce() -> (T, usize)) -> Option<T> {
    let room = usize::try_from(nodes.left()).unwrap_or(usize::MAX);
    let mut left = room;
    let made = vectorcraft_doc::live::with_inner_placement_work(&mut left, make);
    let fits = nodes.charge_count(if made.is_some() { (room - left) as u64 } else { u64::MAX });
    made.filter(|_| fits).map(|(art, _)| art)
}

/// Applies the geometry effects of the members of `n`
/// ([`crate::group::members_as_drawn_beside_masks`]) and takes the objects they make, opacity masks
/// included, from `nodes`: `false` when `nodes` refuses them, with only some of the effects applied.
/// Objects that [`draws`] leaves out with `knockout`, that of `n`, stay as they are. The masks of the
/// members are left to [`masks_as_art`], which leaves out those that do not change what shows.
fn members_as_drawn(doc: &Document, n: &mut Node, nodes: &SymbolNodes, knockout: Option<bool>) -> bool {
    let mut undrawn = vec![];
    undrawn_members(n, knockout, &mut vec![], &mut undrawn);
    // Effects are not applied to hidden members, and the groups around these keep their members.
    let mut aside = vec![];
    for path in undrawn {
        if let Some(c) = member_at(n, &path) {
            aside.push((path, c.clone()));
            Arc::make_mut(c).visible = false;
        }
    }
    // The placement limit takes the art of instances with effects of their own before it is made, except
    // inside a limit on the objects of a result, where the room bounds it. It comes out of `nodes` once.
    // [`masks_as_art`] draws the masks of the members that show.
    let instances = SymbolNodes::default();
    instances.restart_with(nodes.left());
    let room = instances.left();
    let mut fits = within(nodes, || {
        crate::group::counted_in(&instances, || crate::group::members_as_drawn_beside_masks(Some(doc), n));
        // A refused instance makes no art, so a placement limit around this one keeps its room.
        let made = if instances.spent() { 0 } else { usize::try_from(room - instances.left()).unwrap_or(usize::MAX) };
        ((), made)
    })
    .is_some();
    if instances.spent() {
        fits = nodes.charge_count(u64::MAX);
    }
    for (path, was) in aside {
        // Another object is in its place when the type of a clipping group painted its fill there.
        if let Some(c) = member_at(n, &path).filter(|c| c.id == was.id) {
            *c = was;
        }
    }
    fits
}

/// Adds to `out` the indices, from `n` down, of the visible objects in it that [`draws`] leaves out
/// with `knockout`, that of `n`. `path` leads to `n`.
fn undrawn_members(n: &Node, knockout: Option<bool>, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
    let inside = member_knockout(n, knockout);
    for (i, c) in n.children().into_iter().flatten().enumerate().filter(|(_, c)| c.visible) {
        // Every visible object without one counts, and so does all it holds.
        let Some(k) = inside(i) else { continue };
        path.push(i);
        if draws(c, Some(k)) {
            undrawn_members(c, Some(k), path, out);
        } else {
            out.push(path.clone());
        }
        path.pop();
    }
}

/// The object of `n` that `path`, from [`undrawn_members`], leads to.
fn member_at<'a>(n: &'a mut Node, path: &[usize]) -> Option<&'a mut Arc<Node>> {
    let (first, rest) = path.split_first()?;
    let c = n.children_mut()?.get_mut(*first)?;
    if rest.is_empty() { Some(c) } else { member_at(Arc::make_mut(c), rest) }
}

/// Replaces the visible symbol instances in `n` by the art they draw, and the visible live objects
/// that hold instances or geometry effects by their evaluated art. Applies the geometry effects of the
/// members of each replacement before recursively replacing its instances, so effects around
/// an instance leave its art as the canvas draws it. The clipping path of a clip group or clipping
/// layer stays as it is: instances add nothing to the region it clips to, and the effects of the
/// members of a live object don't reshape that region ([`crate::clip_outline`]). `nodes` limits
/// replacements and the art made of instances with effects of their own ([`members_as_drawn`]), and
/// `shown` names the enclosing symbols. Objects that [`draws`] leaves out with `knockout` stay as they
/// are.
fn members_as_art(
    doc: &Document,
    n: &mut Node,
    outline: OutlineHook,
    nodes: &SymbolNodes,
    shown: &[String],
    (depth, knockout): (usize, Option<bool>),
) {
    // With nothing left, the next replacement is refused.
    if nodes.spent() || !draws(n, knockout) || depth >= vectorcraft_doc::depth::MAX_DEPTH {
        return;
    }
    let inside = member_knockout(n, knockout);
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        if shown.len() >= vectorcraft_doc::depth::MAX_DEPTH || shown.contains(symbol) {
            return;
        }
        let art = within(nodes, || {
            let art = outline(n);
            let made = art.as_ref().map_or(0, Node::count_with_masks);
            (art, made)
        });
        if let Some(mut art) = art.flatten() {
            let mut names = shown.to_vec();
            names.push(symbol.clone());
            let fits = crate::group::in_symbols(&names, || {
                let fits = members_as_drawn(doc, &mut art, nodes, knockout);
                if fits {
                    members_as_art(doc, &mut art, outline, nodes, &names, (depth + 1, knockout));
                }
                fits
            });
            if !fits {
                return;
            }
            art.name = n.name.clone();
            (art.visible, art.opacity, art.blend, art.isolate) = (n.visible, n.opacity, n.blend, n.isolate);
            art.stand_in_for(n);
            *n = art;
        }
    } else if vectorcraft_doc::live::is_live(n) {
        if !(holds_instance(n) || holds_geometry(n)) {
            return;
        }
        // Live evaluation draws instances without the `shown` guard, so charge its art too.
        let art = within(nodes, || {
            let art = crate::reshape::reshape(Some(doc), n, None).unwrap_or_else(|| {
                let mut expanded = crate::live::expanded_live_group(Some(doc), n);
                crate::take_live_effects(doc, &mut expanded, n, false);
                if vectorcraft_doc::live::draws_as_one_element(n) || crate::draws_without_knockout(doc, n, &expanded) {
                    expanded.knockout = vectorcraft_doc::Knockout::Off;
                }
                expanded
            });
            let made = art.count_with_masks();
            (art, made)
        });
        let Some(mut art) = art.filter(|art| art.children().is_none_or(|c| !c.is_empty())) else { return };
        // The raster effects in the art still go through the effects it keeps.
        let later = crate::reshape::later_effects_of(&art);
        if !members_as_drawn(doc, &mut art, nodes, knockout) {
            return;
        }
        members_as_art(doc, &mut art, outline, nodes, shown, (depth + 1, knockout));
        drop(later);
        art.stand_in_for(n);
        *n = art;
    } else {
        let clip = n.clipping_path_index();
        for (i, c) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, c)| Some(*i) != clip && c.visible) {
            members_as_art(doc, Arc::make_mut(c), outline, nodes, shown, (depth + 1, inside(i)));
        }
    }
}

/// The art symbol instance `n` draws, with its transparency, opacity mask and raster effects;
/// `None` for other objects, for an instance of a symbol the document doesn't hold and for one whose
/// art does not fit the placement limit.
fn drawn_instance(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let source = &symbols.symbol(symbol)?.art;
    // The art goes in a group for the instance.
    if !vectorcraft_doc::live::reserve_placement_work(|| source.count_with_masks().saturating_add(1)) {
        return None;
    }
    let art = symbol_overrides::instance_art(source, n);
    instance_as_art(Some(symbols.document()), n, Some(&art))
}

/// Whether `n` holds a placed document, in its opacity masks included.
fn holds_placed(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| found |= matches!(n.kind, NodeKind::PlacedDocument(_)));
    found
}

/// Whether `n` shows a symbol instance, in its opacity masks included.
pub(crate) fn holds_instance(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| found |= matches!(n.kind, NodeKind::SymbolInstance { .. }));
    found
}

/// Whether an enabled opacity mask on an object in `n` that [`draws`] with `knockout` shows a symbol
/// instance or a geometry effect, which [`draw_mask_art`] replaces by what they draw.
fn masks_change(n: &Node, knockout: Option<bool>) -> bool {
    let inside = mask_knockout(n, knockout);
    let clip = n.clipping_path_index().filter(|_| knockout.is_some());
    let member_changes = |(i, c): (usize, &Arc<Node>)| masks_change(c, inside(i)) && (Some(i) != clip || paints_as_clip(c));
    draws(n, knockout) && (own_mask_changes(n, knockout) || n.children().into_iter().flatten().enumerate().any(member_changes))
}

/// [`masks_change`] for the opacity mask of `n` alone.
fn own_mask_changes(n: &Node, knockout: Option<bool>) -> bool {
    shows_through_mask(n, knockout) && n.extras().mask.as_ref().is_some_and(|m| !m.disabled && mask_art_changes(&m.drawn_art(), IN_MASK))
}

/// Whether clipping path `n` paints something, which shows through its opacity mask. Without paint
/// it gives only its region, and masks do not change that.
fn paints_as_clip(n: &Node) -> bool {
    let paint = n.clip_paint();
    paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()
}

fn mask_art_changes(n: &Node, knockout: Option<bool>) -> bool {
    let inside = member_knockout(n, knockout);
    draws(n, knockout)
        && (matches!(n.kind, NodeKind::SymbolInstance { .. })
            || crate::has_geometry(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| crate::has_geometry(i.effects()))
            || own_mask_changes(n, knockout)
            || n.children().into_iter().flatten().enumerate().any(|(i, c)| mask_art_changes(c, inside(i))))
}

/// Whether `n` holds a visible geometry effect, on an object or on a fill or stroke, in its opacity
/// masks included.
fn holds_geometry(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| {
        found |= crate::has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| crate::has_geometry(i.effects()));
    });
    found
}

/// Whether `n` holds a visible effect whose distances take the scale of a placement: any but
/// Pathfinder operations and color adjustments.
fn holds_sized_effect(n: &Node) -> bool {
    holds_effect(n, |e| e.visible && is_sized(e))
}

/// [`holds_sized_effect`] for hidden effects too, which follow a placement for when they are shown again.
fn holds_placeable_effect(n: &Node) -> bool {
    holds_effect(n, is_sized)
}

fn is_sized(e: &Effect) -> bool {
    !crate::is_pathfinder(&e.id) && !crate::is_adjustment(&e.id)
}

/// Whether `pick` holds for an effect of something in `n`, itself and opacity masks included.
fn holds_effect(n: &Node, pick: impl Fn(&Effect) -> bool) -> bool {
    let sized = |fx: &[Effect]| fx.iter().any(&pick);
    let mut found = false;
    let appearance_sized = |ap: &Appearance| sized(&ap.effects) || ap.items.iter().any(|i| sized(i.effects()));
    walk_with_masks(n, &mut |n| {
        found |=
            appearance_sized(&n.appearance) || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(appearance_sized));
    });
    found
}

#[cfg(test)]
mod mask_tests {
    use super::*;
    use craft_geom::{Rect, shapes};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, MAX_SYMBOL_NODES, OpacityMask, Symbol};

    #[test]
    fn outlining_a_scaled_grid_symbol_keeps_its_layout_square() {
        let mut doc = Document::new(120.0, 100.0);
        let mut path = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 12.0, 6.0)), Appearance::default_art());
        path.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({"x": 5.0})).unwrap());
        doc.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(path), dynamic: false });
        doc.set_symbol_nine_slice("Badge", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let instance = Node::new(
            NodeId(51),
            NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::translate((30.0, 12.0)) * Affine::scale_non_uniform(1.5, 1.0) },
        );
        let square = instance.geometric_bounds();
        let spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(instance)], 10.0, 7.0);
        let transforms = spec.transforms(Some(&doc));
        let mut grid = Node::new(NodeId(52), NodeKind::Repeat(spec));
        let live = LiveInstances { grid_sources: true, ..LiveInstances::new(&doc, HashSet::from(["Badge".to_owned()])) };
        let mut flipped = grid.clone();
        if let NodeKind::Repeat(spec) = &mut flipped.kind
            && let vectorcraft_doc::RepeatKind::Grid { flip_cols, .. } = &mut spec.kind
        {
            *flip_cols = true;
        }

        live.outline_in(&mut grid, &mut Vec::new(), 0, false);
        live.outline_in(&mut flipped, &mut Vec::new(), 0, false);
        assert!(holds_instance(&flipped), "a flipped grid needs live symbol effects");
        let NodeKind::Repeat(spec) = &grid.kind else { panic!("a grid") };
        let art = &spec.repeated()[0];
        assert!(!holds_instance(art));
        assert_eq!(art.extras().laid_out_as.as_ref().and_then(|laid_out| laid_out.geometric_bounds()), square);
        assert_eq!(spec.transforms(Some(&doc)), transforms);
        let mut shadow = false;
        art.walk(&mut |n| shadow |= n.appearance.effects.iter().any(|e| e.id == "stylize.dropShadow"));
        assert!(shadow);
    }

    fn square(id: u64) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())
    }

    #[test]
    fn outlining_keeps_large_grids_live_if_their_copy_count_would_change() {
        let mut doc = Document::new(120.0, 100.0);
        let mut shadow = square(45);
        shadow.appearance.effects.push(crate::new_effect("stylize.dropShadow", &json!({"x": 5.0})).unwrap());
        let shadow = Arc::new(shadow);
        let members = vec![shadow; 25];
        doc.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(Node::group(NodeId(50), members)), dynamic: false });
        let instance = Node::new(NodeId(51), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
        let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(instance)], 10.0, 7.0);
        let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("expected a Grid Repeat") };
        (*rows, *cols) = (500, 500);
        // A retained-art limit or a placement limit can refuse the outline. Otherwise it fits but
        // reduces the Grid's copies, so all three attempts keep the live source.
        for (allowance, placement_limit) in [(8, 128), (128, 8), (128, 128)] {
            let mut grid = Node::new(NodeId(52), NodeKind::Repeat(spec.clone()));
            let live = LiveInstances { grid_sources: true, ..LiveInstances::new(&doc, HashSet::from(["Badge".to_owned()])) };
            live.nodes.restart_with(allowance);
            let mut placement_room = placement_limit;

            vectorcraft_doc::live::with_placement_work(&mut placement_room, || {
                live.outline_in(&mut grid, &mut Vec::new(), 0, false);
                ((), 0)
            })
            .expect("discarded outlines leave room for the live Grid");

            let NodeKind::Repeat(spec) = &grid.kind else { panic!("a grid") };
            assert!(holds_instance(&spec.repeated()[0]));
            assert_eq!(spec.instances(Some(&doc)), 250_000);
            assert!(live.discarded_grid_nodes.get() > 0);
            assert_eq!(live.nodes.left(), allowance);
            assert_eq!(placement_room, placement_limit);
        }
    }

    /// Three squares, each with an unlinked opacity mask that shows `art`.
    fn masked(art: &Node) -> Node {
        let member = |id| {
            let mut n = square(id);
            n.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..OpacityMask::new(art.clone(), true) }));
            Arc::new(n)
        };
        Node::group(NodeId(1), vec![member(2), member(3), member(4)])
    }

    /// An instance in a tile that a pattern scales is cut at its size in the pattern, so its corner
    /// scales with the tile, and the pattern paints of its art move by the frame, the origin of a
    /// mounted placement or the placement of the tile, as those of other symbol art do.
    #[test]
    fn a_tile_cuts_its_symbols_at_the_size_in_the_pattern() {
        let mut doc = Document::new(100.0, 100.0);
        let path = |side: f64, fill| {
            let shape = shapes::rectangle(Rect::new(0.0, 0.0, side, side));
            Arc::new(Node::path(NodeId(20), shape, Appearance::basic(fill, Paint::None, 0.0)))
        };
        let dots = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let art = Node::group(NodeId(21), vec![path(100.0, Paint::None), path(10.0, dots)]);
        doc.symbols.push(Symbol { name: "Panel".into(), art: Arc::new(art), dynamic: false });
        doc.set_symbol_nine_slice("Panel", Some(Default::default()));
        let instance = Node::new(NodeId(22), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
        let mut def = PatternDef::new("Panels", vec![Arc::new(instance.clone())]);
        def.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        let xf = Affine::scale(2.0);
        let mut placed = instance;
        vectorcraft_doc::pattern::place_art(&mut placed, xf, false);
        // The width and the pattern transform of the corner.
        let corner = |frame: Affine| {
            let cut = TileSlices::new(&doc, &def, xf).cut(&placed, frame).unwrap();
            let mut found = vec![];
            cut.walk(&mut |n| {
                if let (Some(path), Some(Paint::Pattern { xf, .. })) = (n.path_data(), n.appearance.fill().map(|f| &f.paint)) {
                    found.push((path.bounds().unwrap().width(), *xf));
                }
            });
            assert_eq!(found.len(), 1, "{found:?}");
            found[0]
        };

        let (width, at) = corner(Affine::IDENTITY);
        assert!((width - 20.0).abs() < 1e-9, "{width}");
        for frame in [Affine::translate((-5.0, 0.0)), xf] {
            assert_eq!(corner(frame), (width, frame * at));
        }
        assert!(TileSlices::new(&doc, &def, Affine::translate((3.0, 4.0))).cut(&placed, Affine::IDENTITY).is_none(), "a tile that only moves");
    }

    /// A stretched pattern stretches the corners of a live shape that its tile shows by symbols, one in
    /// the other, and those in an unlinked opacity mask of the symbol. An even scale leaves the instance.
    #[test]
    fn a_stretched_tile_stretches_the_corners_in_its_symbols() {
        let mut doc = Document::new(100.0, 100.0);
        let shape = vectorcraft_doc::LiveShape::Rectangle {
            w: 40.0,
            h: 30.0,
            radii: [10.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::IDENTITY,
        };
        let card = |id| {
            let mut n = square(id);
            let NodeKind::Path { path, live, .. } = &mut n.kind else { panic!("not a path") };
            (*path, *live) = (shape.to_path(), Some(Box::new(shape.clone())));
            n
        };
        let mut masked = card(20);
        masked.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..OpacityMask::new(card(21), true) }));
        let instance = |id, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        for (name, art) in [("Card", masked), ("Outer", Node::group(NodeId(23), vec![Arc::new(instance(22, "Card"))]))] {
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let shown = instance(24, "Outer");
        let def = PatternDef::new("Cards", vec![Arc::new(shown.clone())]);
        let cut = |xf: Affine| {
            let mut placed = shown.clone();
            vectorcraft_doc::pattern::place_art(&mut placed, xf, false);
            TileSlices::new(&doc, &def, xf).cut(&placed, xf)
        };
        assert!(cut(Affine::scale(4.0)).is_none(), "an even scale");
        let art = cut(Affine::scale_non_uniform(4.0, 1.0)).unwrap();
        // The width and height of the first corner arc of each rectangle.
        let mut arcs = vec![];
        walk_with_masks(&art, &mut |n| {
            if let Some(path) = n.path_data() {
                assert!(n.live_shape().is_none(), "the shape would cut its corners again");
                let anchors = &path.subpaths[0].anchors;
                let corner = anchors[2].p - anchors[1].p;
                arcs.push((corner.x.abs(), corner.y.abs()));
            }
        });
        assert_eq!(arcs.len(), 2, "the shape and its mask: {arcs:?}");
        assert!(arcs.iter().all(|(w, h)| (w - 40.0).abs() < 1e-9 && (h - 10.0).abs() < 1e-9), "{arcs:?}");
    }

    /// An instance in a tile whose art is past the symbol art limit stays, and its art does not count
    /// as given, alone or after an instance that is cut.
    #[test]
    fn symbol_art_past_the_limit_is_not_counted_as_cut_from_a_tile() {
        let mut doc = Document::new(100.0, 100.0);
        let instance = |id: u64, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        // The frame leaves the squares in one cell of the guides, where each stays one object.
        let frame = Node::path(NodeId(12), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        for (name, squares) in [("Few", 3), ("Many", crate::SYMBOL_ART_MAX_NODES as usize)] {
            let member = Arc::new(square(11));
            let mut members = vec![member; squares];
            members.push(Arc::new(frame.clone()));
            let art = Node::group(NodeId(10), members);
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
            doc.set_symbol_nine_slice(name, Some(Default::default()));
        }
        let (few, many) = (instance(20, "Few"), instance(21, "Many"));
        let def = PatternDef::new("Tiles", vec![Arc::new(few.clone()), Arc::new(many.clone())]);
        let slices = TileSlices::new(&doc, &def, Affine::scale(2.0));

        assert!(slices.cut(&many, Affine::IDENTITY).is_none(), "its instance stays");
        assert_eq!(slices.objects(), 0, "nothing was given");
        assert!(slices.cut(&few, Affine::IDENTITY).is_some());
        let given = slices.objects();
        assert!((1..100).contains(&given), "{given}");

        let tile = Node::group(NodeId(22), vec![Arc::new(few.clone()), Arc::new(many), Arc::new(few)]);
        let cut = slices.cut(&tile, Affine::IDENTITY).unwrap();
        let left: Vec<bool> = cut.children().unwrap().iter().map(|c| holds_instance(c)).collect();
        assert_eq!((left, slices.objects()), (vec![false, true, true], given), "only the first is cut, and only its art counts");
    }

    /// Art that a tile turns down takes no placement work, whether the symbol's own objects or the
    /// pieces that its guides make are past the limit.
    #[test]
    fn symbol_art_that_a_tile_turns_down_takes_no_placement_work() {
        let mut doc = Document::new(100.0, 100.0);
        let dots = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        // Each spans all nine cells, and its pattern fill keeps it from being one path there.
        let panel = Node::path(NodeId(11), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(dots, Paint::None, 0.0));
        let panel = Arc::new(panel);
        let limit = crate::SYMBOL_ART_MAX_NODES;
        for (name, panels) in [("Many", limit), ("Pieces", limit / 9)] {
            let art = Node::group(NodeId(10), vec![panel.clone(); panels as usize]);
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
            doc.set_symbol_nine_slice(name, Some(Default::default()));
        }
        for name in ["Many", "Pieces"] {
            // Twice its natural size in the pattern, so the guides cut it.
            let instance = Node::new(NodeId(20), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::scale(4.0) });
            let def = PatternDef::new("Tiles", vec![Arc::new(instance.clone())]);
            let slices = TileSlices::new(&doc, &def, Affine::scale(2.0));
            let mut left = MAX_SYMBOL_NODES as usize;

            let mut next = instance.clone();
            next.transform(Affine::translate((200.0, 0.0)), false);
            let made = vectorcraft_doc::live::with_inner_placement_work(&mut left, || {
                ([&instance, &next].map(|n| slices.cut(n, Affine::IDENTITY).is_none()), 0)
            });

            assert_eq!((made, left), (Some(([true; 2], 0)), MAX_SYMBOL_NODES as usize), "{name}");
            let measured = slices.0.as_ref().unwrap().refused.borrow().len();
            assert_eq!(measured, 1, "the next tile does not measure {name} again");
        }
    }

    /// Art that the object count refuses only once it is placed gives its placement work back.
    #[test]
    fn placed_symbol_art_that_the_count_refuses_takes_no_placement_work() {
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(square(1)), dynamic: false });
        let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        // The square and the group around it are two objects.
        for (room, placed) in [(2, true), (1, false)] {
            let live = LiveInstances::new(&doc, HashSet::from(["S".to_owned()]));
            live.nodes.restart_with(room);
            let mut left = 1_000;
            let made = vectorcraft_doc::live::with_placement_work(&mut left, || (live.art_of(&instance).is_some(), 0));
            assert_eq!(made, Some((placed, 0)), "room for {room}");
            assert_eq!(left == 1_000, !placed, "room for {room}: {left} left");
        }
    }

    /// Masks that each fit the symbol art limit are drawn when together they are past it, as long as
    /// `left` has room for all of them.
    #[test]
    fn the_symbol_art_limit_applies_to_each_mask() {
        let each = crate::SYMBOL_ART_MAX_NODES / 3 + 1;
        let mut doc = Document::new(100.0, 100.0);
        let member = Arc::new(square(11));
        let many = Node::group(NodeId(10), vec![member; each as usize]);
        doc.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
        let instance = Node::new(NodeId(12), NodeKind::SymbolInstance { symbol: "Many".into(), xf: Affine::IDENTITY });
        let mut art = masked(&instance);
        let mut left = MAX_SYMBOL_NODES;

        assert!(draw_mask_art(&doc, &mut art, &mut left, false, &|_| true));

        assert!(!holds_instance(&art), "every mask holds the art of the symbol");
        assert!(MAX_SYMBOL_NODES - left >= 3 * each, "all of it counts: {left} left");
    }

    /// The art that replaces a live object or a symbol instance has the object's attributes and its
    /// mode in a compound shape.
    #[test]
    fn the_art_of_live_objects_and_instances_has_their_attributes_and_shape_mode() {
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(Symbol { name: "Square".into(), art: Arc::new(square(20)), dynamic: false });
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let mut blend = Node::new(NodeId(2), NodeKind::Blend { children: vec![Arc::new(square(3)), Arc::new(square(4))], spec: Box::new(spec) });
        blend.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
        let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        let mut members = [blend, instance];
        for (member, url) in members.iter_mut().zip(["https://example.com/blend", "https://example.com/instance"]) {
            member.edit_attrs(|a| a.url = url.into());
            member.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
        }
        let mut art = Node::group(NodeId(1), members.into_iter().map(Arc::new).collect());

        let symbols = doc.symbol_boxes();
        members_as_art(&doc, &mut art, &|n: &Node| drawn_instance(&symbols, n), &SymbolNodes::default(), &[], (0, None));

        let [blend, instance] = art.children().unwrap().as_slice() else { panic!("two members") };
        for (member, url) in [(blend, "https://example.com/blend"), (instance, "https://example.com/instance")] {
            assert!(!vectorcraft_doc::live::is_live(member) && !holds_instance(member), "{url}: {member:?}");
            assert_eq!(member.url(), Some(url));
            assert_eq!(member.extras().shape_mode, vectorcraft_doc::ShapeMode::Subtract, "{url}");
        }
    }

    /// The art of an instance with an effect of its own counts toward the symbol art limit wherever it
    /// is in the art of other instances, so the symbols that hold it cannot multiply it past the limit.
    #[test]
    fn the_art_of_instances_with_effects_in_symbols_counts() {
        let mut doc = Document::new(100.0, 100.0);
        let instance = |id, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut offset = instance(12, "Ten");
        offset.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true });
        let ten = Node::group(NodeId(10), (21..31).map(|id| Arc::new(square(id))).collect());
        let outer = Node::group(NodeId(11), vec![Arc::new(offset)]);
        for (name, art) in [("Ten", ten), ("Outer", outer)] {
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let symbols = doc.symbol_boxes();
        let drawn = |n: &Node| drawn_instance(&symbols, n);
        let nodes = SymbolNodes::default();
        let used = |room: u64| {
            nodes.restart_with(room);
            let mut art = Node::group(NodeId(1), vec![Arc::new(instance(2, "Outer")), Arc::new(instance(3, "Outer"))]);
            members_as_art(&doc, &mut art, &drawn, &nodes, &[], (0, None));
            (holds_instance(&art), room - nodes.left())
        };

        let (left, all) = used(crate::SYMBOL_ART_MAX_NODES);
        assert!(!left && all >= 22, "{all} objects");
        assert_eq!(used(all), (false, all));
        assert!(!nodes.spent());
        assert!(used(all - 1).0, "the instance past the limit stays");
        assert!(nodes.spent());
    }

    /// An image with a geometry effect of its own in a mask becomes a clip group of its frame and the
    /// image. The objects that this adds count, and the mask that passes the limit stays as it is.
    #[test]
    fn the_objects_that_effects_make_of_images_in_masks_count() {
        let doc = Document::new(100.0, 100.0);
        let image = vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut cut = Node::new(NodeId(11), NodeKind::Image(Box::new(image)));
        cut.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": -2}), visible: true });
        let source = masked(&Node::group(NodeId(10), vec![Arc::new(cut)]));
        let objects = |n: &Node| n.count_with_masks() as u64;
        let mut art = source.clone();
        let mut left = MAX_SYMBOL_NODES;

        assert!(draw_mask_art(&doc, &mut art, &mut left, false, &|_| true));

        let made = objects(&art) - objects(&source);
        let used = MAX_SYMBOL_NODES - left;
        assert!(made >= 6, "{made} objects");
        assert!(used >= made, "{used} of {made} objects count");

        let (mut exact, mut left) = (source.clone(), used);
        assert!(draw_mask_art(&doc, &mut exact, &mut left, false, &|_| true));
        assert_eq!((objects(&exact), left), (objects(&art), 0));

        let (mut short, mut left) = (source.clone(), used - 1);
        assert!(!draw_mask_art(&doc, &mut short, &mut left, false, &|_| true));
        assert_eq!(objects(&short), objects(&source) + made / 3 * 2, "the last mask stays as it is");
    }

    /// A geometry effect on a path gives a group that holds the reshaped path. The objects that
    /// effects add to the masks count, and the mask that passes the limit stays as it is.
    #[test]
    fn the_objects_that_effects_make_in_masks_count() {
        let doc = Document::new(100.0, 100.0);
        let moved = |id| {
            let mut n = square(id);
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
            Arc::new(n)
        };
        let source = masked(&Node::group(NodeId(10), (11..21).map(moved).collect()));
        let objects = |n: &Node| n.count_with_masks() as u64;
        let mut art = source.clone();
        let mut left = MAX_SYMBOL_NODES;

        assert!(draw_mask_art(&doc, &mut art, &mut left, false, &|_| true));

        let made = objects(&art) - objects(&source);
        assert!(made >= 30, "{made} objects");
        assert_eq!(MAX_SYMBOL_NODES - left, made);

        let (mut exact, mut left) = (source.clone(), made);
        assert!(draw_mask_art(&doc, &mut exact, &mut left, false, &|_| true));
        assert_eq!((objects(&exact), left), (objects(&art), 0));

        let (mut short, mut left) = (source.clone(), made - 1);
        assert!(!draw_mask_art(&doc, &mut short, &mut left, false, &|_| true));
        assert_eq!((objects(&short), left), (objects(&source) + made / 3 * 2, 0), "the last mask stays as it is");
    }

    /// A grid in a placed file asks for 0 copies before it is laid out: a limit that is used up refuses that too.
    #[test]
    fn a_used_up_limit_of_copies_refuses_a_grid_before_its_layout() {
        for (left, asked, taken, rest) in [(5, 0, true, 5), (5, 5, true, 0), (5, 6, false, 0), (0, 0, false, 0), (0, 1, false, 0)] {
            let copies = Cell::new(left);
            assert_eq!((take_copies(&copies, asked), copies.get()), (taken, rest), "{asked} copies of {left}");
        }
    }

    /// In bounded placement, an instance in a placed file is drawn only when its symbol's art and the
    /// pieces that 9-slice guides cut the art into fit in the limit.
    #[test]
    fn art_of_an_instance_in_a_file_is_reserved_before_it_is_made() {
        use vectorcraft_doc::color::{Gradient, GradientPaint, Paint};
        let xf = Affine::scale_non_uniform(2.0, 1.0);
        for (guides, limit, fits) in [(false, 100, false), (false, 500, true), (true, 500, false), (true, 65_536, true)] {
            let mut doc = Document::new(100.0, 100.0);
            // The guides cut a square with a gradient into nine clip groups.
            let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
            let mut member = square(11);
            member.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
            let member = Arc::new(member);
            let many = Node::group(NodeId(10), vec![member; 120]);
            assert_eq!(many.count_with_masks(), 121);
            doc.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
            doc.set_symbol_nine_slice("Many", guides.then(vectorcraft_doc::SymbolNineSlice::default));
            if guides {
                let most = doc.symbol_slice_map("Many", xf).unwrap().most_placed(&doc.symbols[0].art, &doc);
                assert!((501..65_536).contains(&most), "{most} pieces");
            }
            let instance = Node::new(NodeId(12), NodeKind::SymbolInstance { symbol: "Many".into(), xf });
            let (mut left, mut drawn) = (limit, false);
            vectorcraft_doc::live::with_placement_work(&mut left, || {
                drawn = drawn_instance(&doc.symbol_boxes(), &instance).is_some();
                ((), 0)
            });
            assert_eq!(drawn, fits, "guides: {guides}, limit: {limit}, {left} left");
        }
    }
}
