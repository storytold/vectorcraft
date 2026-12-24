//! Baking live geometry effects for export.
//!
//! SVG, PDF and the clipboard have no notion of Illustrator's live effects, so exporters receive a
//! copy of the document in which every geometry effect — object level, per fill/stroke and
//! Effect → Pathfinder, and those on type, images, symbol instances and live objects (through their
//! outlines, [`reshape`]) — is evaluated exactly like the renderer does, and so are the own fills,
//! strokes and geometry effects of groups and layers ([`evaluate_container`]). Raster effects
//! (shadows, glows, blur) stay on the objects for the exporter to translate (e.g. SVG filters).
//! Colour adjustments recolour the objects ([`adjust_in_document`]; recoloured embedded images
//! become images of their own).
//!
//! Type that Transform effects on it, or on its group or layer, only move and copy stays type in
//! each place when its characters are in solid colors and the copies do not overlap ([`moved_type`]
//! and [`container_keeping_type`] list the other conditions). The renderer still draws its outlines.
//!
//! Object → Expand Appearance goes further ([`expand_leaf`]): every fill and stroke becomes an
//! object of its own, a stroke a path stroked by it alone (brushed strokes their brush art, made by
//! the caller).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect, Vec2};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::live::MAX_HOOK_DEPTH;
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::symbol_overrides;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Knockout, Node, NodeId, NodeKind, PlacedDocument, StrokeLayer};

use crate::distort::{transform_move, transform_offsets};
use crate::group::{has_own_paint, makes_piece, paints};
use crate::reshape::{
    as_art, clip_region_path, clipping_text_outline, dressed, geometry_effects, glyph_outlines, keep_stroke_link, knockout_inside,
    outline_nested_text, paint_type_clip, reshape_leaves,
};
use crate::stroke::{TooComplex, try_outline_region};
use crate::{
    GeomContext, adjust_in_document, apply_geometry_carrying, crop_marks_art, evaluate_container, has_adjustment, has_crop_marks, has_geometry,
    has_instance_row_raster, has_item_geometry, has_pathfinder, is_pathfinder, merged_params, needs_outline, reshape,
};

pub(crate) fn item_effects(item: &AppearanceItem) -> &[vectorcraft_doc::Effect] {
    match item {
        AppearanceItem::Fill(f) => &f.effects,
        AppearanceItem::Stroke(s) => &s.effects,
    }
}

/// Leave `item`, a fill or stroke of the object `seed` names whose geometry effects are applied, its
/// other effects ([`crate::without_geometry`]).
pub(crate) fn clear_item_effects(item: &mut AppearanceItem, seed: u64) {
    match item {
        AppearanceItem::Fill(f) => f.effects = crate::raster::without_geometry(&f.effects, seed),
        AppearanceItem::Stroke(s) => s.effects = crate::raster::without_geometry(&s.effects, seed),
    }
}

/// Does anything in `n`'s subtree need baking?
pub fn needs_bake(n: &Node) -> bool {
    crate::has_revolve(n)
        || crate::has_solid(n)
        || has_adjustment(n)
        || has_crop_marks(n)
        || crate::addons::halftone::has_halftone(n)
        || has_pathfinder(n)
        || has_own_paint(n)
        || has_geometry(&n.appearance.effects)
        || is_distorted_repeater(n)
        || n.projection().is_some()
        || n.appearance.items.iter().any(|i| has_geometry(item_effects(i)))
        || has_instance_row_raster(n)
        || n.type_path_shape().is_some_and(|shape| needs_bake(&shape))
        || n.children().is_some_and(|ch| ch.iter().any(|c| needs_bake(c)))
}

fn geometry(n: &Node) -> Option<(PathData, FillRule)> {
    match &n.kind {
        NodeKind::Path { path, rule, guide: false, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            Some((PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect()), *rule))
        }
        _ => None,
    }
}

/// `path` with the geometry effects of `effects` applied, and how gradients follow them
/// ([`crate::Carry`]).
pub(crate) fn apply(effects: &[vectorcraft_doc::Effect], path: &PathData, ctx: &GeomContext) -> (PathData, crate::Carry) {
    if !has_geometry(effects) || path.is_empty() {
        return (path.clone(), crate::Carry::default());
    }
    let b = path.bounds().unwrap_or_default();
    apply_geometry_carrying(effects, path, b, ctx)
}

/// The geometry `g` with the own effects of `item` (one of the fills and strokes `ctx` is the
/// context of) applied, and `carried` (`item` as the object's effects left it) with its gradient
/// moved along with them and the Transform effects the geometry pass left out hidden
/// ([`crate::Carry::hide_skipped`]).
pub(crate) fn apply_item(item: &AppearanceItem, carried: &AppearanceItem, g: &PathData, ctx: &GeomContext) -> (PathData, AppearanceItem) {
    let (ig, carry) = apply(item_effects(item), g, &ctx.item(item));
    let mut ap = Appearance { items: vec![carried.clone()], ..Default::default() };
    if carry.moves(&ap) {
        carry.apply(&mut ap);
    }
    let mut out = ap.items.pop().unwrap_or_else(|| carried.clone());
    carry.hide_skipped(out.effects_mut());
    (ig, out)
}

/// A path node of `kind`'s flavour (compound when the result has several subpaths).
fn path_kind(d: &mut Document, path: PathData, rule: FillRule) -> NodeKind {
    if path.subpaths.len() > 1 {
        let children = path.subpaths.into_iter().map(|sp| Arc::new(Node::path(d.alloc_id(), PathData::single(sp), Appearance::default()))).collect();
        NodeKind::Compound { children, rule }
    } else {
        NodeKind::Path { path, rule, live: None, clipping: false, guide: false }
    }
}

thread_local! {
    /// How many symbol instances deep [`bake_node`] is baking, through the art of instances whose
    /// effects reshape it.
    static INSTANCE_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The objects of symbol art that [`bake_document`] has baked for instances inside the art of
    /// other instances, counted against [`crate::SYMBOL_ART_MAX_NODES`].
    static NESTED_NODES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The objects in the baked art of the instances inside the art of other instances that
    /// [`bake_node`] baked for one export and then left as they are, counted with
    /// [`NESTED_NODES`] against [`crate::SYMBOL_ART_MAX_NODES`] before more art is baked. Never
    /// given back.
    static NESTED_DROPPED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// While [`bake_document_placing_symbols`] bakes: the symbols whose instances become their
    /// placed art ([`placed_symbol_art`]).
    static PLACING: std::cell::RefCell<Option<Rc<Placing>>> = const { std::cell::RefCell::new(None) };
    /// The objects in the baked art of the instances that [`bake_node`] has replaced by their
    /// placed art for one export ([`placed_symbol_art`]), counted against [`Placing::most_nodes`].
    static PLACED_NODES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The objects in the baked art of the instances that [`bake_node`] baked for one export and
    /// then left as they are ([`placed_fits`] refused the art), counted with [`PLACED_NODES`]
    /// against [`Placing::most_nodes`] before more art is baked. Never given back.
    static DROPPED_NODES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many symbol instances [`bake_node`] has left as they are because the objects counted for
    /// one export had no room for their art, or it draws too deep: the same art baked elsewhere can
    /// have them baked ([`baked_mask_art`]).
    static LEFT_OUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How deep the object [`bake_node`] is baking sits in the tree it returns: a top-level layer
    /// is 1 deep.
    static LEVEL: std::cell::Cell<usize> = const { std::cell::Cell::new(1) };
    /// Whether [`bake_node`] is baking inside an object the export does not write ([`unwritten`]),
    /// where no instance is placed.
    static UNWRITTEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the objects looked at are members of a blend, whose steps can show the hidden ones
    /// ([`unwritten`]).
    static IN_BLEND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// While the outermost [`bake_document`] or [`bake_art`] runs: the objects that the distorted
    /// Repeaters it bakes, with the live objects in their copies and in nested bakes, may still
    /// generate ([`charged_to_repeaters`]), out of [`vectorcraft_doc::live::MAX_GENERATED`].
    static REPEATER_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// Whether [`charged_to_repeaters`] is baking a distorted Repeater, whose copies' own
    /// distorted Repeaters are charged to that Repeater's allowance.
    static IN_REPEATER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Starts [`REPEATER_LEFT`] for the outermost bake on this thread and ends it with that bake.
struct RepeaterBudget(bool);

impl RepeaterBudget {
    fn enter() -> Self {
        Self(REPEATER_LEFT.with(|c| c.get().is_none() && c.replace(Some(vectorcraft_doc::live::MAX_GENERATED)).is_none()))
    }
}

impl Drop for RepeaterBudget {
    fn drop(&mut self) {
        if self.0 {
            REPEATER_LEFT.with(|c| c.set(None));
        }
    }
}

/// `f` run with [`IN_BLEND`] set to `inside`.
fn with_blend<T>(inside: bool, f: impl FnOnce() -> T) -> T {
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            IN_BLEND.with(|c| c.set(self.0));
        }
    }
    let _before = Before(IN_BLEND.with(|c| c.replace(inside)));
    f()
}

/// `f` run for the members of `n`: inside a blend when `n` is one or is in one.
fn for_members<T>(n: &Node, f: impl FnOnce() -> T) -> T {
    with_blend(IN_BLEND.with(std::cell::Cell::get) || matches!(n.kind, NodeKind::Blend { .. }), f)
}

/// Sets [`IN_REPEATER`] until it is dropped. The mask art kept for the Repeater before it is
/// forgotten: one that did not fit was baked without its live objects, and so was that art.
struct InRepeater;

impl InRepeater {
    fn enter() -> Self {
        IN_REPEATER.with(|c| c.set(true));
        PLACING.with(|p| {
            if let Some(p) = p.borrow().as_ref() {
                p.masks.borrow_mut().retain(|(_, _, in_repeater), _| !in_repeater);
            }
        });
        Self
    }
}

impl Drop for InRepeater {
    fn drop(&mut self) {
        IN_REPEATER.with(|c| c.set(false));
    }
}

/// Whether `n` is a Repeater that applies its boundary's effects to its copies.
fn is_distorted_repeater(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(r) if r.distorted())
}

/// Export warning when a writer expands a distorted Repeater that baking left live
/// ([`holds_distorted_repeater`]).
pub const REPEATER_UNDISTORTED: &str =
    "a distorted Repeater was written without its boundary's distortion and any geometry effects or color adjustments of its own";

/// The parts of evaluated art that a writer writes besides its shown objects
/// ([`holds_distorted_repeater`]). By default it writes all but hidden objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrittenArt {
    /// Hidden objects.
    pub hidden: bool,
    /// Objects at 0% opacity.
    pub clear: bool,
    /// The art of opacity masks.
    pub masks: bool,
    /// The live objects in the art of another one. A writer that expands a level at a time leaves
    /// them live, so it comes to them itself.
    pub nested: bool,
}

impl Default for WrittenArt {
    fn default() -> Self {
        Self { hidden: false, clear: true, masks: true, nested: true }
    }
}

/// Whether a writer that expands `n`, a live object, expands a distorted Repeater with it, whose
/// copies it makes without the boundary's effects. Baking leaves one live when its copies do not fit
/// in what the distorted Repeaters of the export may generate, and bakes nothing in the art of a
/// placed document, which `doc` holds the read of. A Repeater that makes no copies does not count, and
/// neither does one in its source.
///
/// Only the art that the expansion uses up counts: `n`, the live objects and placed documents in it,
/// and what an envelope bends into its own art, which also takes in symbols, opacity masks that are
/// linked or in a graph's copy of a design ([`MaskScope`]) and, with Distort Pattern Fills, the tiles
/// of fills and of strokes that it outlines (not brushed ones or those of type, except the
/// characters' in type scaled unevenly or sheared). The symbols, masks and tiles that the expansion
/// leaves in the art do not: the writer comes to each of them itself, bakes or places it or leaves it
/// out within its own limits, and looks through the live objects in it then.
///
/// Members that are hidden or at 0% opacity count when the writer writes them (`written`), and in a
/// blend, whose steps can show them. Of another Repeater's boundary only the opacity mask counts, when
/// the boundary clips the copies.
pub fn holds_distorted_repeater(doc: &Document, n: &Node, written: WrittenArt) -> bool {
    /// The placed document whose art is looked through, and what it was read as.
    type Within<'a> = Option<(&'a PlacedDocument, &'a Document)>;
    /// What the envelopes around an object take into their art. Outside an envelope, nothing.
    #[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
    struct Bent {
        /// How many symbols, live objects and patterns deep in one another.
        depth: u32,
        /// How many patterns deep in one another: one for each envelope that bends tiles.
        tiles: u32,
        /// What places the object, which decides whether an envelope takes the strokes of characters
        /// in as fills, and whether a Repeat makes copies.
        scale: Scale,
        /// Which opacity masks the envelopes take in.
        masks: MaskScope,
    }
    /// How the transforms around an object, put together, scale it.
    #[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
    enum Scale {
        /// Alike in every direction.
        #[default]
        Even,
        /// Unevenly or sheared: the bits of the linear part of the transform, which the object's own
        /// can undo.
        Uneven([u64; 4]),
        /// Counted as uneven whatever the object's own transform is.
        Varied,
    }
    impl Bent {
        /// The most envelopes in one another that are told apart.
        const ENVELOPES: u32 = 8;

        /// Whether an envelope takes the object in.
        fn bends(self) -> bool {
            self.depth > 0 || self.tiles > 0
        }

        /// Placed by `xf` too.
        fn placed(self, xf: Affine) -> Self {
            let around = match self.scale {
                Scale::Even => Affine::IDENTITY,
                Scale::Uneven(bits) => {
                    let [a, b, c, d] = bits.map(f64::from_bits);
                    Affine::new([a, b, c, d, 0.0, 0.0])
                }
                Scale::Varied => return self,
            };
            let all = around * xf;
            let [a, b, c, d, ..] = all.as_coeffs();
            let scale = if crate::reshape::is_similarity(all) { Scale::Even } else { Scale::Uneven([a, b, c, d].map(f64::to_bits)) };
            Self { scale, ..self }
        }

        /// In art that transforms of its own place too: what scales it unevenly then counts whatever
        /// the transforms in it are.
        fn settled(self) -> Self {
            if self.scale == Scale::Even { self } else { self.varied() }
        }

        /// In art that can be scaled unevenly or sheared in more than one way.
        fn varied(self) -> Self {
            Self { scale: Scale::Varied, ..self }
        }

        /// In a symbol, live object or pattern that the envelopes take in.
        fn deeper(self) -> Self {
            Self { depth: self.depth.saturating_sub(1), ..self }
        }

        /// Whether Repeat `n` makes any copies as it is placed: scaled unevenly or sheared, a source
        /// with no width or height can get a size, and the Repeat then has something to lay out.
        fn makes_copies(self, n: &Node, doc: &Document) -> bool {
            let copies = |n: &Node| matches!(&n.kind, NodeKind::Repeat(r) if r.instances(Some(doc)) > 0);
            let copies_placed = |[a, b, c, d]: [f64; 4]| {
                let mut placed = n.clone();
                placed.transform(Affine::new([a, b, c, d, 0.0, 0.0]), true);
                copies(&placed)
            };
            match self.scale {
                Scale::Even => copies(n),
                Scale::Uneven(bits) => copies_placed(bits.map(f64::from_bits)),
                // How it is placed is not known: a shear along both axes stands for it.
                Scale::Varied => copies(n) || copies_placed([1.0, 0.25, 0.5, 1.0]),
            }
        }

        /// In one more envelope, which bends `tiles` or not. The envelopes around it take in what it
        /// leaves.
        fn in_envelope(self, tiles: bool) -> Self {
            Self {
                depth: (self.deeper().depth + MAX_HOOK_DEPTH).min(Self::ENVELOPES * MAX_HOOK_DEPTH),
                tiles: (self.tiles + u32::from(tiles)).min(Self::ENVELOPES),
                masks: if self.bends() { self.masks } else { MaskScope::default() },
                ..self
            }
        }
    }
    struct Walk<'a> {
        doc: &'a Document,
        written: WrittenArt,
        /// The keys of the placed documents whose art was looked through already, and in which envelopes.
        files: HashSet<(String, Bent)>,
        /// The symbols and patterns whose art was, each with the key of the placed document it is in,
        /// and a symbol's with the changes of the instance to its paints.
        symbols: HashSet<(Option<String>, String, String, Bent)>,
        patterns: HashSet<(Option<String>, String, Bent)>,
    }
    impl Walk<'_> {
        /// The most symbols and placed documents looked through with their transforms told apart.
        const TRANSFORMS: usize = 256;

        /// `bent`, placed by `xf` too.
        fn placed(&self, bent: Bent, xf: Affine) -> Bent {
            let placed = bent.placed(xf);
            if self.symbols.len() + self.files.len() < Self::TRANSFORMS { placed } else { placed.settled() }
        }

        /// The art of the symbol named `name` as instance `n` paints it.
        fn symbol(&mut self, name: &str, n: &Node, bent: Bent, within: Within) -> bool {
            let doc = within.map_or(self.doc, |(_, read)| read);
            let extras = n.extras();
            let changed = format!("{:?}{}", extras.symbol_overrides, extras.repeater_color.is_some());
            // The parts between 9-slice guides are each scaled by their own factors.
            let bent = if doc.symbol_nine_slice(name).is_some() { bent.varied() } else { bent };
            bent.depth > 0
                && self.symbols.insert((within.map(|(p, _)| p.key.clone()), name.to_owned(), changed, bent))
                && doc
                    .symbols
                    .iter()
                    .find(|s| s.name == name)
                    .is_some_and(|s| self.holds(&symbol_overrides::instance_art(&s.art, n), false, bent.deeper(), within))
        }

        /// The tiles of the pattern named `name`, placed by `xf`.
        fn pattern(&mut self, name: &str, xf: Affine, bent: Bent, within: Within) -> bool {
            let bent = bent.settled().placed(xf).settled();
            let doc = within.map_or(self.doc, |(_, read)| read);
            let inner = Bent { tiles: bent.tiles.saturating_sub(1), ..bent.deeper() };
            self.patterns.insert((within.map(|(p, _)| p.key.clone()), name.to_owned(), bent))
                && doc.pattern(name).is_some_and(|p| {
                    p.art.iter().any(|art| (art.visible || self.written.hidden) && !art.is_template() && self.holds(art, false, inner, within))
                })
        }

        /// `shown`: `n` is in a blend, whose steps can show members that are hidden or at 0% opacity.
        fn holds(&mut self, n: &Node, shown: bool, bent: Bent, within: Within) -> bool {
            if !(shown || self.written.clear || n.opacity > 0.0) {
                return false;
            }
            let bent = Bent { masks: bent.masks.at(n), ..bent };
            let doc = within.map_or(self.doc, |(_, read)| read);
            // A Repeat that makes no copies draws nothing of its source either.
            if matches!(n.kind, NodeKind::Repeat(_)) && !bent.makes_copies(n, doc) {
                return false;
            }
            let distorted = is_distorted_repeater(n);
            // Only an envelope evaluates the live objects in it as it is expanded itself.
            if !self.written.nested && !bent.bends() && !matches!(n.kind, NodeKind::Envelope { .. }) {
                return distorted;
            }
            let of_kind = match &n.kind {
                NodeKind::PlacedDocument(p) => {
                    let p = within.map_or_else(|| (**p).clone(), |(outer, _)| p.within(outer));
                    p.art_read(Some(self.doc)).0.is_some_and(|read| {
                        let bent = p.art_xf(read.frame).map_or(bent, |xf| self.placed(bent, xf));
                        self.files.insert((p.key.clone(), bent)) && self.holds(&read.art, false, bent, Some((&p, &read.doc)))
                    })
                }
                NodeKind::SymbolInstance { symbol, xf } => self.symbol(symbol, n, self.placed(bent, *xf), within),
                _ => distorted,
            };
            let blend = matches!(n.kind, NodeKind::Blend { .. }) || (shown && matches!(n.kind, NodeKind::Group { .. }));
            let hidden = blend || self.written.hidden;
            let inner = match &n.kind {
                NodeKind::Envelope { options, .. } => bent.in_envelope(options.patterns()).settled(),
                NodeKind::Repeat(r) if r.shears_copies() => bent.deeper().varied(),
                NodeKind::Repeat(_) => bent.deeper().settled(),
                // The steps between two transforms can be sheared, whatever the keys are.
                NodeKind::Blend { .. } => bent.deeper().varied(),
                NodeKind::Intertwine { .. } => bent.deeper().settled(),
                _ => bent,
            };
            let (runs, type_path) = match &n.kind {
                NodeKind::Text(t) => (t.runs.as_slice(), t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice())),
                _ => (&[][..], &[][..]),
            };
            let rows = n.appearance.items.iter().chain(type_path);
            let is_text = matches!(n.kind, NodeKind::Text(_));
            let stays_a_stroke = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if is_text || s.brush.is_some());
            // Type scaled unevenly or sheared has its characters' strokes as fills of their outlines.
            let filled_strokes = matches!(&n.kind, NodeKind::Text(t) if bent.placed(t.xf).scale != Scale::Even);
            let characters =
                runs.iter().flat_map(|r| [Some(&r.style.fill), (filled_strokes && r.style.stroke_width > 0.0).then_some(&r.style.stroke)]).flatten();
            // A Repeater's copies leave its boundary out, and a clipped one's clip path is unpainted.
            let (members, clip) = match &n.kind {
                NodeKind::Repeat(r) => {
                    let clipped = matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(g) if g.clipped);
                    // The paints of the copies matter only where their patterns are bent.
                    let repeated = if bent.tiles > 0 { r.repeated_as_painted() } else { Cow::Borrowed(r.repeated()) };
                    (repeated, r.boundary().filter(|_| clipped))
                }
                _ => (Cow::Borrowed(n.children().map_or(&[][..], Vec::as_slice)), None),
            };
            let mut masks =
                std::iter::once(n).chain(clip.map(|c| &**c)).filter_map(|n| n.extras().mask.as_ref()).filter(|m| bent.masks.moves(m) && !m.disabled);
            let in_mask = Bent { masks: bent.masks.mask_art(), ..bent };
            of_kind
                || members.iter().any(|c| (c.visible || hidden) && !c.is_template() && self.holds(c, blend, inner, within))
                || (bent.depth > 0
                    && bent.tiles > 0
                    && rows
                        .filter(|i| paints(i) && i.opacity() > 0.0 && !stays_a_stroke(i))
                        .map(AppearanceItem::paint)
                        .chain(characters)
                        .any(|paint| matches!(paint, Paint::Pattern { pattern, xf } if self.pattern(pattern, *xf, bent, within))))
                || (bent.bends() && self.written.masks && masks.any(|m| self.holds(&m.art, false, in_mask, within)))
        }
    }
    let walk = &mut Walk { doc, written, files: HashSet::new(), symbols: HashSet::new(), patterns: HashSet::new() };
    walk.holds(n, false, Bent::default(), None)
}

/// Where the copies of distorted Repeaters are in the expanded art of a live object
/// ([`expand_with_undistorted_copies`]), for a writer that can leave part of the art out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndistortedCopies {
    /// There are none.
    None,
    /// In its groups that [`is_undistorted_group`] tells.
    Groups,
    /// Anywhere in the art: the object is a distorted Repeater.
    All,
}

/// Live object `n` expanded for a writer that draws it under `placed`
/// ([`crate::expand_live_deep_placed`]), and where that art has the copies of distorted Repeaters.
/// The copies that the expansion had no room for are not in it.
pub fn expand_with_undistorted_copies(doc: &Document, n: &Node, written: WrittenArt, placed: Affine) -> (Node, UndistortedCopies) {
    fn in_groups(n: &Node, written: WrittenArt) -> bool {
        (written.hidden || n.visible)
            && (written.clear || n.opacity > 0.0)
            && (is_undistorted_group(n)
                || n.children().is_some_and(|c| c.iter().any(|c| in_groups(c, written)))
                || (written.masks && n.extras().mask.as_ref().is_some_and(|m| in_groups(&symbol_overrides::root_shown(&m.art), written))))
    }
    let art = crate::live::expand_live_deep_marked(doc, n, placed);
    let copies = if is_undistorted_group(&art) {
        UndistortedCopies::All
    } else if art.children().is_some_and(|c| c.iter().any(|c| in_groups(c, written))) {
        UndistortedCopies::Groups
    } else {
        UndistortedCopies::None
    };
    (art, copies)
}

/// Whether `n`, in the art of [`expand_with_undistorted_copies`], is the group of a distorted
/// Repeater's copies, which still carries the boundary's effects.
pub fn is_undistorted_group(n: &Node) -> bool {
    n.extras().repeater_copies && matches!(n.kind, NodeKind::Group { .. })
}

/// Runs `f` with the distorted Repeaters of each bake in it sharing at most `limit` generated
/// objects, for tests of what a writer does with the ones that do not fit.
#[doc(hidden)]
pub fn with_repeater_allowance<T>(limit: usize, f: impl FnOnce() -> T) -> T {
    within_allowance(limit, f).0
}

/// [`with_repeater_allowance`], with what is left of `limit`.
fn within_allowance<T>(limit: usize, f: impl FnOnce() -> T) -> (T, usize) {
    struct Outer(Option<usize>);
    impl Drop for Outer {
        fn drop(&mut self) {
            REPEATER_LEFT.with(|c| c.set(self.0));
        }
    }
    let _outer = Outer(REPEATER_LEFT.with(|c| c.replace(Some(limit))));
    let out = f();
    (out, REPEATER_LEFT.with(|c| c.get()).unwrap_or_default())
}

/// Distorted Repeater `n` as Expand makes it, baked: its copies in the group that carries the
/// boundary's effects, followed by the Repeater's own, with its attributes, and the knockout
/// between the copies off, as the canvas draws them. Writers expand a Repeater without the
/// boundary's effects. `None` for other objects and inside an object the export leaves out
/// ([`UNWRITTEN`]).
fn bake_distorted_repeater(d: &mut Document, n: &Node) -> Option<Node> {
    if !is_distorted_repeater(n) || UNWRITTEN.with(std::cell::Cell::get) {
        return None;
    }
    let mut m = crate::expanded_live_group(Some(d), n);
    m.appearance.effects.extend(n.appearance.effects.iter().cloned());
    m.extras_mut().attrs = n.extras().attrs.clone();
    m.knockout = Knockout::Off;
    Some(bake_node(d, &m).unwrap_or(m))
}

/// `bake` run for a distorted Repeater, with the objects it generates, the live objects in the
/// copies included, charged to [`REPEATER_LEFT`]. `None` when they do not fit there; the Repeater
/// then stays as it is.
fn charged_to_repeaters(bake: impl FnOnce() -> Option<Node>) -> Option<Node> {
    let _budget = RepeaterBudget::enter();
    let mut left = REPEATER_LEFT.with(std::cell::Cell::get).unwrap_or_default();
    let _inside = InRepeater::enter();
    let baked = vectorcraft_doc::live::with_placement_work(&mut left, || {
        let m = bake();
        let used = m.as_ref().map_or(0, Node::count_with_masks);
        (m, used)
    });
    REPEATER_LEFT.with(|c| c.set(Some(left)));
    baked.and_then(|(m, _)| m)
}

/// `f` run for an object one level deeper ([`LEVEL`]) than the one being baked.
fn one_deeper<T>(f: impl FnOnce() -> T) -> T {
    LEVEL.with(|c| c.set(c.get() + 1));
    let out = f();
    LEVEL.with(|c| c.set(c.get().saturating_sub(1)));
    out
}

/// The symbols whose instances [`bake_document_placing_symbols`] replaces by their placed art, and
/// how that art is placed through 9-slice guides.
struct Placing {
    /// The names of the symbols whose art draws something that baking changes, directly or through
    /// the instances of other such symbols in it ([`drawn_symbols`]).
    symbols: HashSet<String>,
    /// The ids of the objects in the art of the document's symbols ([`own_piece_ids`]).
    symbol_ids: HashSet<NodeId>,
    /// Whether 9-slice cells are clipped ([`Document::place_symbol_art`]) or not
    /// ([`Document::place_symbol_art_unclipped`]).
    clip_slices: bool,
    /// Most objects the baked art of all placed instances may hold together:
    /// [`vectorcraft_doc::MAX_SYMBOL_NODES`] for an export.
    most_nodes: u64,
    /// How deep the document's symbols and patterns draw, for the instances and pattern paints
    /// left in placed art.
    heights: vectorcraft_doc::depth::DrawnHeights,
    /// The hidden layers and layers that do not print that the export writes, and whether it writes
    /// the art of masks and tiles.
    layers: WrittenLayers,
    /// The art of the opacity masks baked so far ([`baked_mask_art`]).
    masks: std::cell::RefCell<HashMap<MaskKey, BakedMask>>,
}

/// The address of a mask's art, how many symbol instances deep it is baked ([`INSTANCE_DEPTH`]), and
/// whether that is in the copies of a distorted Repeater ([`IN_REPEATER`]).
type MaskKey = (usize, usize, bool);

/// The art of an opacity mask that [`baked_mask_art`] baked, for the other objects with that mask.
struct BakedMask {
    /// The art before it was baked, kept so that its address stays its own.
    _source: Arc<Node>,
    /// The art baked, `None` when baking leaves it as it is.
    art: Option<Arc<Node>>,
    /// How deep the art was baked ([`LEVEL`]).
    level: usize,
    /// The objects placed for the symbol instances in it ([`PLACED_NODES`]).
    placed: u64,
    /// What its distorted Repeaters generated ([`REPEATER_LEFT`]).
    generated: usize,
}

/// The layers and objects an exporter writes besides the shown, printing ones, and whether it writes
/// the art of masks and tiles ([`bake_document_placing_symbols`]). Template layers are never written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WrittenLayers {
    /// Hidden layers (written turned off, as PDF layers and DXF write them).
    pub hidden: bool,
    /// Layers that do not print.
    pub non_printing: bool,
    /// Hidden objects other than layers (written hidden, as SVG writes them when it keeps hidden
    /// layers).
    pub hidden_objects: bool,
    /// The art of opacity masks, whose live effects are baked then. An export that leaves masks out
    /// does not spend what distorted Repeaters may generate on them. The symbol instances in masks
    /// are placed either way.
    pub masks: bool,
    /// The art of pattern tiles, baked then for the patterns that the written art uses.
    pub tiles: bool,
}

/// Does the export leave `n` and everything in it out, while [`bake_document_placing_symbols`]
/// bakes? A template layer, and a hidden object other than a layer, a hidden layer or a layer
/// that does not print when the export leaves those out ([`WrittenLayers`]). A hidden object in a
/// blend does not count ([`IN_BLEND`]): the export writes the blend's steps, which can show it.
fn unwritten(n: &Node) -> bool {
    PLACING.with(|p| {
        p.borrow().as_ref().is_some_and(|p| match n.kind {
            NodeKind::Layer { template, printable, .. } => template || !(printable || p.layers.non_printing) || !(n.visible || p.layers.hidden),
            _ => !(n.visible || p.layers.hidden_objects || IN_BLEND.with(|c| c.get())),
        })
    })
}

/// Can `baked`, the baked art of a placed instance, take the instance's place [`LEVEL`] deep,
/// when the art placed for the export so far holds `spent` objects and the art baked for
/// instances left as they are holds `dropped` ([`DROPPED_NODES`])? `Some` with the
/// objects placed then, when its objects (opacity masks' art included) fit with those within
/// [`Placing::most_nodes`] and nothing in it, the symbols and patterns it uses included, draws
/// deeper than [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`].
fn placed_fits(baked: &Node, spent: u64, dropped: u64) -> Option<u64> {
    PLACING.with(|p| {
        let p = p.borrow();
        let p = p.as_ref()?;
        let spent = spent.saturating_add(baked.count_with_masks() as u64);
        let deepest = p.heights.deepest(baked, LEVEL.with(|c| c.get()));
        (spent.saturating_add(dropped) <= p.most_nodes && deepest <= vectorcraft_doc::depth::MAX_DRAWN_DEPTH).then_some(spent)
    })
}

/// The names of the symbols of `d` whose art needs baking ([`needs_bake`], and with `masks` in the
/// art of its enabled opacity masks too), and of those whose art holds an instance of one of them at
/// any depth, in the art of enabled opacity masks too.
fn drawn_symbols(d: &Document, masks: bool) -> HashSet<String> {
    fn live_mask(n: &Node) -> bool {
        n.extras().mask.as_ref().is_some_and(|m| !m.disabled && (needs_bake(&m.art) || live_mask(&m.art)))
            || n.children().is_some_and(|ch| ch.iter().any(|c| live_mask(c)))
    }
    fn used(n: &Node, names: &mut Vec<String>) {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            names.push(symbol.clone());
        }
        if let Some(m) = n.extras().mask.as_ref().filter(|m| !m.disabled) {
            used(&m.art, names);
        }
        for c in n.children().into_iter().flatten() {
            used(c, names);
        }
    }
    let mut out: HashSet<String> = d.symbols.iter().filter(|s| needs_bake(&s.art) || (masks && live_mask(&s.art))).map(|s| s.name.clone()).collect();
    if out.is_empty() {
        return out;
    }
    let uses: Vec<(&str, Vec<String>)> = d
        .symbols
        .iter()
        .filter(|s| !out.contains(&s.name))
        .map(|s| {
            let mut names = vec![];
            used(&s.art, &mut names);
            (s.name.as_str(), names)
        })
        .collect();
    loop {
        let before = out.len();
        for (name, names) in &uses {
            if !out.contains(*name) && names.iter().any(|x| out.contains(x)) {
                out.insert((*name).to_string());
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Does `n`'s subtree hold what only [`bake_document_placing_symbols`] bakes: an instance of a symbol
/// that it replaces by its placed art, in the art of enabled opacity masks too, or, when the export
/// writes masks, such a mask whose art needs baking? False outside it, and for objects the export
/// does not write ([`unwritten`]).
fn holds_export_art(n: &Node) -> bool {
    PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| !UNWRITTEN.with(|c| c.get()) && p.bakes_in(n, true)))
}

/// [`holds_export_art`] in the members of `n` and as an instance, its own opacity mask left out (the
/// art of the masks inside `n` is looked into).
fn holds_export_art_in_members(n: &Node) -> bool {
    PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| !UNWRITTEN.with(|c| c.get()) && p.bakes_in(n, false)))
}

/// Does [`bake_document_placing_symbols`] bake the art of `n`'s own opacity mask? False outside it.
fn bakes_own_mask(n: &Node) -> bool {
    PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| !UNWRITTEN.with(|c| c.get()) && !unwritten(n) && p.bakes_mask(n)))
}

impl Placing {
    /// [`holds_export_art`] in a written object, with `n`'s own opacity mask left out unless
    /// `own_mask`.
    fn bakes_in(&self, n: &Node, own_mask: bool) -> bool {
        (!self.symbols.is_empty() || self.layers.masks)
            && !unwritten(n)
            && (matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.symbols.contains(symbol))
                || (own_mask && self.bakes_mask(n))
                || n.children().is_some_and(|ch| for_members(n, || ch.iter().any(|c| self.bakes_in(c, true)))))
    }

    /// Is the art of `n`'s opacity mask baked? A disabled mask and a ruler guide's mask are not. The
    /// root of a mask's art is drawn even when it is hidden.
    fn bakes_mask(&self, n: &Node) -> bool {
        let baked = |art: &Node| (self.layers.masks && !unwritten(art) && needs_bake(art)) || self.bakes_in(art, true);
        !n.is_ruler_guide()
            && n.extras().mask.as_ref().is_some_and(|m| !m.disabled && with_blend(false, || baked(&symbol_overrides::root_shown(&m.art))))
    }

    /// The art baked for `key` before, for one more object with that mask, with the objects placed
    /// and generated for it counted again: `Some(None)` when baking leaves it as it is. `None` when
    /// it has not been baked, or the counts have no room for it, or it was baked less deep than here
    /// with symbol art placed in it, which could draw too deep here.
    fn mask_again(&self, key: MaskKey) -> Option<Option<Arc<Node>>> {
        let masks = self.masks.borrow();
        let m = masks.get(&key)?;
        let placed = PLACED_NODES.with(|c| c.get()).saturating_add(m.placed);
        if m.placed > 0 && (m.level < LEVEL.with(|c| c.get()) || placed.saturating_add(DROPPED_NODES.with(|c| c.get())) > self.most_nodes) {
            return None;
        }
        let left = REPEATER_LEFT.with(|c| c.get()).unwrap_or_default().checked_sub(m.generated)?;
        PLACED_NODES.with(|c| c.set(placed));
        REPEATER_LEFT.with(|c| c.set(c.get().map(|_| left)));
        Some(m.art.clone())
    }
}

/// `art`, the art of an opacity mask, baked (`None` = unchanged). Objects that share a mask, as the
/// parts a clipping path paints do, share the baked art, so writers still tell that they share it
/// ([`vectorcraft_doc::OpacityMask::shared_by`]) and masks nested in one another are not baked for
/// each part again. Art baked with an instance left out for its size or depth is not kept. A hidden
/// root is baked as the shown one that a mask draws, and stays hidden.
fn baked_mask_art(d: &mut Document, art: &Arc<Node>) -> Option<Arc<Node>> {
    let placing = PLACING.with(|p| p.borrow().clone())?;
    let key = (Arc::as_ptr(art) as usize, INSTANCE_DEPTH.with(|c| c.get()), IN_REPEATER.with(|c| c.get()));
    if let Some(baked) = placing.mask_again(key) {
        return baked;
    }
    let counts = || (PLACED_NODES.with(|c| c.get()), LEFT_OUT.with(|c| c.get()), REPEATER_LEFT.with(|c| c.get()).unwrap_or_default());
    let (placed, left_out, left) = counts();
    let baked = with_blend(false, || bake_node(d, &symbol_overrides::root_shown(art))).map(|baked| Arc::new(Node { visible: art.visible, ..baked }));
    let after = counts();
    if after.1 == left_out {
        let kept = BakedMask {
            _source: art.clone(),
            art: baked.clone(),
            level: LEVEL.with(|c| c.get()),
            placed: after.0.saturating_sub(placed),
            generated: left.saturating_sub(after.2),
        };
        placing.masks.borrow_mut().insert(key, kept);
    }
    baked
}

/// The patterns of `d` whose tiles [`bake_document_placing_symbols`] bakes, each by its place in the
/// document with how deep its tiles draw: those that the written art uses and whose art needs it,
/// when the export writes tiles.
fn tiles_to_bake(d: &Document) -> Vec<(usize, usize)> {
    let Some(layers) = PLACING.with(|p| p.borrow().as_ref().map(|p| p.layers)).filter(|l| l.tiles) else { return vec![] };
    let mut seen = HashSet::new();
    // The first of two patterns of one name is the one drawn.
    let first = d.patterns.iter().enumerate().filter(|(_, p)| seen.insert(p.name.as_str()));
    let live: Vec<(usize, &str)> =
        first.filter(|(_, p)| p.art.iter().any(|n| needs_bake(n) || holds_export_art(n))).map(|(i, p)| (i, p.name.as_str())).collect();
    if live.is_empty() {
        return vec![];
    }
    let levels = drawn_levels(d, layers.masks);
    live.into_iter().filter_map(|(i, name)| Some((i, *levels.get(&(true, name))?))).collect()
}

/// How deep the art of the symbols (`false`) and patterns (`true`) of `d` that its written art uses
/// draws, at the deepest use of each, up to [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`]. `masks`:
/// whether the art of enabled opacity masks is written. The art of brushes is stored outside the
/// document's trees, where any text can be such a name: those count as used
/// [`vectorcraft_doc::depth::MAX_DEPTH`] deep.
fn drawn_levels<'a>(d: &'a Document, masks: bool) -> HashMap<(bool, &'a str), usize> {
    use vectorcraft_doc::depth::{MAX_DEPTH, MAX_DRAWN_DEPTH};
    use vectorcraft_doc::swatches::{node_paints, override_paints};
    /// Whether an object is drawn when it is hidden.
    #[derive(Clone, Copy, PartialEq)]
    enum Hidden {
        LeftOut,
        /// The root of a symbol's art and of a mask's is.
        Root,
        /// So is what a blend holds: its steps can show it.
        InBlend,
    }
    // What is left to look at, with how deep it draws. Art is looked at again only when it draws
    // deeper.
    type Left<'a> = Vec<(&'a Node, usize, Hidden)>;
    let mut arts: HashMap<(bool, &str), &[Arc<Node>]> = HashMap::new();
    for s in &d.symbols {
        arts.entry((false, s.name.as_str())).or_insert(std::slice::from_ref(&s.art));
    }
    for p in &d.patterns {
        arts.entry((true, p.name.as_str())).or_insert(&p.art);
    }
    let mut stack: Left<'a> = d.layers.iter().map(|l| (&**l, 1, Hidden::LeftOut)).collect();
    let mut levels: HashMap<(bool, &'a str), usize> = HashMap::new();
    let mut drawn = |stack: &mut Left<'a>, pattern: bool, name: &'a str, level: usize| {
        if level > MAX_DRAWN_DEPTH || levels.get(&(pattern, name)).is_some_and(|deepest| *deepest >= level) {
            return;
        }
        if let Some(art) = arts.get(&(pattern, name)) {
            levels.insert((pattern, name), level);
            let hidden = if pattern { Hidden::LeftOut } else { Hidden::Root };
            stack.extend(art.iter().map(|n| (&**n, level, hidden)));
        }
    };
    let mut values: Vec<&serde_json::Value> = d.unknown.values().collect();
    while let Some(v) = values.pop() {
        match v {
            serde_json::Value::String(name) => [false, true].into_iter().for_each(|pattern| drawn(&mut stack, pattern, name.as_str(), MAX_DEPTH)),
            serde_json::Value::Array(a) => values.extend(a),
            serde_json::Value::Object(o) => values.extend(o.values()),
            _ => {}
        }
    }
    let mut masked: HashMap<*const Node, usize> = HashMap::new();
    while let Some((n, level, hidden)) = stack.pop() {
        if n.is_ruler_guide() || (hidden == Hidden::LeftOut && unwritten(n)) {
            continue;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            drawn(&mut stack, false, symbol.as_str(), level + 1);
        }
        if let NodeKind::Text(t) = &n.kind {
            t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| drawn(&mut stack, false, i.symbol.as_str(), level + 1));
        }
        let members = if hidden == Hidden::InBlend || matches!(n.kind, NodeKind::Blend { .. }) { Hidden::InBlend } else { Hidden::LeftOut };
        // Hidden fills and strokes and strokes without a width are not written, except that the steps
        // of a blend can show them. The object's own fills and strokes come first in `node_paints`.
        let items = &n.appearance.items;
        let written = |i: usize| members == Hidden::InBlend || items.get(i).is_none_or(paints);
        let own = node_paints(n).enumerate().filter(|(i, _)| written(*i)).map(|(_, paint)| paint);
        for paint in own.chain(override_paints(n)) {
            if let Paint::Pattern { pattern, .. } = paint {
                drawn(&mut stack, true, pattern.as_str(), level + 1);
            }
        }
        // A Repeater's copies leave its boundary out, and a clipped one's clip path is unpainted.
        let (children, clip) = match &n.kind {
            NodeKind::Repeat(r) => {
                let clipped = matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(g) if g.clipped);
                (r.repeated(), r.boundary().filter(|_| clipped))
            }
            _ => (n.children().map_or(&[][..], Vec::as_slice), None),
        };
        stack.extend(children.iter().map(|c| (&**c, level + 1, members)));
        // Objects can share a mask, also inside one they share.
        for (n, level) in std::iter::once((n, level + 1)).chain(clip.map(|c| (&**c, level + 2))) {
            let Some(m) = n.extras().mask.as_ref().filter(|m| masks && !m.disabled) else { continue };
            let deepest = masked.entry(Arc::as_ptr(&m.art)).or_default();
            if level > *deepest {
                *deepest = level;
                stack.push((&*m.art, level, Hidden::Root));
            }
        }
    }
    levels
}

/// Symbol instance `n`, while [`bake_document_placing_symbols`] bakes and its symbol is one it
/// places, as the art it draws: the symbol's art with the instance's own appearance changes and
/// its stain ([`vectorcraft_doc::symbol_overrides::instance_art`]), placed by the instance as the exporters
/// place it, in a group with the instance's id, name, visibility, transparency, opacity mask,
/// raster effects and attributes (its URL among them). The art is placed before its effects are baked, as the canvas draws it, so an
/// instance that scales its art does not scale what its effects do. `None` for other objects,
/// for instances the export does not write ([`unwritten`], hidden or inside such an object), for
/// instances nested [`vectorcraft_doc::depth::MAX_DEPTH`] deep in such art, and when the art
/// as placed, before its effects are baked, would already take the art placed for the export,
/// with the art baked for instances left as they are ([`DROPPED_NODES`]), past
/// [`Placing::most_nodes`]; those instances stay as they are. `Some` with the objects in the art
/// as placed, before its effects are baked. [`bake_node`] checks the baked art with
/// [`placed_fits`].
fn placed_symbol_art(d: &Document, n: &Node) -> Option<(Node, u64)> {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    let (clip, most_nodes) = PLACING.with(|p| p.borrow().as_ref().filter(|p| p.symbols.contains(symbol)).map(|p| (p.clip_slices, p.most_nodes)))?;
    if INSTANCE_DEPTH.with(|c| c.get()) >= vectorcraft_doc::depth::MAX_DEPTH || UNWRITTEN.with(|c| c.get()) || unwritten(n) {
        return None;
    }
    let sym = d.symbols.iter().find(|s| s.name == *symbol)?;
    let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
    let most = match d.symbol_slice_map(symbol, *xf) {
        Some(m) if clip => m.most_placed(&art, d),
        Some(m) => m.most_placed_unclipped(&art, d),
        None => art.count_with_masks() as u64,
    };
    if PLACED_NODES.with(|c| c.get()).saturating_add(DROPPED_NODES.with(|c| c.get())).saturating_add(most) > most_nodes {
        LEFT_OUT.with(|c| c.set(c.get() + 1));
        return None;
    }
    let placed = if clip { d.place_symbol_art(symbol, &art, *xf) } else { d.place_symbol_art_unclipped(symbol, &art, *xf) }?;
    let mut g = dressed(Node::group(n.id, vec![Arc::new(placed)]), n);
    g.extras_mut().attrs = n.extras().attrs.clone();
    Some((g, most))
}

/// During export preparation, track a fallback with the geometry it produced.
fn capture_baked_lobes<T>(bake: impl FnOnce() -> T) -> (T, bool) {
    use crate::stroke::{tracks_baked_lobe_fallbacks, with_lobe_fallback, without_lobe_fallback};

    if tracks_baked_lobe_fallbacks() { without_lobe_fallback(|| with_lobe_fallback(bake)) } else { (bake(), false) }
}

/// `n` with its geometry effects evaluated (`None` = unchanged), and the art of its enabled opacity
/// mask baked one level deeper when [`bake_document_placing_symbols`] bakes that ([`bakes_own_mask`]),
/// so the mask masks with the art its effects and symbol instances draw. The art is
/// baked only while the object baked from `n` still carries `n`'s mask art; art already baked
/// with `n`'s recolored or placed form is not baked again. A ruler guide's mask stays as it is.
fn bake_node(d: &mut Document, n: &Node) -> Option<Node> {
    baked_with_lobes(|| bake_node_inner(d, n))
}

fn baked_with_lobes(bake: impl FnOnce() -> Option<Node>) -> Option<Node> {
    // A member's fallback belongs to that member, even when its parent also bakes.
    let (mut baked, fallback) = capture_baked_lobes(bake);
    if fallback && let Some(art) = &mut baked {
        art.extras_mut().baked_stroke_lobes = true;
    }
    baked
}

fn bake_node_inner(d: &mut Document, n: &Node) -> Option<Node> {
    let out = bake_object(d, n);
    let Some(mask) = n.extras().mask.as_ref().filter(|_| bakes_own_mask(n)) else {
        return out;
    };
    let changed = out.is_some();
    let mut out = out.unwrap_or_else(|| n.clone());
    let Some(slot) = out.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|s| Arc::ptr_eq(&s.art, &mask.art)) else {
        return changed.then_some(out);
    };
    let Some(art) = one_deeper(|| baked_mask_art(d, &mask.art)) else { return changed.then_some(out) };
    slot.art = art;
    Some(out)
}

/// `n` with its geometry effects evaluated (`None` = unchanged); its opacity mask is left to
/// [`bake_node`].
fn bake_object(d: &mut Document, n: &Node) -> Option<Node> {
    // Inside an object the export leaves out, effects are baked but no instance is placed.
    if !UNWRITTEN.with(|c| c.get()) && unwritten(n) {
        UNWRITTEN.with(|c| c.set(true));
        let out = bake_node(d, n);
        UNWRITTEN.with(|c| c.set(false));
        return out;
    }
    // A cancelled export leaves the rest of the document as it is: the caller drops the result.
    // A ruler guide draws nothing and stays as it is, last in its layer.
    // An object with nothing to bake but its own mask's art stays as it is here.
    if n.is_ruler_guide() || !(needs_bake(n) || holds_export_art_in_members(n)) || vectorcraft_doc::cancel::is_cancelled() {
        return None;
    }
    // A distorted Repeater is charged once, whichever of its effects is baked first below.
    if is_distorted_repeater(n) && !IN_REPEATER.with(|c| c.get()) && !UNWRITTEN.with(|c| c.get()) {
        return charged_to_repeaters(|| bake_object(d, n));
    }
    if n.type_path_shape().is_some_and(|shape| needs_bake(&shape))
        && let Some(group) = n.separate_type_path()
    {
        let mut baked = bake_node(d, &group).unwrap_or(group);
        // Separation shares the source id; keep it through evaluation for id-seeded effects.
        fresh_ids(d, &mut baked, &mut HashSet::new());
        return Some(baked);
    }
    // Colour adjustments: the object recoloured (inside it too), then baked as it is. A symbol
    // instance is a plain group of its art then, copied by its Transform effects.
    if has_adjustment(n)
        && let Some(m) = adjust_in_document(d, n, None)
    {
        let mut baked = bake_node(d, &m).unwrap_or(m);
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            own_piece_ids(d, &mut baked);
        }
        return Some(baked);
    }
    // Crop marks: the object and its marks.
    if let Some(m) = crop_marks_art(n) {
        return Some(bake_pieces(d, m));
    }
    // Vector Halftone: the object as its dots.
    if let Some(m) = crate::addons::halftone::halftone_art(d, n) {
        return Some(bake_pieces(d, m));
    }
    if let Some(m) = crate::revolve_art_drawn_in(Some(d), n).or_else(|| crate::solid_art_drawn_in(Some(d), n)) {
        let m = evaluate_container(Some(d), &m).unwrap_or(m);
        return Some(bake_pieces(d, m));
    }
    // Type, images, symbol instances and live objects: reshaped through their outlines, and so are
    // type whose own fills or strokes have geometry effects and images whose own fills or strokes
    // paint a shape ([`has_item_geometry`]), and symbol instances whose active fill or stroke has a
    // raster effect, which the fills and strokes of their art then carry
    // ([`has_instance_row_raster`]). Type that Transform effects only move and copy stays type,
    // moved to each place.
    if needs_outline(n) && (has_geometry(&n.appearance.effects) || n.projection().is_some() || has_item_geometry(n) || has_instance_row_raster(n)) {
        if let Some(m) = moved_type_group(n) {
            return Some(bake_pieces(d, m));
        }
        // A symbol instance's art as the canvas draws it: with its own appearance changes, stained
        // by its fill.
        let symbol = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                d.symbols.iter().find(|s| s.name == *symbol).map(|s| vectorcraft_doc::symbol_overrides::instance_art(&s.art, n))
            }
            _ => None,
        };
        // Instances baked inside the art of others stop at the depth limit, or once their art
        // passes the objects one export bakes that way: an instance of a symbol whose art holds
        // instances of itself is kept as it is there. The symbol's art is held in the count while
        // it bakes, so the instances inside it bake only within what is left; the art it bakes to,
        // with what its effects add, then takes its place in the count. When that art does not
        // fit, the instance stays as it is, and the art baked for it, with the art dropped for the
        // instances inside it, still counts against the instances after it.
        let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
        let nested = instance && INSTANCE_DEPTH.with(|c| c.get()) > 0;
        let before = NESTED_NODES.with(|c| c.get());
        if nested {
            let count = symbol.as_ref().map_or(0, |a| a.count() as u64);
            let spent = before.saturating_add(count);
            let dropped = NESTED_DROPPED.with(|c| c.get());
            if INSTANCE_DEPTH.with(|c| c.get()) >= vectorcraft_doc::depth::MAX_DEPTH || spent.saturating_add(dropped) > crate::SYMBOL_ART_MAX_NODES {
                LEFT_OUT.with(|c| c.set(c.get() + 1));
                return None;
            }
            NESTED_NODES.with(|c| c.set(spent));
        }
        let Some(m) = reshape(Some(d), n, symbol.as_ref()) else {
            if nested {
                NESTED_NODES.with(|c| c.set(before));
            }
            return None;
        };
        if instance {
            INSTANCE_DEPTH.with(|c| c.set(c.get() + 1));
        }
        let baked = bake_node(d, &m);
        if instance {
            INSTANCE_DEPTH.with(|c| c.set(c.get() - 1));
        }
        let mut baked = baked.unwrap_or(m);
        if nested {
            let spent = before.saturating_add(baked.count() as u64);
            if spent.saturating_add(NESTED_DROPPED.with(|c| c.get())) > crate::SYMBOL_ART_MAX_NODES {
                NESTED_NODES.with(|c| c.set(before));
                LEFT_OUT.with(|c| c.set(c.get() + 1));
                NESTED_DROPPED.with(|c| c.set(c.get().saturating_add(baked.count() as u64)));
                return None;
            }
            NESTED_NODES.with(|c| c.set(spent));
        }
        own_piece_ids(d, &mut baked);
        return Some(baked);
    }
    // Symbol instances whose art draws live effects, when the caller asks for them: the art
    // placed, then baked. When the baked art passes the export's budget, or would draw too deep
    // where the instance is, it is dropped with the art placed for the instances inside it, and
    // the instance stays as it is. While the art bakes, its objects before baking are held in
    // the budget, so the instances inside it are placed only within what is left; art baked and
    // then dropped still counts against the budget for the instances after it.
    if let Some((m, most)) = placed_symbol_art(d, n) {
        let spent = PLACED_NODES.with(|c| c.get());
        PLACED_NODES.with(|c| c.set(spent.saturating_add(most)));
        INSTANCE_DEPTH.with(|c| c.set(c.get() + 1));
        let baked = bake_node(d, &m);
        INSTANCE_DEPTH.with(|c| c.set(c.get() - 1));
        let baked = baked.unwrap_or(m);
        if let Some(now) = placed_fits(&baked, spent, DROPPED_NODES.with(|c| c.get())) {
            PLACED_NODES.with(|c| c.set(now));
            return Some(baked);
        }
        PLACED_NODES.with(|c| c.set(spent));
        LEFT_OUT.with(|c| c.set(c.get() + 1));
        DROPPED_NODES.with(|c| c.set(c.get().saturating_add(baked.count_with_masks() as u64)));
    }
    // A path whose Transform effect copies it with a gradient, or scales its strokes or moves its
    // patterns: each copy an object of its own, so its gradient fits it rather than spanning
    // every copy and its strokes and patterns can differ from the others'.
    if crate::has_transform_art(n)
        && let Some(m) = reshape(Some(d), n, None)
    {
        return Some(bake_pieces(d, m));
    }
    // Groups and layers: Pathfinder, geometry effects and their own fills and strokes (type that
    // Transform effects only move stays type). The new pieces (results, outlines, copies, the
    // fills' and strokes' art) get ids of their own.
    let (keeping_type, incomplete) = crate::trial_effects(|| container_keeping_type(d, n));
    if incomplete && keeping_type.is_some() {
        crate::note_incomplete_effect();
    }
    if let Some(m) = keeping_type.or_else(|| evaluate_container(Some(d), n)) {
        return Some(bake_pieces(d, m));
    }
    if let Some(m) = bake_distorted_repeater(d, n) {
        return Some(m);
    }
    if let Some(ch) = n.children() {
        if matches!(n.kind, NodeKind::Compound { .. })
            && (has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| has_geometry(item_effects(i))))
        {
            return bake_leaf(d, n);
        }
        if let Some(m) = clip_group_with_type_clip(d, n) {
            return Some(m);
        }
        if let Some(m) = region_and_paint(n) {
            return Some(bake_pieces(d, m));
        }
        let mut m = n.clone();
        // A clipping path takes the geometry effects in it as the canvas clips by it, those of a
        // compound path's paths before the compound path's own ([`crate::clip::with_clip_effects_applied`]);
        // the pieces it is made of then get ids of their own.
        let clip = usize::from(n.clips());
        let baked: Vec<Arc<Node>> = ch
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let baked = if i < clip {
                    baked_with_lobes(|| {
                        let a = crate::clip::with_clip_effects_applied(c)?;
                        let mut a = one_deeper(|| bake_node(d, &a)).unwrap_or(a);
                        fresh_ids(d, &mut a, &mut std::collections::HashSet::new());
                        Some(a)
                    })
                } else {
                    None
                };
                baked.or_else(|| for_members(n, || one_deeper(|| bake_node(d, c)))).map_or_else(|| c.clone(), Arc::new)
            })
            .collect();
        if let Some(ch) = m.children_mut() {
            *ch = baked;
        }
        return Some(m);
    }
    bake_leaf(d, n)
}

/// Clip group or clipping layer `n` whose clipping path is type with geometry effects (its own, its
/// fills' or strokes', its frame's, or a perspective), baked as the canvas draws it: the type becomes a
/// clipping path of the region the canvas clips to ([`crate::clip_outline`]). Frame artwork paints
/// once behind that clip. The character fills (with their
/// effects baked) paint behind the clipped art inside the clip, and its strokes paint over it
/// outside the clip, in a group that `n` becomes with its clip group inside ([`Node::clip_paint`]).
/// The other members are baked as usual, with ruler guides kept last outside the glyph clip.
/// An empty glyph region keeps only frame artwork and guides. `None` when no baking applies.
fn clip_group_with_type_clip(d: &mut Document, n: &Node) -> Option<Node> {
    let (first, rest) = n.children()?.split_first()?;
    if !n.clips()
        || !matches!(first.kind, NodeKind::Text(_))
        || !(has_geometry(&first.appearance.effects)
            || first.projection().is_some()
            || has_item_geometry(first)
            || first.type_path_shape().is_some_and(|frame| needs_bake(&frame)))
    {
        return None;
    }
    let Some(clip) = clip_region_path(first) else {
        let separated = crate::separate_type_clip(n)?;
        let mut baked = bake_node(d, &separated).unwrap_or(separated);
        fresh_ids(d, &mut baked, &mut std::collections::HashSet::new());
        return Some(baked);
    };
    let mut paint = first.clip_paint();
    keep_stroke_link(&mut paint.stroke, paint.fill.is_some());
    // The type's fills and strokes as art: baked with the type's id, as the renderer draws them,
    // then given ids of their own.
    let mut seen = std::collections::HashSet::from([n.id, first.id]);
    let mut art = |d: &mut Document, part: Option<Node>| {
        part.map(|p| {
            let mut a = bake_node(d, &p).unwrap_or(p);
            fresh_ids(d, &mut a, &mut seen);
            Arc::new(a)
        })
    };
    let background = art(d, paint.background);
    let fill = art(d, paint.fill);
    let stroke = art(d, paint.stroke);
    let mut members: Vec<Arc<Node>> =
        std::iter::once(Arc::new(clip)).chain(fill).chain(rest.iter().map(|c| bake_node(d, c).map(Arc::new).unwrap_or_else(|| c.clone()))).collect();
    let mut m = n.clone();
    if background.is_none() && stroke.is_none() {
        if let Some(ch) = m.children_mut() {
            *ch = members;
        }
        return Some(m);
    }
    // Keep guides at the outer level after frame artwork, the glyph clip and character strokes.
    let guides = members.split_off(Node::guide_run_start(&members));
    let mut inner = Node::new(d.alloc_id(), NodeKind::Group { children: members, clip: true });
    knockout_inside(&mut m, &mut inner);
    match &mut m.kind {
        NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } => {
            *children = background.into_iter().chain(std::iter::once(Arc::new(inner))).chain(stroke).chain(guides).collect();
            *clip = false;
        }
        _ => return None,
    }
    Some(m)
}

/// Clip group or clipping layer `n` whose clipping path draws art that is not part of the region it
/// clips to ([`crate::clip::clip_draws_art`]), with a clipping path of that region alone and what
/// the clipping path paints as art, its effects still live ([`crate::reshape::separate_clip`]).
/// `None` for any other object.
fn region_and_paint(n: &Node) -> Option<Node> {
    let first = n.children().filter(|_| n.clips())?.first()?;
    if crate::clip::clip_draws_art(first) { crate::reshape::separate_clip(n) } else { None }
}

/// `m`, art evaluated from an object, with its children baked and then given ids of their own (the
/// pieces copied from the source keep the source's ids until then). The pieces are baked with the
/// ids the renderer draws them with: Random in a Transform effect takes its seed from the id. When
/// `m` clips, its clipping path, unless it is type, first takes the geometry effects in it as the
/// canvas clips by it ([`crate::clip::with_clip_effects_applied`]), and one that draws art outside
/// its region is separated from that art ([`region_and_paint`]).
fn bake_pieces(d: &mut Document, mut m: Node) -> Node {
    if let Some(separated) = region_and_paint(&m) {
        m = separated;
    }
    let mut seen = std::collections::HashSet::from([m.id]);
    let clip = usize::from(m.clips() && !m.children().and_then(|ch| ch.first()).is_some_and(|c| matches!(c.kind, NodeKind::Text(_))));
    let children = m.children().cloned().unwrap_or_default();
    let children = children
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            let c = (i < clip).then(|| crate::clip::with_clip_effects_applied(&c)).flatten().unwrap_or_else(|| Arc::unwrap_or_clone(c));
            let mut c = one_deeper(|| bake_node(d, &c)).unwrap_or(c);
            fresh_ids(d, &mut c, &mut seen);
            Arc::new(c)
        })
        .collect();
    if let Some(ch) = m.children_mut() {
        *ch = children;
    }
    m
}

/// Give `n` and its descendants a new id wherever one was already `seen` (the pieces evaluated art
/// copies from its source keep ids of their own).
pub fn fresh_ids(d: &mut Document, n: &mut Node, seen: &mut std::collections::HashSet<vectorcraft_doc::NodeId>) {
    fresh_ids_with(d, n, seen, None, &mut |_, _| {});
}

/// Give duplicated nodes new IDs and report each reassignment. With `masks`, the nodes in opacity
/// mask art whose IDs it lists get new IDs too. Other mask art keeps its IDs, which seed its random
/// Transform effects.
pub fn fresh_ids_with(
    d: &mut Document,
    n: &mut Node,
    seen: &mut std::collections::HashSet<vectorcraft_doc::NodeId>,
    masks: Option<&std::collections::HashSet<vectorcraft_doc::NodeId>>,
    renamed: &mut impl FnMut(vectorcraft_doc::NodeId, vectorcraft_doc::NodeId),
) {
    fresh_ids_in(d, n, seen, &HashSet::new(), masks, false, renamed);
}

/// While [`bake_document_placing_symbols`] bakes, gives the pieces of `art`, baked from an object
/// drawn through its outlines ([`needs_outline`]), ids of their own, so a writer that finds an
/// object's name by its id writes it on `art` alone. `art` keeps the object's id. Art of the
/// document's symbols keeps the ids it has there, which writers tell it by. Other bakes leave the
/// ids as they are: flattening finds the colorized images it keeps by their ids.
fn own_piece_ids(d: &mut Document, art: &mut Node) {
    let Some(placing) = PLACING.with(|p| p.borrow().clone()) else { return };
    // Copies that live objects make all have the id 0.
    let mut seen: HashSet<NodeId> = [NodeId(0)].into_iter().filter(|id| *id != art.id).collect();
    fresh_ids_in(d, art, &mut seen, &placing.symbol_ids, None, false, &mut |_, _| {});
}

/// [`fresh_ids_with`] on `n`, which is mask art when `in_mask` is set. Nodes whose ids are in
/// `kept` keep them.
fn fresh_ids_in(
    d: &mut Document,
    n: &mut Node,
    seen: &mut std::collections::HashSet<vectorcraft_doc::NodeId>,
    kept: &HashSet<NodeId>,
    masks: Option<&std::collections::HashSet<vectorcraft_doc::NodeId>>,
    in_mask: bool,
    renamed: &mut impl FnMut(vectorcraft_doc::NodeId, vectorcraft_doc::NodeId),
) {
    if (!in_mask || masks.is_some_and(|ids| ids.contains(&n.id))) && !seen.insert(n.id) && !kept.contains(&n.id) {
        let old = n.id;
        n.id = d.alloc_id();
        seen.insert(n.id);
        renamed(old, n.id);
    }
    let clip_paint = n.extras().clip_paint_bounds.is_some();
    let mut child_ids = std::collections::HashMap::new();
    n.remap_blend_child_ids(|n| {
        for c in n.children_mut().into_iter().flatten() {
            // A separated paint mark can name a descendant of this child. The ordinary art walk has
            // the same order before and after ID reassignment, even when masks are handled separately.
            let old_ids = clip_paint.then(|| {
                let mut ids = Vec::new();
                c.walk(&mut |child| ids.push(child.id));
                ids
            });
            fresh_ids_in(d, Arc::make_mut(c), seen, kept, masks, in_mask, renamed);
            if let Some(ids) = old_ids {
                let mut old = ids.into_iter();
                c.walk(&mut |child| {
                    if let Some(id) = old.next().filter(|id| *id != child.id) {
                        child_ids.insert(id, child.id);
                    }
                });
            }
        }
    });
    if let Some(bounds) = n.extras_if_any().and_then(|extras| extras.clip_paint_bounds.as_mut()) {
        bounds.rename(&child_ids);
    }
    if masks.is_some()
        && let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
    {
        fresh_ids_in(d, Arc::make_mut(&mut mask.art), seen, kept, masks, true, renamed);
    }
}

/// Most copies of one type object that stay type, the original included ([`moved_type`]).
const MAX_TYPE_COPIES: usize = 10_000;
/// Most bytes that the copies of one type object that stay type take together in the document's
/// JSON form, the original included ([`moved_type`]): its text, frame or path, wrap shapes and the
/// rest of the object, once per copy.
const MAX_TYPE_COPY_BYTES: usize = 20_000_000;

/// The params of geometry effects `fx` when there are some and they are all Transform effects that
/// only move ([`transform_move`]), in order; `None` otherwise.
fn transform_moves(fx: &[&Effect]) -> Option<Vec<serde_json::Value>> {
    if fx.is_empty() {
        return None;
    }
    fx.iter().map(|e| (e.id == "distort.transform").then(|| merged_params(&e.id, &e.params)).filter(|p| transform_move(p).is_some())).collect()
}

/// Type `n` in each place that Transform effects that only move ([`transform_moves`]) copy its
/// glyph outlines to: `n` moved there, the original's place first. `None` for other objects; for
/// type that is hidden, in perspective, has effects, transparency, an opacity mask or fills and
/// strokes of its own (beyond its characters'), has characters painted with a gradient or pattern,
/// underlined or struck through, has character strokes and is scaled or sheared, holds inline
/// graphics or has no glyphs; when the effects would stop copies of its outlines early
/// ([`transform_offsets`]); when the copies would pass [`MAX_TYPE_COPIES`] or
/// [`MAX_TYPE_COPY_BYTES`]; and when the copies overlap: what one copy paints (its
/// character strokes included) reaches into another's box.
fn moved_type(n: &Node, moves: &[serde_json::Value]) -> Option<Vec<Node>> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let flat = |p: &Paint| matches!(p, Paint::None | Paint::Solid { .. });
    let [a, b, c, d, _, _] = t.xf.as_coeffs();
    let rigid = (a * a + b * b - 1.0).abs() < 1e-9 && (c * c + d * d - 1.0).abs() < 1e-9 && (a * c + b * d).abs() < 1e-9;
    let stroked = t.runs.iter().any(|r| r.style.has_stroke());
    if !n.visible
        || (stroked && !rigid)
        || n.projection().is_some()
        || !n.has_default_transparency()
        || !n.appearance.effects.is_empty()
        || n.appearance.items.iter().any(|i| paints(i) || !item_effects(i).is_empty())
        || t.runs.iter().any(|r| r.inline.is_some() || r.style.underline || r.style.strikethrough || !flat(&r.style.fill) || !flat(&r.style.stroke))
    {
        return None;
    }
    let (_, all) = glyph_outlines(t);
    let outline = PathData::from_bezpath(&all).transformed(t.xf);
    // A contour of one anchor paints only as the dot of a round or projecting character stroke cap.
    let dots = t
        .runs
        .iter()
        .any(|r| r.style.appearance().painted_strokes().any(|s| matches!(s.cap, vectorcraft_doc::LineCap::Round | vectorcraft_doc::LineCap::Square)));
    let ink = outline.drawn_bounds(dots)?;
    let offsets = transform_offsets(moves, &outline)?;
    if offsets.len() > MAX_TYPE_COPIES {
        return None;
    }
    let size = serde_json::to_vec(n).ok()?.len();
    if size.saturating_mul(offsets.len()) > MAX_TYPE_COPY_BYTES {
        return None;
    }
    let strokes = t.runs.iter().map(|r| r.style.appearance().outset()).fold(0.0, f64::max);
    if !apart(&offsets, ink.inflate(strokes, strokes)) {
        return None;
    }
    Some(
        offsets
            .into_iter()
            .map(|o| {
                let mut c = n.clone();
                c.transform(Affine::translate(o), false);
                c
            })
            .collect(),
    )
}

/// Do the copies of box `b` moved by each of `offsets` stay clear of each other? Copies may touch.
/// False as well when an offset is 10^15 or more times the box's width or height.
fn apart(offsets: &[Vec2], b: Rect) -> bool {
    let (w, h) = (b.width(), b.height());
    if offsets.len() < 2 {
        return true;
    }
    if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) {
        return false;
    }
    // Copies closer than `w` across and `h` down lie in the same or a neighboring cell.
    let cell = |o: Vec2| {
        let (x, y) = ((o.x / w).floor(), (o.y / h).floor());
        (x.abs() < 1e15 && y.abs() < 1e15).then_some((x as i64, y as i64))
    };
    let mut cells: HashMap<(i64, i64), Vec2> = HashMap::new();
    for &o in offsets {
        let Some((x, y)) = cell(o) else { return false };
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(p) = cells.get(&(x + dx, y + dy))
                    && (p.x - o.x).abs() < w
                    && (p.y - o.y).abs() < h
                {
                    return false;
                }
            }
        }
        cells.insert((x, y), o);
    }
    true
}

/// Type `n` whose own geometry effects only move it ([`transform_moves`]) as a group of the moved
/// type ([`moved_type`]). The group keeps `n`'s id, name, visibility, transparency, opacity mask and
/// remaining (raster) effects, and the type in it has none of them. `None` otherwise, and for type
/// whose copies each carry the raster effects listed before their Transform effect
/// ([`crate::outer_effects`]), which is baked through its outlines as the canvas draws it.
fn moved_type_group(n: &Node) -> Option<Node> {
    if !matches!(n.kind, NodeKind::Text(_)) || crate::reshape::copied_raster_at(n).is_some() {
        return None;
    }
    let moves = transform_moves(&geometry_effects(n))?;
    let mut plain = n.clone();
    plain.visible = true;
    plain.opacity = 1.0;
    plain.blend = Default::default();
    plain.isolate = false;
    plain.knockout_shape = false;
    plain.extras_mut().mask = None;
    plain.appearance.effects.clear();
    let copies = moved_type(&plain, &moves)?;
    let mut g = Node::group(n.id, copies.into_iter().map(Arc::new).collect());
    g.name = n.name.clone();
    g.visible = n.visible;
    g.opacity = n.opacity;
    g.blend = n.blend;
    g.isolate = n.isolate;
    // One element: its pieces never knock each other out.
    g.knockout = Knockout::Off;
    g.knockout_shape = n.knockout_shape;
    g.extras_mut().mask = n.extras().mask.clone();
    if n.extras().graph_design_art {
        g.extras_mut().graph_design_art = true;
    }
    g.appearance.effects = crate::raster::without_geometry(&n.appearance.effects, n.id.0);
    Some(g)
}

/// `n`, a group or layer without Pathfinder effects or fills and strokes that paint, whose geometry
/// effects only move its members ([`transform_moves`]), as plain art in which the type it holds
/// stays type: each type object moved, or replaced by a group of its copies ([`moved_type`]).
/// Type in a clipping path, other type that [`moved_type`] doesn't copy, and type inside live
/// objects or inside groups with Pathfinder or geometry effects or fills and strokes that paint, is
/// outlined as [`evaluate_container`] outlines it, and the other members become what it makes of
/// them. `None` when no type stays type, and for a group or layer whose copies each carry the raster
/// effects listed before their Transform effect ([`crate::outer_effects`]), which is baked as the
/// canvas draws it ([`evaluate_container`]).
fn container_keeping_type(d: &Document, n: &Node) -> Option<Node> {
    fn keep(d: &Document, n: &mut Node, moves: &[serde_json::Value], clipping: bool, kept: &mut bool) {
        if !clipping {
            paint_type_clip(Some(d), n);
        }
        let clips = n.clips();
        let Some(ch) = n.children_mut() else { return };
        for (i, c) in ch.iter_mut().enumerate() {
            let clipping = clipping || (clips && i == 0);
            if !matches!(c.kind, NodeKind::Text(_)) {
                if has_pathfinder(c) || has_own_paint(c) || !geometry_effects(c).is_empty() {
                    let _later = crate::reshape::later_effects_of(c);
                    outline_nested_text(Some(d), Arc::make_mut(c), clipping);
                } else if c.children().is_some() {
                    keep(d, Arc::make_mut(c), moves, clipping, kept);
                }
                continue;
            }
            // Type that isn't copied is outlined as `outline_nested_text` outlines it.
            let copies = if clipping { None } else { moved_type(c, moves) };
            let art = match copies {
                Some(mut copies) => {
                    *kept = true;
                    match copies.pop() {
                        Some(only) if copies.is_empty() => Some(only),
                        last => Some(Node::group(c.id, copies.into_iter().chain(last).map(Arc::new).collect())),
                    }
                }
                None if clipping => clipping_text_outline(c),
                None => as_art(Some(d), c, None),
            };
            if let Some(o) = art {
                *c = Arc::new(o);
            }
        }
    }
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        || has_pathfinder(n)
        || has_own_paint(n)
        || crate::reshape::copied_container_raster_at(n).is_some()
    {
        return None;
    }
    let fx = geometry_effects(n);
    let moves = transform_moves(&fx)?;
    let mut text = false;
    n.walk(&mut |c| text |= matches!(c.kind, NodeKind::Text(_)));
    if !text {
        return None;
    }
    // The members' raster effects then follow the Transform effects of `n` as well.
    let later = crate::raster::LaterGroups::enter(n);
    let mut m = crate::reshape::evaluated(Some(d), n);
    let mut kept = false;
    keep(d, &mut m, &moves, false, &mut kept);
    if !kept {
        return None;
    }
    // The members' own effects run first, as on the canvas.
    crate::group::members_as_drawn(Some(d), &mut m);
    drop(later);
    reshape_leaves(&mut m, &fx, &n.appearance.effects, Some(d));
    m.appearance.effects = crate::raster::without_geometry(&m.appearance.effects, n.id.0);
    m.appearance.effects.retain(|e| !is_pathfinder(&e.id));
    m.appearance.items.clear();
    m.appearance.contents_index = None;
    Some(m)
}

/// A new path of `n`'s (its geometry `path`, filled under `rule`) painted by `item` alone, with
/// none of `n`'s transparency and without its lock (the group of the pieces keeps the lock).
fn piece(d: &mut Document, n: &Node, path: PathData, rule: FillRule, item: AppearanceItem) -> Node {
    let id = d.alloc_id();
    let kind = path_kind(d, path, rule);
    let mut out = n.clone();
    out.id = id;
    out.name = None;
    out.locked = false;
    out.appearance = Appearance { items: vec![item], ..Default::default() }.into();
    out.opacity = 1.0;
    out.blend = Default::default();
    out.isolate = false;
    out.knockout = Default::default();
    out.knockout_shape = false;
    out.kind = kind;
    let mut extras = out.extras_mut();
    extras.mask = None;
    extras.trace = None;
    extras.wrap = None;
    extras.graph = None;
    // The group keeps the URL (one link around the pieces).
    extras.attrs = None;
    drop(extras);
    out
}

/// `n`'s geometry with its object-level geometry effects applied, its fill rule, the context of
/// its effects, and `n` without those effects, its gradients moved along with them.
pub(crate) fn leaf_base(n: &Node) -> Option<(PathData, FillRule, GeomContext<'_>, Node)> {
    let (base, rule) = geometry(n)?;
    let ctx = GeomContext::of(n);
    let mut m = n.clone();
    let (g, carry) = apply(&n.appearance.effects, &base, &ctx);
    if carry.moves(&m.appearance) {
        carry.apply(&mut m.appearance);
    }
    carry.hide_skipped(&mut m.appearance.effects);
    // The raster effects of its fills and strokes follow its Transform effects, as on the canvas.
    crate::raster::follow_items(&mut m);
    m.appearance.effects = crate::raster::without_geometry(&m.appearance.effects, n.id.0);
    Some((g, rule, ctx, m))
}

fn bake_leaf(d: &mut Document, n: &Node) -> Option<Node> {
    let (base, object_fallback) = capture_baked_lobes(|| leaf_base(n));
    let (g, rule, ctx, mut m) = base?;
    if !n.appearance.items.iter().any(|i| has_geometry(item_effects(i))) {
        m.kind = path_kind(d, g, rule);
        if object_fallback {
            m.extras_mut().baked_stroke_lobes = true;
        }
        return Some(m);
    }
    // Per-item geometry: one path per fill/stroke, grouped under the object's transparency and
    // raster effects.
    let children = n
        .appearance
        .items
        .iter()
        .zip(&m.appearance.items)
        .map(|(item, carried)| {
            let ((ig, mut it), item_fallback) = capture_baked_lobes(|| apply_item(item, carried, &g, &ctx));
            clear_item_effects(&mut it, ctx.seed);
            let mut art = piece(d, n, ig, rule, it);
            if object_fallback || item_fallback {
                art.extras_mut().baked_stroke_lobes = true;
            }
            Arc::new(art)
        })
        .collect();
    m.appearance.items.clear();
    m.kind = NodeKind::Group { children, clip: false };
    Some(m)
}

/// Turns one brushed stroke of a path (the path after its geometry effects, its fill rule, the
/// stroke without geometry effects) into its brush art for [`expand_leaf`]. `None` when it paints
/// nothing.
pub type StrokeArt<'a> = &'a mut dyn FnMut(&mut Document, &PathData, FillRule, &StrokeLayer) -> Option<Node>;

/// Object → Expand Appearance of a path or compound path `n`: its geometry effects applied, every
/// visible fill becomes a copy of the path painted by that fill alone and every visible stroke a
/// copy stroked by that stroke alone (its weight, caps, joins, dashes, arrowheads, alignment and
/// width profile stay stroke attributes, which Object → Expand or Outline Stroke outline later,
/// #3089), or for a brushed stroke the brush art `stroke_art` makes of it; each with its fill's or
/// stroke's opacity and blend mode as its own (they stay on a fill or stroke that casts shadows or
/// outer glows), in paint order, as the members of a group that keeps `n`'s id, name,
/// transparency, opacity mask and remaining (raster) effects. A single piece
/// without transparency or effects of its own takes `n`'s place itself. Hidden fills, strokes and
/// effects are dropped, and so are Pathfinder effects, which do nothing on a path.
/// `None` for other kinds of objects.
pub fn expand_leaf(d: &mut Document, n: &Node, stroke_art: StrokeArt) -> Option<Node> {
    if let Some(m) = crate::revolve::expand_revolve_art_in(Some(d), n).or_else(|| crate::solid_art_drawn_in(Some(d), n)) {
        let m = evaluate_container(Some(d), &m).unwrap_or(m);
        return Some(bake_pieces(d, m));
    }
    let (g, rule, ctx, mut m) = leaf_base(n)?;
    // A Pathfinder effect does nothing on a path, but would combine the pieces in their group.
    m.appearance.effects.retain(|e| e.visible && !is_pathfinder(&e.id));
    let mut pieces = vec![];
    for (item, carried) in n.appearance.items.iter().zip(&m.appearance.items).filter(|(i, _)| makes_piece(i)) {
        let (ig, mut it) = apply_item(item, carried, &g, &ctx);
        clear_item_effects(&mut it, ctx.seed);
        it.effects_mut().retain(|e| e.visible);
        let p = match &it {
            AppearanceItem::Stroke(st) if st.brush.is_some() => stroke_art(d, &ig, rule, st),
            _ => Some(piece(d, n, ig, rule, it)),
        };
        pieces.extend(p.map(hoist_transparency));
    }
    m.appearance.items.clear();
    m.appearance.contents_index = None;
    match pieces.as_slice() {
        [one] if m.appearance.effects.is_empty() && one.has_default_transparency() && one.appearance.effects.is_empty() => {
            m.kind = one.kind.clone();
            m.appearance = one.appearance.clone();
        }
        _ => m.kind = NodeKind::Group { children: pieces.into_iter().map(Arc::new).collect(), clip: false },
    }
    Some(m)
}

/// `p` with the opacity and blend mode of its only fill or stroke as its own (the same look, and a
/// basic appearance). They stay on a fill or stroke whose raster effects all paint below it:
/// its shadows and outer glows show through it, and would not through the object.
fn hoist_transparency(mut p: Node) -> Node {
    if p.has_default_transparency()
        && let [item] = p.appearance.items.as_mut_slice()
    {
        let fx = crate::raster_effects(item.effects());
        if !fx.is_empty() && fx.iter().all(crate::RasterFx::is_below) {
            return p;
        }
        let (opacity, blend) = match item {
            AppearanceItem::Fill(f) => (&mut f.opacity, &mut f.blend),
            AppearanceItem::Stroke(s) => (&mut s.opacity, &mut s.blend),
        };
        p.opacity = std::mem::replace(opacity, 1.0);
        p.blend = std::mem::take(blend);
    }
    p
}

/// [`expand_leaf`] every path and compound path in `n` (art made for Expand Appearance, such as a
/// group's own fills and strokes or outlined type), in place. A group or layer in it with an
/// appearance of its own ([`crate::has_container_appearance`]) is first made into the art that
/// appearance paints ([`crate::evaluate_container`]). The clipping path of a clip group in it goes
/// on clipping to the region it clips to, with what it paints as art beside it when it has effects
/// or a non-basic appearance, including a brushed stroke ([`crate::expand_clipping`]).
pub fn expand_art(d: &mut Document, n: &mut Node, stroke_art: StrokeArt) {
    if matches!(n.kind, NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. }) {
        if let Some(m) = expand_leaf(d, n, stroke_art) {
            *n = m;
        }
        return;
    }
    if crate::has_container_appearance(n)
        && let Some(m) = crate::evaluate_container(Some(&*d), n)
    {
        *n = m;
    }
    // Type that clips in this art is outlined, with its paint and its frame beside it, before it
    // gets here ([`crate::reshape::outline_nested_text`]).
    /// Does a path, or one in a plain group, have an appearance that expands?
    fn piece_expands(n: &Node) -> bool {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                !n.appearance.is_basic()
                    || n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && s.visible))
            }
            NodeKind::Group { clip: false, children } => {
                !n.appearance.items.is_empty() || !n.appearance.effects.is_empty() || children.iter().any(|c| piece_expands(c))
            }
            _ => false,
        }
    }
    let expands = |clip: &Node| {
        !matches!(clip.kind, NodeKind::Path { clipping: true, .. })
            && (crate::clip_has_effects(clip)
                || ((matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || clip.extras().clip_pieces)
                    && piece_expands(clip)
                    && crate::clip_paints(clip)))
    };
    if n.clips()
        && n.children().and_then(|ch| ch.first()).is_some_and(|first| expands(first))
        && let Some(m) = crate::expand_clipping(n)
    {
        *n = m;
    }
    // What is left of the clipping path paints nothing, or what it paints is in its place.
    let clip = usize::from(n.clips());
    for c in n.children_mut().into_iter().flatten().skip(clip) {
        expand_art(d, Arc::make_mut(c), stroke_art);
    }
}

/// Envelope Options → Distort Appearance: path or compound path `n` as plain filled art that an
/// envelope bends as a whole: its geometry effects applied, every visible fill a copy of the path
/// painted by that fill and every visible stroke without a brush its filled outline in the
/// stroke's paint, opacity, blend mode and raster effects (a gradient along or across the stroke:
/// its gradient meshes clipped to the outline; a brushed stroke stays a stroke), in paint order, as
/// the members of a group keeping `n`'s id, transparency, opacity mask and raster effects. A path
/// with [`has_transform_art`](crate::has_transform_art) is first made into the art [`reshape`]
/// makes of it, and each copy is baked this way; the swatches and patterns that live-effect plug-ins
/// painting their pieces name are looked up in `doc`. `None` when it has neither a stroke to
/// outline nor a geometry effect, so bending first changes nothing. Inside an evaluation that
/// requires complete outlines ([`try_live_outlines`](crate::try_live_outlines)), a stroke too
/// complex to outline completely is reported as that evaluation's failure.
pub fn bake_appearance(doc: Option<&Document>, n: &Node) -> Option<Node> {
    bake_appearance_as(doc, n, Some(|path, rule, st| Ok(Some(crate::geometry::live_outline_region(path, rule, st)))), false).ok().flatten()
}

/// [`bake_appearance`] for art that effects then reshape, move or copy: a stroke with a gradient
/// along or across it stays a stroke, as effects do not reshape the gradient meshes that
/// [`bake_appearance`] makes of it, and so does one at 0% opacity, which does not draw.
pub(crate) fn bake_appearance_for_effects(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let outline: OutlineStroke = |path, rule, st| {
        let keep = st.path_gradient().is_some() || st.opacity <= 0.0;
        Ok((!keep).then(|| crate::geometry::live_outline_region(path, rule, st)))
    };
    bake_appearance_as(doc, n, Some(outline), false).ok().flatten()
}

/// [`bake_appearance`] with an error if a stroke it outlines is too complex to outline completely.
pub fn try_bake_appearance(doc: Option<&Document>, n: &Node) -> Result<Option<Node>, TooComplex> {
    crate::try_live_outlines(|| bake_appearance_as(doc, n, Some(|path, rule, st| try_outline_region(path, rule, st).map(Some)), false))?
}

/// [`bake_appearance`] for the glyph outlines of type in an envelope with Distort Appearance:
/// geometry effects are applied as it applies them, and fills, gradients and patterns are left as
/// it leaves them, but every stroke stays a stroke on its piece instead of becoming its filled
/// outline. The envelope then bends the piece's path, and the stroke paints along the bent outline
/// at its own weight, as `.ai` files draw the strokes of type in an envelope (#6644). `None` when
/// it has no geometry effect, so bending first changes nothing.
pub fn bake_type_appearance(doc: Option<&Document>, n: &Node) -> Option<Node> {
    bake_appearance_as(doc, n, None, false).ok().flatten()
}

/// [`bake_type_appearance`] that also keeps each stroke of no weight whose effects can draw
/// ([`crate::draws_effects`]), on a piece of its own.
pub fn bake_whole_appearance(doc: Option<&Document>, n: &Node) -> Option<Node> {
    bake_appearance_as(doc, n, None, true).ok().flatten()
}

/// The filled outline of a stroke along a path; `None` for a stroke that stays a stroke.
type OutlineStroke = fn(&PathData, FillRule, &StrokeLayer) -> Result<Option<PathData>, TooComplex>;

/// Bake path appearance using `outline` for unbrushed strokes, or preserve the strokes if it is `None`.
/// With `weightless`, the strokes of no weight whose effects can draw stay ([`crate::draws_effects`]).
/// `Ok(None)` as well when the placement work limit refuses the art.
fn bake_appearance_as(doc: Option<&Document>, n: &Node, outline: Option<OutlineStroke>, weightless: bool) -> Result<Option<Node>, TooComplex> {
    use vectorcraft_doc::live::reserve_placement_work;

    if !reserve_placement_work(|| 0) {
        return Ok(None);
    }
    if let Some(m) = crate::revolve_art_drawn_in(doc, n).or_else(|| crate::solid_art_drawn_in(doc, n)) {
        return Ok(Some(m));
    }
    if !matches!(n.kind, NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. }) {
        return Ok(None);
    }
    // A path whose Transform effect copies it with a gradient, or scales its strokes or moves its
    // patterns: the art Expand Appearance makes of it (each copy an object with its own strokes,
    // patterns and gradients), each piece baked in turn.
    if crate::has_transform_art(n)
        && let Some(mut m) = reshape(doc, n, None)
    {
        if !reserve_placement_work(|| 0) {
            return Ok(None);
        }
        bake_appearance_pieces(doc, &mut m, outline, weightless)?;
        return Ok(reserve_placement_work(|| 0).then_some(m));
    }
    let outlined = |i: &AppearanceItem| outline.is_some() && paints(i) && matches!(i, AppearanceItem::Stroke(s) if s.brush.is_none());
    let geometric = has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| has_geometry(item_effects(i)));
    if !geometric && !n.appearance.items.iter().any(outlined) {
        return Ok(None);
    }
    let kept = |i: &AppearanceItem| makes_piece(i) || (weightless && crate::draws_effects(n, i) && !item_effects(i).is_empty());
    if !reserve_placement_work(|| n.appearance.items.iter().filter(|item| kept(item)).count().saturating_add(1)) {
        return Ok(None);
    }
    let Some((g, rule, ctx, mut m)) = leaf_base(n) else { return Ok(None) };
    let piece = |path: PathData, rule: FillRule, item: AppearanceItem| {
        let mut p = Node::path(n.id, path, Appearance { items: vec![item], ..Default::default() });
        if let NodeKind::Path { rule: r, .. } = &mut p.kind {
            *r = rule;
        }
        Arc::new(p)
    };
    let mut pieces = vec![];
    for (item, carried) in n.appearance.items.iter().zip(&m.appearance.items).filter(|(i, _)| kept(i)) {
        let (ig, mut it) = apply_item(item, carried, &g, &ctx);
        clear_item_effects(&mut it, ctx.seed);
        pieces.push(match (&it, outline) {
            (AppearanceItem::Stroke(st), Some(outline)) if st.brush.is_none() => {
                let Some(outline) = outline(&ig, rule, st)? else {
                    pieces.push(piece(ig, rule, it));
                    continue;
                };
                match st.path_gradient() {
                    // A gradient along or across the stroke: its gradient meshes clipped to the outline.
                    Some(g) => match bake_gradient_stroke(n.id, &ig, rule, st, &g.gradient, outline) {
                        Some(group) => Arc::new(group),
                        None => return Ok(None),
                    },
                    None => {
                        let effects = st.effects.clone();
                        let fill = FillLayer {
                            source_inks: st.source_inks.clone(),
                            overprint: st.overprint,
                            opacity: st.opacity,
                            blend: st.blend,
                            effects,
                            ..FillLayer::new(st.paint.stroke_as_fill())
                        };
                        let mut stroke = piece(outline, FillRule::NonZero, AppearanceItem::Fill(fill));
                        if crate::reshape::marks_strokes() {
                            Arc::make_mut(&mut stroke).extras_mut().outlined_text_stroke = true;
                        }
                        stroke
                    }
                }
            }
            _ => piece(ig, rule, it),
        });
    }
    m.appearance.items.clear();
    m.appearance.contents_index = None;
    m.kind = NodeKind::Group { children: pieces, clip: false };
    Ok(Some(m))
}

/// Gradient meshes clipped to the stroke outline. The clip group was reserved as a paint item.
fn bake_gradient_stroke(
    id: vectorcraft_doc::NodeId,
    path: &PathData,
    rule: FillRule,
    stroke: &vectorcraft_doc::StrokeLayer,
    gradient: &vectorcraft_doc::color::Gradient,
    outline: PathData,
) -> Option<Node> {
    use vectorcraft_doc::live::reserve_placement_work;

    if !reserve_placement_work(|| 1) {
        return None;
    }
    let mut clip = Node::path(id, outline, Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let meshes = crate::stroke::gradient_meshes_reserving(&path.to_bezpath(), rule, stroke, gradient, || reserve_placement_work(|| 1));
    if !reserve_placement_work(|| 0) {
        return None;
    }
    let meshes = meshes.into_iter().map(|mesh| Node::new(id, NodeKind::Mesh(mesh)));
    let children = std::iter::once(clip).chain(meshes).map(Arc::new).collect();
    let mut group = Node::new(id, NodeKind::Group { children, clip: true });
    (group.opacity, group.blend) = (stroke.opacity, stroke.blend);
    group.appearance.effects = stroke.effects.clone();
    Some(group)
}

/// [`bake_appearance_as`] every path and compound path in `n` that it changes, in place.
/// On error, members baked before the error stay baked. The caller drops `n`.
fn bake_appearance_pieces(doc: Option<&Document>, n: &mut Node, outline: Option<OutlineStroke>, weightless: bool) -> Result<(), TooComplex> {
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        if let Some(m) = bake_appearance_as(doc, n, outline, weightless)? {
            *n = m;
        }
        return Ok(());
    }
    for c in n.children_mut().into_iter().flatten() {
        if !vectorcraft_doc::live::reserve_placement_work(|| 0) {
            break;
        }
        bake_appearance_pieces(doc, Arc::make_mut(c), outline, weightless)?;
    }
    Ok(())
}

/// A copy of `doc` ready to export: every live geometry effect baked into plain paths, and the
/// resources of its placed documents' art added ([`Document::with_placed_art`]); `None` when
/// there is nothing to do (export it as is).
pub fn bake_document(doc: &Document) -> Option<Document> {
    bake(doc, None)
}

/// `n`, art drawn in `doc` with the resources `doc` holds already (a placed document's art in a
/// [`Document::with_placed_art`] copy), with its live geometry effects baked into plain paths;
/// `None` when there is nothing to do.
pub fn bake_art(doc: &mut Document, n: &Node) -> Option<Node> {
    if !needs_bake(n) {
        return None;
    }
    let _restore = Restore(
        PLACING.with(|p| p.take()),
        PLACED_NODES.with(|c| c.replace(0)),
        DROPPED_NODES.with(|c| c.replace(0)),
        LEVEL.with(|c| c.replace(1)),
        UNWRITTEN.with(|c| c.replace(false)),
    );
    let _repeaters = RepeaterBudget::enter();
    NESTED_NODES.with(|c| c.set(0));
    NESTED_DROPPED.with(|c| c.set(0));
    bake_node(doc, n)
}

/// [`bake_art`] for one of many pieces of art whose distorted Repeaters share what they may
/// generate: `left`, at first [`vectorcraft_doc::live::MAX_GENERATED`], is less by what those of
/// `n` generated. One that does not fit stays live.
pub fn bake_art_within(doc: &mut Document, n: &Node, left: &mut usize) -> Option<Node> {
    let limit = REPEATER_LEFT.with(|c| c.get()).map_or(*left, |outer| outer.min(*left));
    let (baked, rest) = within_allowance(limit, || bake_art(doc, n));
    *left = rest;
    baked
}

/// [`bake_document`], and every symbol instance whose symbol's art draws something baking changes
/// (live geometry effects, color adjustments and the rest [`needs_bake`] counts, in its own art or
/// in the art of the symbols it places) replaced by that art as the instance places it, baked
/// ([`placed_symbol_art`]), so the art draws as on the canvas wherever the instance is. For
/// exporters that write each instance's art in its place (PDF, print, EPS, DXF, EMF, WMF), and
/// for SVG, which writes the instances of other symbols as one shared definition. `clip_slices`:
/// whether 9-slice cells are clipped ([`Document::place_symbol_art`]) or not
/// ([`Document::place_symbol_art_unclipped`]), as the exporter places other instances. `layers`:
/// the hidden layers, layers that do not print and hidden objects that the exporter writes.
/// Instances the export does not write (template layers, and the hidden objects and layers
/// `layers` leaves out, with what is in them) stay as they are. The symbols' own art is left as
/// it is. When `layers` tells that the exporter writes the art of opacity masks and pattern tiles,
/// that of the enabled masks and of the patterns that the written art uses is baked too, the tiles
/// after the layers, out of the same allowances.
pub fn bake_document_placing_symbols(doc: &Document, clip_slices: bool, layers: WrittenLayers) -> Option<Document> {
    bake(doc, Some((clip_slices, vectorcraft_doc::MAX_SYMBOL_NODES, layers)))
}

/// Restores what [`bake`] changes in the thread's baking state when it ends.
struct Restore(Option<Rc<Placing>>, u64, u64, usize, bool);

impl Drop for Restore {
    fn drop(&mut self) {
        PLACING.with(|p| *p.borrow_mut() = self.0.take());
        PLACED_NODES.with(|c| c.set(self.1));
        DROPPED_NODES.with(|c| c.set(self.2));
        LEVEL.with(|c| c.set(self.3));
        UNWRITTEN.with(|c| c.set(self.4));
    }
}

/// [`bake_document`], or with `placing` [`bake_document_placing_symbols`] with that `clip_slices`,
/// [`Placing::most_nodes`] and [`Placing::layers`].
fn bake(doc: &Document, placing: Option<(bool, u64, WrittenLayers)>) -> Option<Document> {
    let placed = doc.with_placed_art();
    let placing = placing.map(|(clip_slices, most_nodes, layers)| {
        let symbols = drawn_symbols(&placed, layers.masks);
        // Only placed art is measured.
        let heights = if symbols.is_empty() { Default::default() } else { vectorcraft_doc::depth::DrawnHeights::of(&placed) };
        let mut symbol_ids = HashSet::new();
        for s in &placed.symbols {
            s.art.walk(&mut |n| {
                symbol_ids.insert(n.id);
            });
        }
        Placing { symbols, symbol_ids, clip_slices, most_nodes, heights, layers, masks: Default::default() }
    });
    // A bake inside another one (of art an effect makes) places symbols only when it asks to.
    let _restore = Restore(
        PLACING.with(|p| p.replace(placing.map(Rc::new))),
        PLACED_NODES.with(|c| c.replace(0)),
        DROPPED_NODES.with(|c| c.replace(0)),
        LEVEL.with(|c| c.replace(1)),
        UNWRITTEN.with(|c| c.replace(false)),
    );
    let _repeaters = RepeaterBudget::enter();
    if !placed.layers.iter().any(|l| needs_bake(l) || holds_export_art(l)) && tiles_to_bake(&placed).is_empty() {
        return match placed {
            std::borrow::Cow::Owned(d) => Some(d),
            std::borrow::Cow::Borrowed(_) => None,
        };
    }
    let mut d = placed.into_owned();
    NESTED_NODES.with(|c| c.set(0));
    NESTED_DROPPED.with(|c| c.set(0));
    let layers = d.layers.clone();
    d.layers = layers.iter().map(|l| bake_node(&mut d, l).map(Arc::new).unwrap_or_else(|| l.clone())).collect();
    // The patterns that the baked layers use: an effect can add or drop a use of one.
    // The outer ones come first: once baked, they can draw the tiles in them deeper, which counts for
    // the symbol art placed in those.
    let places = PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| !p.symbols.is_empty()));
    let mut tiles = tiles_to_bake(&d);
    let mut done = HashSet::new();
    while let Some((i, level)) = tiles.iter().copied().filter(|(i, _)| !done.contains(i)).min_by_key(|(_, level)| *level) {
        done.insert(i);
        let Some(art) = d.patterns.get(i).map(|p| p.art.clone()) else { continue };
        LEVEL.with(|c| c.set(level));
        let art = art.iter().map(|n| bake_node(&mut d, n).map(Arc::new).unwrap_or_else(|| n.clone())).collect();
        if let Some(p) = d.patterns.get_mut(i) {
            p.art = art;
        }
        if places {
            tiles = tiles_to_bake(&d);
        }
    }
    Some(d)
}

#[cfg(test)]
mod tests;
