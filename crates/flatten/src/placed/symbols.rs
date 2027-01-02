//! Symbols of a file whose art is placed as editable art (`file.place` without Link, Expand, Embed).
//!
//! An instance places the geometry of its symbol's art, and so does an inline graphic in type. The
//! pattern tiles, unlinked opacity masks and effect distances in that art are drawn as the definition
//! stores them, in the coordinates of the file, 9-slice guides compare the instance with the symbol's
//! natural size, and a live shape cuts its corners again as circles under an uneven instance. Placing the
//! file's art by a transform therefore changes the definitions it shows ([`fit`]). The strokes in symbol
//! art are scaled by the instance ([`vectorcraft_doc::Node::art_stroke_scale`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::path::MAX_READ_ANCHORS;
use craft_geom::{Affine, Rect, Vec2};
use serde_json::Value;
use vectorcraft_doc::pattern::{MaskScope, place_unlinked_masks, transform_pattern_paints};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ChangedMasks, CornerPieces, Document, InlineArt, InstancePieces, LiveShape, NineSliceMap, Node, NodeId, NodeKind,
    SYMBOL_HALF, Scaling, SliceCell, SymbolBoxes, SymbolNineSlice, TransformedMasks, name_template_sources_in_with, name_template_sources_with,
};
use vectorcraft_engine_art::{each_mut, each_mut_with, is_tiled, overrides_tiles, place_override_tiles};
use vectorcraft_engine_base::{Result, bad};
use vectorcraft_render::effects::{SymbolLook, place_symbol_effects, placed_symbol_effects, symbol_looks};

use crate::names::SymbolOptions;
use crate::placed::adopt::used_symbols;

mod weight;
pub use weight::copied_bytes;
use weight::weight;

/// Fit the symbols that the instances and inline graphics in `nodes`, art of `src`, show for placing the
/// art by `m`: the tiles, unlinked opacity masks and effect distances in the symbols' art, and the natural
/// size of a symbol with 9-slice guides, take the placement, and live shapes with cut corners become plain
/// paths when `m` stretches them, so their corners stretch too. Type shows an inline graphic at its
/// symbol's natural size without the guides, so the symbol keeps that size there, and its live corners. A
/// symbol that draws the same without a change stays as it is. A changed symbol keeps its name unless
/// something else (a pattern tile, a brush, a graph design, an effect) shows it too: that keeps the
/// original and the instances and inline graphics get a copy under a free name. A symbol with 9-slice
/// guides that both instances and type show can have a copy for each. Art scaled unevenly can give such a
/// symbol, and the symbols that show it, different copies depending on how its instances are turned and
/// sized. Art that needs too many distinct fits or too much additional symbol art is an error for `cmd`.
/// Copies made only for cut corners take up to half of those limits, and the instances past that show live
/// corners, or in a copy fitted for its 9-slice guides the corners of the symbol.
/// Template Repeaters keep their original source label when a fitted dynamic symbol no longer
/// supports its recorded swaps ([`name_changed_sources`]). Random effects take the values that they have
/// in the file before they follow `m` ([`super::settle_symbol`]).
pub fn fit(src: &mut Document, nodes: &mut [Node], m: Affine, cmd: &str) -> Result<()> {
    fit_all(src, nodes, &[m], &mut Spent::default(), cmd).map(|_| ())
}

/// What the fitted copies of a file's symbols that one command has made so far take of the limits.
/// A command that places the file in several passes gives each pass the same `Spent`.
#[derive(Default)]
pub struct Spent {
    /// The number of placements of each pass, added up.
    placements: usize,
    /// [`Fitter::copied`].
    copied: BTreeSet<(usize, bool)>,
    /// [`Fitter::copied_again`].
    copied_again: usize,
    /// [`Fitter::copied_nodes`].
    copied_nodes: usize,
    /// [`Fitter::copied_weight`].
    copied_weight: usize,
    /// [`Fitter::work`].
    work: u64,
    /// [`Fitter::looked`].
    looked: u64,
}

/// The symbols that art placed several times shows in each placement ([`fit_all`]).
#[derive(Default)]
pub struct Fitted {
    /// An instance of each symbol that the copies show, by which the symbols join a document with
    /// the art ([`Self::adopt`]). None when every copy shows the symbols the art itself shows.
    carriers: Vec<Node>,
    /// For each placement, the carrier of the symbol that each instance and inline graphic in the art
    /// shows, in the order of [`Shows::shown`]. `None` keeps the symbol it shows.
    shown: Vec<Vec<Option<usize>>>,
    /// The symbols of the carriers in the document they joined.
    names: Vec<String>,
}

impl Fitted {
    /// [`crate::placed::adopt::adopt`] for the art `nodes` and the symbols its copies show.
    /// Returns whether a copied definition has a blend whose random keys stayed live.
    pub fn adopt(&mut self, d: &mut Document, src: &Document, nodes: &mut Vec<Node>, cmd: &str) -> Result<bool> {
        let art = nodes.len();
        nodes.append(&mut self.carriers);
        let (_, random_blend_refused) = crate::placed::adopt::adopt(d, src, nodes, cmd)?;
        let symbol = |n: Node| if let NodeKind::SymbolInstance { symbol, .. } = n.kind { symbol } else { String::new() };
        self.names = nodes.split_off(art).into_iter().map(symbol).collect();
        Ok(random_blend_refused)
    }

    /// Point the instances and inline graphics in `nodes`, a copy of the art, at the symbols of
    /// placement `at`.
    pub fn show(&self, at: usize, nodes: &mut [Node]) {
        if let Some(shown) = self.shown.get(at) {
            show_copies(nodes, shown, &self.names);
        }
    }
}

/// [`fit`] for placing a copy of the art by each of `placements`. The symbols of the first placement
/// are the ones `nodes` shows, and [`Fitted::show`] gives a copy those of its placement. Placements
/// for which a symbol draws the same share its definition. The limits are for all placements
/// together, except that a symbol is fitted for up to [`MAX_MET`] turns and sizes in each. They
/// include what `spent` has from earlier passes over the same file, and this pass adds to it. A
/// copy that an earlier pass made too counts again.
pub fn fit_all(src: &mut Document, nodes: &mut [Node], placements: &[Affine], spent: &mut Spent, cmd: &str) -> Result<Fitted> {
    let mut fitted = Fitted::default();
    spent.placements += placements.len();
    let several = spent.placements > 1;
    let placements: Vec<Option<Placement>> = placements.iter().map(|m| Placement::of(*m)).collect();
    name_changed_sources(src, nodes);
    let Some(first) = placements.iter().flatten().next().filter(|_| !src.symbols.is_empty()) else { return Ok(fitted) };
    if placements.iter().flatten().any(|p| p.m.with_translation(Vec2::ZERO) != Affine::IDENTITY) {
        settle_used_symbols(src, nodes);
    }
    let mut fitter = Fitter::new(src, first);
    fitter.copied.clone_from(&spent.copied);
    fitter.copied_again = spent.copied_again;
    fitter.copied_nodes = spent.copied_nodes;
    fitter.copied_weight = spent.copied_weight;
    fitter.work = spent.work;
    fitter.looked = spent.looked;
    if several {
        fitter.copy_limit = MAX_PLACED_COPIES;
    }
    let mut shows = Shows::default();
    for n in nodes.iter() {
        fitter.shows(n, MaskScope::default(), false, &mut shows);
    }
    let symbols: Vec<Option<usize>> = shows.shown.iter().map(|s| s.index).collect();
    let mut shown = vec![];
    for placement in &placements {
        vectorcraft_doc::cancel::check()?;
        shown.push(match placement {
            Some(placement) => {
                fitter.start(placement);
                fitter.resolve_all(&shows, Affine::IDENTITY, None, 0, false)
            }
            None => vec![None; symbols.len()],
        });
        if fitter.too_many {
            let why = if several {
                "the copies of a placed file size or turn its symbols in too many ways to fit them: expand fewer copies at once, or a blend with fewer steps"
            } else {
                "the art turns or sizes symbols with 9-slice guides in too many ways to fit them: place it at the same scale in both directions"
            };
            return Err(bad(cmd, why));
        }
    }
    spent.copied = fitter.copied;
    spent.copied_again = fitter.copied_again;
    spent.copied_nodes = fitter.copied_nodes;
    spent.copied_weight = fitter.copied_weight;
    spent.work = fitter.work;
    spent.looked = fitter.looked;
    let (copies, cell_corners) = (fitter.copies, fitter.cell_corners);
    if copies.is_empty() {
        return Ok(fitted);
    }
    let originals: Vec<String> = copies.iter().map(|c| src.symbols[c.index].name.clone()).collect();
    let names = free_names(&originals, src.symbols.iter().map(|s| s.name.clone()).collect());
    let (mut masks, mut pointed) = (PlacedMasks::default(), ShownCopies::new(&names));
    for (copy, new) in copies.iter().zip(&names) {
        let mut def = src.symbols[copy.index].clone();
        let art = Arc::make_mut(&mut def.art);
        // The cells are those of the shapes of the symbol itself. Placing the art makes plain paths of the
        // shapes in its unlinked masks, which no cell and no instance stretches.
        let in_cells = copy.corners.as_ref().filter(|cuts| cuts.iter().any(|(cell, _)| cell.is_some()));
        if let Some(cuts) = in_cells {
            keep_drawn_corners(art, cuts, cell_corners.get(&copy.index).map(|cells| &**cells));
        }
        copy.placement.place(art, &mut masks);
        if let Some(cuts) = copy.corners.as_ref().filter(|_| in_cells.is_none()) {
            keep_drawn_corners(art, cuts, None);
        }
        pointed.show_all(std::slice::from_mut(art), &copy.shows);
        let mut options = SymbolOptions::of(src, &def.name);
        if copy.size != (1.0, 1.0) {
            let side = 2.0 * SYMBOL_HALF;
            let usable = |v: f64| v.is_finite() && v > 0.0;
            let (w, h) = options.size.filter(|(w, h)| usable(*w) && usable(*h)).unwrap_or((side, side));
            options.size = Some((w * copy.size.0, h * copy.size.1));
        }
        def.name.clone_from(new);
        src.symbols.push(def);
        options.give(src, new);
    }
    pointed.show_all(nodes, &shown[0]);
    if shown.iter().any(|s| *s != shown[0]) {
        // The carrier of each copy, and of each symbol that stays as it is.
        let mut carriers: BTreeMap<(Option<usize>, Option<usize>), usize> = BTreeMap::new();
        for shown in &shown {
            let mut carried = vec![];
            for (copy, symbol) in shown.iter().zip(&symbols) {
                let Some(index) = *symbol else {
                    carried.push(None);
                    continue;
                };
                let key = if copy.is_some() { (*copy, None) } else { (None, Some(index)) };
                let carrier = *carriers.entry(key).or_insert_with(|| {
                    let symbol = copy.map_or(&src.symbols[index].name, |copy| &names[copy]).clone();
                    fitted.carriers.push(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY }));
                    fitted.carriers.len() - 1
                });
                carried.push(Some(carrier));
            }
            fitted.shown.push(carried);
        }
    }
    // The originals that nothing shows any more leave, and the copies take their names.
    let mut used = used_symbols(src, nodes);
    used.append(&mut used_symbols(src, &mut fitted.carriers));
    let replaced: BTreeSet<&String> = originals.iter().filter(|name| !used.contains(*name)).collect();
    if replaced.is_empty() {
        return Ok(fitted);
    }
    src.symbols.retain(|s| !replaced.contains(&s.name));
    let temporary: BTreeSet<&String> = names.iter().collect();
    let last = free_names(&originals, src.symbols.iter().filter(|s| !temporary.contains(&s.name)).map(|s| s.name.clone()).collect());
    let options: Vec<SymbolOptions> = names.iter().map(|name| SymbolOptions::of(src, name)).collect();
    for (name, options) in last.iter().zip(options) {
        options.give(src, name);
    }
    let renames: BTreeMap<String, String> = names.iter().cloned().zip(last).collect();
    let mut masks = ChangedMasks::default();
    for s in &mut src.symbols {
        if let Some(name) = renames.get(&s.name) {
            s.name.clone_from(name);
            rename_instances(Arc::make_mut(&mut s.art), &renames, &mut masks);
        }
    }
    for n in nodes.iter_mut().chain(&mut fitted.carriers) {
        rename_instances(n, &renames, &mut masks);
    }
    Ok(fitted)
}

/// Gives the random effects in the symbols of `src` that `nodes` use the values they have in the file
/// ([`super::settle_symbol`]), before the symbols are fitted: the values decide how an effect follows a
/// placement, and a blend that becomes a group can show more symbol instances. A blend that finds no room
/// keeps its random keys, which [`super::adopt::adopt`] settles when it has room.
fn settle_used_symbols(src: &mut Document, nodes: &mut [Node]) {
    let used = used_symbols(src, nodes);
    let mut room = vectorcraft_doc::live::max_generated();
    for def in src.symbols.iter_mut().filter(|s| used.contains(&s.name)) {
        super::settle_symbol(def, &mut room);
    }
}

/// Name the unnamed sources of Template Repeaters that draw a variant after its base symbol
/// ([`name_template_sources_with`]), in `nodes` and in the symbols, patterns and brushes of their document
/// `src`. The label is still available if the fitted variant cannot be linked in the destination.
pub(super) fn name_changed_sources(src: &mut Document, nodes: &mut [Node]) {
    let bases = src.variant_bases();
    if bases.is_empty() {
        return;
    }
    let base = |name: &str| bases.get(name).map(String::as_str);
    let mut masks = ChangedMasks::default();
    nodes.iter_mut().for_each(|n| name_template_sources_with(n, &base, &mut masks));
    let patterns = src.patterns.iter_mut().flat_map(|p| p.art.iter_mut());
    for art in src.symbols.iter_mut().map(|s| &mut s.art).chain(patterns) {
        name_template_sources_in_with(art, &base, &mut masks);
    }
    if src.unknown.contains_key(vectorcraft_brush::DOC_KEY) {
        let own = vectorcraft_brush::library(src);
        let mut named = own.clone();
        named.iter_mut().flat_map(|b| b.art_mut()).for_each(|n| name_template_sources_with(n, &base, &mut masks));
        if named != own {
            vectorcraft_brush::store(src, &named);
        }
    }
}

/// A name of its own for a copy of each symbol of `originals`, not one of `taken`: the symbol's
/// name when it is free, else that name with a number.
fn free_names(originals: &[String], mut taken: BTreeSet<String>) -> Vec<String> {
    // The next number to try for each name. Names are only added to `taken`, so none is tried twice.
    let mut next: HashMap<&String, usize> = HashMap::new();
    let mut names = vec![];
    for original in originals {
        let number = next.entry(original).or_insert(1);
        loop {
            let name = if *number == 1 { original.clone() } else { format!("{original} {number}") };
            *number += 1;
            if taken.insert(name.clone()) {
                names.push(name);
                break;
            }
        }
    }
    names
}

/// Point the symbol instances and inline graphics in `n` that show a symbol of `names` at its new name. `masks` is
/// for all the trees of one pass, whose objects go on sharing their opacity masks.
fn rename_instances(n: &mut Node, names: &BTreeMap<String, String>, masks: &mut ChangedMasks) {
    each_mut_with(n, masks, &mut |n| {
        each_shown_mut(n, |symbol| {
            if let Some(new) = names.get(symbol) {
                symbol.clone_from(new);
            }
        });
    });
}

/// The inline graphics in the type of object `n`, in the order of its runs.
fn inline_graphics(n: &Node) -> impl Iterator<Item = &InlineArt> {
    let runs = if let NodeKind::Text(t) = &n.kind { &t.runs[..] } else { &[] };
    runs.iter().filter_map(|r| r.inline.as_ref())
}

/// Call `f` with the name of each symbol that object `n` shows by itself, as an instance or by the inline
/// graphics in its type ([`inline_graphics`]).
fn each_shown_mut(n: &mut Node, mut f: impl FnMut(&mut String)) {
    match &mut n.kind {
        NodeKind::SymbolInstance { symbol, .. } => f(symbol),
        NodeKind::Text(t) => t.runs.iter_mut().filter_map(|r| r.inline.as_mut()).for_each(|art| f(&mut art.symbol)),
        _ => {}
    }
}

/// Point each symbol instance and inline graphic in `nodes`, in the order of [`Shows::shown`], at the copy
/// `shown` gives it, `names` naming the copies. Objects that share an opacity mask go on sharing it
/// when its instances and inline graphics show the same copies for them.
fn show_copies(nodes: &mut [Node], shown: &[Option<usize>], names: &[String]) {
    ShownCopies::new(names).show_all(nodes, shown);
}

/// [`show_copies`] for several arts, which go on sharing their opacity masks.
struct ShownCopies<'a> {
    names: &'a [String],
    /// The number of instances and inline graphics in the art of each opacity mask read, by the art's
    /// address.
    counts: HashMap<*const Node, usize>,
    masks: HashMap<ShownMask<'a>, MaskCopy>,
}

/// The address of the art of an opacity mask, and the copies that its instances and inline graphics show.
type ShownMask<'a> = (*const Node, &'a [Option<usize>]);

struct MaskCopy {
    /// The art before, kept so that no other art gets its address.
    _was: Arc<Node>,
    art: Arc<Node>,
}

impl<'a> ShownCopies<'a> {
    fn new(names: &'a [String]) -> Self {
        Self { names, counts: HashMap::new(), masks: HashMap::new() }
    }

    /// Point the instances and inline graphics in `nodes`, one art, at the copies `shown` gives them.
    fn show_all(&mut self, nodes: &mut [Node], shown: &'a [Option<usize>]) {
        let mut left = shown;
        for n in nodes {
            self.show(n, &mut left);
        }
    }

    /// Point the instances and inline graphics in `n` at the first copies of `left`, and take those off it.
    fn show(&mut self, n: &mut Node, left: &mut &'a [Option<usize>]) {
        each_shown_mut(n, |symbol| {
            let given = *left;
            let Some((copy, rest)) = given.split_first() else { return };
            *left = rest;
            if let Some(copy) = copy {
                symbol.clone_from(&self.names[*copy]);
            }
        });
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
            && let Some(art) = self.mask(&mask.art, left)
        {
            mask.art = art;
        }
        for c in n.children_mut().into_iter().flatten() {
            self.show(Arc::make_mut(c), left);
        }
    }

    /// [`Self::show`] for `art`, the art of an opacity mask. `None` when all in it show the symbols they have.
    fn mask(&mut self, art: &Arc<Node>, left: &mut &'a [Option<usize>]) -> Option<Arc<Node>> {
        let given = *left;
        let (mut own, rest) = given.split_at(self.instances_of_mask(art).min(given.len()));
        *left = rest;
        if own.iter().all(Option::is_none) {
            return None;
        }
        let key = (Arc::as_ptr(art), own);
        if let Some(known) = self.masks.get(&key) {
            return Some(Arc::clone(&known.art));
        }
        let mut copy = (**art).clone();
        self.show(&mut copy, &mut own);
        let copy = Arc::new(copy);
        self.masks.insert(key, MaskCopy { _was: Arc::clone(art), art: Arc::clone(&copy) });
        Some(copy)
    }

    /// The number of instances and inline graphics in `art`, the art of an opacity mask, those in its own
    /// masks included.
    fn instances_of_mask(&mut self, art: &Arc<Node>) -> usize {
        if let Some(known) = self.counts.get(&Arc::as_ptr(art)) {
            return *known;
        }
        let count = self.instances(art);
        self.counts.insert(Arc::as_ptr(art), count);
        count
    }

    fn instances(&mut self, n: &Node) -> usize {
        let mut count = usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })) + inline_graphics(n).count();
        if let Some(mask) = n.extras().mask.as_deref() {
            count = count.saturating_add(self.instances_of_mask(&mask.art));
        }
        for c in n.children().into_iter().flatten() {
            count = count.saturating_add(self.instances(c));
        }
        count
    }
}

/// How deep symbols shown in symbols are fitted. Art is not drawn deeper.
const MAX_NESTED: usize = 4 * vectorcraft_doc::MAX_DEPTH;

/// The most copies made besides the first one of each symbol.
const MAX_ORIENTATIONS: usize = 1024;

/// The most copies made besides the first one of each symbol for all the placements of a file that
/// is placed several times. A thousand sizes of a blend's steps need one for each step and symbol.
const MAX_PLACED_COPIES: usize = 4096;

/// The most turns and sizes of symbols fitted for a placement besides one for each symbol. Symbols
/// nested in symbols can double their number at each level.
const MAX_MET: usize = 65_536;

/// The width factor grows by this fraction to keep fitted guides active beyond the 1e-9 tolerance.
const SLICE_WIDTH_GROWTH: f64 = 1e-8;

/// What a tree of art shows by symbol instances and inline graphics.
#[derive(Default)]
struct Shows<'a> {
    /// Whether an object in it draws in the file's coordinates ([`drawn_in_file`]), so every
    /// placement changes it.
    in_file: bool,
    /// Whether a live shape in it has cut corners.
    cuts_corners: bool,
    /// The appearances in it with effects, which a placement that scales can change.
    effects: Vec<&'a Appearance>,
    /// Each instance and inline graphic, in the order [`vectorcraft_engine_art::each_mut`] visits the objects,
    /// and the graphics in type in the order of its runs.
    shown: Vec<Shown>,
    /// The number of inline graphics in `shown`.
    inline_graphics: usize,
    /// The number of objects in the art, opacity masks and ruler guides included.
    nodes: usize,
}

/// What the 9-slice guides of a symbol cut its art by.
#[derive(Clone, Copy)]
struct Frame {
    guides: SymbolNineSlice,
    /// The transform from the art to its natural size.
    natural: Affine,
    /// The box of the art. `None` when it has none, or when the placement keeps proportions, which
    /// does not use it.
    bounds: Option<Rect>,
}

impl Shows<'_> {
    /// The instances alone.
    fn instances(&self) -> impl Iterator<Item = &Shown> {
        self.shown.iter().filter(|s| !s.inline)
    }
}

/// An instance or an inline graphic in art.
struct Shown {
    /// The symbol's place in the document's list; `None` for one it does not have.
    index: Option<usize>,
    /// The transform of the instance, or of the type that holds the graphic.
    xf: Affine,
    /// Whether it is an inline graphic.
    inline: bool,
    /// Whether it is in an opacity mask that an instance of the art does not place: an unlinked one
    /// outside a graph's design copies ([`MaskScope`]).
    unplaced: bool,
}

/// A symbol as it draws in placed art.
struct Copy {
    index: usize,
    /// How much larger the symbol's natural size is, by width and height.
    size: (f64, f64),
    /// The copy that each instance and inline graphic in its art shows ([`Shows::shown`]); `None` keeps its
    /// symbol.
    shows: Vec<Option<usize>>,
    /// The transforms its live shapes keep the drawn corners of ([`keep_drawn_corners`]). `None` leaves
    /// them live.
    corners: Option<Cuts>,
    /// The placement it is made for.
    placement: Placement,
}

/// The transforms that the corners in a symbol's art are cut for, other than even ones, which leave the
/// corners as they are: that of each cell of its 9-slice guides, or one for the whole art (`None`).
type Cuts = Vec<(Option<SliceCell>, Affine)>;

/// [`Cuts`] with the transforms [`rounded`], to compare them.
type CutKey = Vec<(Option<SliceCell>, Linear)>;

/// The four linear coefficients of a transform, [`rounded`].
type Linear = [u64; 4];

/// A [`Copy`] with its size [`rounded`], to compare copies, and what its art takes of the placement:
/// the transform when it draws in the file's coordinates, else the number [`Fitter::takes`] has for its
/// effects. The last is what its corners are cut for ([`Copy::corners`]).
type Look = (usize, [u64; 2], Vec<Option<usize>>, Option<[u64; 6]>, Option<CutKey>);

/// What an instance or inline graphic shows of a symbol: the symbol and whether type shows it, its slice
/// state, whether its width needs adjustment, whether it keeps cut corners live ([`Fitter::keep_live`]), its
/// linear transform, and what the cells of its guides cut corners for ([`Fitter::cell_cuts`]).
type Met = ((usize, bool), Option<bool>, bool, bool, Linear, CutKey);

/// Where the 9-slice guides of a symbol place the cut corners that its art draws.
struct CellCorners {
    /// The cell of each live shape with cut corners in the art, in the order [`each_mut`] visits them.
    /// `None` for one that no single cell places ([`NineSliceMap::shape_cells`]).
    shapes: Vec<Option<SliceCell>>,
    /// The cells that place those shapes, and the instances of symbols that draw some.
    cells: BTreeSet<SliceCell>,
    /// The box of the art, which the guides cut.
    bounds: Rect,
    /// The guides, for one of the instances. The cells are the same for all of them.
    map: NineSliceMap,
}

impl CellCorners {
    /// Whether `cell` still places a shape whole, and the guides stay where they are, when the box of the
    /// shape changes from `from` to `to`. The corners of a star or polygon also set how far it reaches,
    /// and the box of the art places the guides.
    fn keeps_place(&self, cell: Option<SliceCell>, from: Option<Rect>, to: Option<Rect>) -> bool {
        let (Some(from), Some(to)) = (from, to) else { return false };
        cell.is_some() && self.map.box_cell(to) == cell && reaches_alike(self.bounds, from, to)
    }
}

/// The linear coefficients of `xf`, [`rounded`].
fn linear(xf: Affine) -> Linear {
    let [a, b, c, d, ..] = xf.as_coeffs();
    [a, b, c, d].map(rounded)
}

/// The bytes of effect parameters that count as one more appearance in the work of fitting symbols
/// ([`Fitter::work`]).
const PARAMS_BYTES_PER_LOOK: usize = 4096;

/// How long the parameters of the effects of `ap` are, written as JSON.
fn params_bytes(ap: &Appearance) -> usize {
    ap.effects.iter().chain(ap.items.iter().flat_map(|i| i.effects())).map(|e| e.params.to_string().len()).sum()
}

/// The SHA-256 of a text, which stands for the text in a comparison.
type Digest = [u8; 32];

/// The digest of the parameters of `effects` with their numbers [`rounded`], to compare the placed effects of
/// one symbol. The parameters themselves can be long.
fn effects_key(effects: &[vectorcraft_doc::Effect]) -> Digest {
    use sha2::Digest as _;
    fn rounded_numbers(v: &Value) -> Value {
        match v {
            Value::Number(n) => n.as_f64().map_or(Value::Null, |n| rounded(n).into()),
            Value::Array(list) => list.iter().map(rounded_numbers).collect(),
            Value::Object(map) => map.iter().map(|(key, v)| (key.clone(), rounded_numbers(v))).collect(),
            _ => v.clone(),
        }
    }
    let mut hash = sha2::Sha256::new();
    effects.iter().for_each(|e| hash.update(rounded_numbers(&e.params).to_string()));
    hash.finalize().into()
}

fn cut_key(cuts: &[(Option<SliceCell>, Affine)]) -> CutKey {
    cuts.iter().map(|(cell, xf)| (*cell, linear(*xf))).collect()
}

/// The bits of `v` in units of 1e-10, rounded to a whole number: finer than the difference in scale
/// at which 9-slice guides start to apply. Large values stay apart, and -0 gives the bits of 0.
fn rounded(v: f64) -> u64 {
    ((v * 1e10).round() + 0.0).to_bits()
}

/// Finds the copies of symbols that placed art shows.
struct Fitter<'a> {
    src: &'a Document,
    /// The placement the symbols are being fitted for ([`Self::start`]).
    placement: Placement,
    index: HashMap<&'a str, usize>,
    /// The boxes of the symbols' art, measured as 9-slice scaling measures it.
    boxes: SymbolBoxes<'a>,
    /// Whether `oriented`, `sized` and `cornered` have been found. They apply to uneven placements only.
    found_oriented: bool,
    /// The symbols whose fitting depends on how their instances are turned.
    oriented: BTreeSet<usize>,
    /// The symbols whose instances' sizes affect the guides of nested symbol art.
    sized: BTreeSet<usize>,
    /// The symbols that draw live shapes with cut corners, those in the symbols they show included.
    cornered: BTreeSet<usize>,
    /// Whether the symbols being resolved keep their live corners, because the copies with cut corners
    /// have taken their share of the limits ([`Self::has_room_for`]).
    keep_live: bool,
    /// The copy in this placement for each symbol whose guides apply, its size, [`rounded`], and what the
    /// corners in its cells are cut for, whichever way its instances are turned. Only symbols that show no
    /// other guides are here.
    cell_copies: HashMap<(usize, [u64; 2], CutKey), Option<usize>>,
    read: HashMap<usize, Rc<Shows<'a>>>,
    /// The number in [`Self::placed_effects`] of the effects that a placement gives the art of a symbol, by the
    /// bits of its linear coefficients; `None` when it does not change them.
    effect_fits: HashMap<(usize, [u64; 4]), Option<u64>>,
    /// A number for the effects of the art of each symbol as a placement changes them, by their [`effects_key`].
    placed_effects: HashMap<(usize, Digest), u64>,
    /// The appearances with effects in the art of each symbol, and the work that placing their effects takes.
    looks: HashMap<usize, (Vec<SymbolLook<'a>>, usize)>,
    /// The frame of each symbol an instance was resolved for in this placement; `None` without
    /// guides.
    frames: HashMap<usize, Option<Frame>>,
    /// The instances in the art of the symbols whose guides place it.
    pieces: HashMap<usize, Rc<InstancePieces>>,
    /// The cells that place the cut corners in the art of the symbols with guides.
    cell_corners: HashMap<usize, Rc<CellCorners>>,
    /// The [`weight`] of the symbols copied more than once.
    weights: HashMap<usize, usize>,
    /// The copy in this placement for each [`Met`].
    known: HashMap<Met, Option<usize>>,
    /// The symbols being resolved, each shown in the one before.
    open: Vec<usize>,
    /// The copy that each [`Look`] gives.
    same: HashMap<Look, usize>,
    copies: Vec<Copy>,
    /// The symbols for which a first copy has already been made, by an earlier pass too ([`Spent`]),
    /// and whether that copy is one for cut corners ([`Self::cuts`]). The first of each kind is not an
    /// additional copy, so the copies for corners take nothing from the ones a symbol needs without them.
    copied: BTreeSet<(usize, bool)>,
    /// The number of additional copies.
    copied_again: usize,
    /// The maximum number of additional copies.
    copy_limit: usize,
    /// The total objects in additional copies of symbols.
    copied_nodes: usize,
    /// The maximum number of objects allowed in additional copies.
    copy_node_limit: usize,
    /// The total [`weight`] of additional copies of symbols, in path anchors.
    copied_weight: usize,
    /// The maximum total weight of additional copies.
    copy_weight_limit: usize,
    /// The instances, and the objects split around them, gone through to fit symbols, the
    /// appearances whose effects are placed to see whether they change, and the objects measured
    /// where [`SymbolBoxes`] keeps no box.
    work: u64,
    /// The part of that work gone through only to look for copies with cut corners ([`Self::look`]), which
    /// `work` leaves out: a look that finds none takes nothing from the copies made without them.
    looked: u64,
    /// The most `work` done.
    work_limit: u64,
    /// Whether any fitting limit has been exceeded and the copies are incomplete.
    too_many: bool,
}

impl<'a> Fitter<'a> {
    fn new(src: &'a Document, placement: &Placement) -> Self {
        let mut index = HashMap::new();
        for (i, s) in src.symbols.iter().enumerate() {
            index.entry(s.name.as_str()).or_insert(i);
        }
        let mut fitter = Self {
            src,
            placement: *placement,
            index,
            boxes: src.symbol_boxes().quick(),
            found_oriented: false,
            oriented: BTreeSet::new(),
            sized: BTreeSet::new(),
            cornered: BTreeSet::new(),
            keep_live: false,
            cell_copies: HashMap::new(),
            read: HashMap::new(),
            effect_fits: HashMap::new(),
            placed_effects: HashMap::new(),
            looks: HashMap::new(),
            frames: HashMap::new(),
            pieces: HashMap::new(),
            cell_corners: HashMap::new(),
            weights: HashMap::new(),
            known: HashMap::new(),
            open: vec![],
            same: HashMap::new(),
            copies: vec![],
            copied: BTreeSet::new(),
            copied_again: 0,
            copy_limit: MAX_ORIENTATIONS,
            copied_nodes: 0,
            copy_node_limit: vectorcraft_doc::node::MAX_READ_NODES,
            copied_weight: 0,
            copy_weight_limit: MAX_READ_ANCHORS,
            work: 0,
            looked: 0,
            work_limit: vectorcraft_doc::node::MAX_READ_NODES as u64,
            too_many: false,
        };
        fitter.start(placement);
        fitter
    }

    /// Fit symbols for `placement` from here on, with the copies made so far.
    fn start(&mut self, placement: &Placement) {
        self.placement = *placement;
        self.frames.clear();
        self.known.clear();
        self.cell_copies.clear();
        if !placement.even() && !self.found_oriented {
            self.found_oriented = true;
            self.find_oriented();
        }
    }

    /// Mark symbols with guides, symbols with cut corners and all symbols that show them, even through
    /// cycles.
    fn find_oriented(&mut self) {
        let mut pending: Vec<usize> =
            self.src.symbols.iter().enumerate().filter_map(|(i, s)| self.src.symbol_nine_slice(&s.name).is_some().then_some(i)).collect();
        self.oriented.extend(pending.iter().copied());
        let mut parents = vec![vec![]; self.src.symbols.len()];
        let mut cornered = vec![];
        for index in 0..self.src.symbols.len() {
            let shows = self.read_symbol(index);
            if shows.cuts_corners {
                cornered.push(index);
            }
            for child in shows.shown.iter().filter_map(|s| s.index) {
                parents[child].push(index);
            }
        }
        while let Some(index) = pending.pop() {
            for &parent in &parents[index] {
                // Nested guides need the actual size even through parents without guides.
                self.sized.insert(parent);
                if self.oriented.insert(parent) {
                    pending.push(parent);
                }
            }
        }
        self.cornered.extend(cornered.iter().copied());
        while let Some(index) = cornered.pop() {
            for &parent in &parents[index] {
                if self.cornered.insert(parent) {
                    cornered.push(parent);
                }
            }
        }
    }

    /// The transform of an instance that symbol `index` is fitted for, of the instance's own `xf`: all
    /// of its scale and turn for `exact`, else what the guides and the corners in the symbol depend on.
    fn met(&self, index: usize, xf: Affine, exact: bool) -> Affine {
        if exact {
            let [a, b, c, d, ..] = xf.as_coeffs();
            Affine::new([a, b, c, d, 0.0, 0.0])
        } else if self.placement.even() {
            Affine::IDENTITY
        } else if self.oriented.contains(&index) {
            normalized_linear(xf)
        } else if self.cuts(index) {
            corner_stretch(xf).unwrap_or(Affine::IDENTITY)
        } else {
            Affine::IDENTITY
        }
    }

    /// Whether the copies of symbol `index` are made for the cut corners it draws.
    fn cuts(&self, index: usize) -> bool {
        !self.keep_live && !self.placement.even() && self.cornered.contains(&index)
    }

    /// The transforms that the cells of `map`, which places symbol `index`, cut the corners in them for,
    /// without the cells that leave the corners as they are.
    fn cell_cuts(&mut self, index: usize, map: &NineSliceMap, bounds: Rect) -> Cuts {
        let corners = self.cell_corners(index, map, bounds);
        corners.cells.iter().filter_map(|cell| Some((Some(*cell), corner_stretch(map.slice_cell_xf(*cell))?))).collect()
    }

    /// Where the guides of symbol `index`, whose art has the box `bounds`, place the corners in it, found
    /// the first time only. No cells when finding them would take more than half of the work.
    fn cell_corners(&mut self, index: usize, map: &NineSliceMap, bounds: Rect) -> Rc<CellCorners> {
        if let Some(corners) = self.cell_corners.get(&index) {
            return corners.clone();
        }
        let shows = self.read_symbol(index);
        let mut corners = CellCorners { shapes: vec![], cells: BTreeSet::new(), bounds, map: *map };
        if !self.look(shows.nodes) {
            return Rc::new(corners);
        }
        let instances = self.instance_pieces(index);
        if shows.cuts_corners {
            corners.shapes = map.shape_cells(&CornerPieces::of(&self.src.symbols[index].art, &self.boxes));
            corners.cells.extend(corners.shapes.iter().flatten());
        }
        let shown = map.instance_cells(&instances).into_iter().zip(shows.instances());
        corners.cells.extend(shown.filter(|(_, s)| s.index.is_some_and(|i| self.cornered.contains(&i))).filter_map(|(cell, _)| cell));
        let corners = Rc::new(corners);
        self.cell_corners.insert(index, corners.clone());
        corners
    }

    /// Whether the turns and sizes and the work are within half of their limits, so that a copy for cut corners
    /// can be looked for, among the ones there are when there is no room for another.
    fn may_look_for_cuts(&self) -> bool {
        self.known.len() < self.src.symbols.len() + MAX_MET / 2 && self.work <= self.work_limit / 2
    }

    /// Whether another copy of symbol `index` for its cut corners keeps the additional copies, the turns and
    /// sizes and the work within half of each limit, which leaves the rest to the copies that the file
    /// cannot be placed without.
    fn has_room_for(&mut self, index: usize) -> bool {
        if !self.may_look_for_cuts() {
            return false;
        }
        if !self.copied.contains(&(index, true)) {
            return true;
        }
        let src = self.src;
        let nodes = self.copied_nodes.saturating_add(self.read_symbol(index).nodes);
        if self.copied_again >= self.copy_limit / 2 || nodes > self.copy_node_limit / 2 {
            return false;
        }
        let weight = *self.weights.entry(index).or_insert_with(|| weight(&src.symbols[index].art));
        self.copied_weight.saturating_add(weight) <= self.copy_weight_limit / 2
    }

    /// Cache what a symbol's art shows the first time it is read.
    fn read_symbol(&mut self, index: usize) -> Rc<Shows<'a>> {
        if let Some(shows) = self.read.get(&index) {
            return shows.clone();
        }
        let src = self.src;
        let mut shows = Shows::default();
        self.shows(&src.symbols[index].art, MaskScope::default(), false, &mut shows);
        let shows = Rc::new(shows);
        self.read.insert(index, shows.clone());
        shows
    }

    /// What the art of symbol `index`, which `shows`, takes of the placement ([`Look`]), besides
    /// the changes to its instances. `None` when the placement does not change the art.
    fn takes(&mut self, index: usize, shows: &Shows) -> Option<[u64; 6]> {
        if shows.in_file {
            return Some(self.placement.m.as_coeffs().map(f64::to_bits));
        }
        let m = self.placement.m;
        let [a, b, c, d, ..] = m.as_coeffs();
        if shows.effects.is_empty() || [a, b, c, d] == [1.0, 0.0, 0.0, 1.0] {
            return None;
        }
        let map = [a, b, c, d].map(f64::to_bits);
        let fit = if let Some(fit) = self.effect_fits.get(&(index, map)) {
            *fit
        } else {
            let src = self.src;
            let (looks, work) = self.looks.entry(index).or_insert_with(|| {
                let bytes: usize = shows.effects.iter().map(|ap| params_bytes(ap)).sum();
                (symbol_looks(&src.symbols[index].art), shows.effects.len() + bytes / PARAMS_BYTES_PER_LOOK)
            });
            // Placements that give the symbol the same effects share a copy.
            let fit = placed_symbol_effects(looks, m).map(|effects| {
                let next = self.placed_effects.len() as u64;
                *self.placed_effects.entry((index, effects_key(&effects))).or_insert(next)
            });
            let work = *work;
            self.spend(work);
            self.effect_fits.insert((index, map), fit);
            fit
        };
        fit.map(|fit| [fit, 0, 0, 0, 0, 0])
    }

    /// The frame of symbol `index`, `None` when it has no guides. The art is measured the first
    /// time only.
    fn frame(&mut self, index: usize) -> Option<Frame> {
        if let Some(frame) = self.frames.get(&index) {
            return *frame;
        }
        let symbol = &self.src.symbols[index];
        let frame = self.src.symbol_nine_slice(&symbol.name).map(|guides| {
            let bounds = if self.placement.even() {
                None
            } else {
                self.boxes.art_bounds(&symbol.name).or_else(|| {
                    // A symbol that shows itself or nests too deep has no kept box.
                    let nodes = self.read_symbol(index).nodes;
                    if self.spend(nodes) { symbol.art.geometric_bounds() } else { None }
                })
            };
            Frame { guides, natural: self.src.symbol_natural_xf(&symbol.name), bounds }
        });
        self.frames.insert(index, frame);
        frame
    }

    /// The instances in the art of symbol `index`, measured the first time only.
    fn instance_pieces(&mut self, index: usize) -> Rc<InstancePieces> {
        let (src, boxes) = (self.src, &self.boxes);
        self.pieces.entry(index).or_insert_with(|| Rc::new(InstancePieces::of(&src.symbols[index].art, boxes))).clone()
    }

    /// Count another copy of symbol `index`, whose art has `nodes` objects; false, with `too_many`
    /// set, when the additional copies go past a limit.
    fn copy_again(&mut self, index: usize, nodes: usize) -> bool {
        self.copied_again += 1;
        self.copied_nodes = self.copied_nodes.saturating_add(nodes);
        if self.copied_nodes <= self.copy_node_limit {
            let src = self.src;
            let weight = *self.weights.entry(index).or_insert_with(|| weight(&src.symbols[index].art));
            self.copied_weight = self.copied_weight.saturating_add(weight);
        }
        self.too_many |= self.copied_nodes > self.copy_node_limit || self.copied_weight > self.copy_weight_limit;
        !self.too_many
    }

    /// Add what `n`, in the scope `outer`, shows to `out`; `unplaced` when it is in an opacity mask
    /// that an instance of the art does not place.
    fn shows(&self, n: &'a Node, outer: MaskScope, unplaced: bool, out: &mut Shows<'a>) {
        let scope = outer.at(n);
        out.nodes += 1;
        out.in_file = out.in_file || drawn_in_file(n, scope);
        out.cuts_corners = out.cuts_corners || n.live_shape().is_some_and(LiveShape::cuts_corners);
        let on_path = if let NodeKind::Text(t) = &n.kind { t.type_path_paint.as_deref() } else { None };
        let own: &'a Appearance = &n.appearance;
        out.effects.extend([Some(own), on_path].into_iter().flatten().filter(|ap| has_effects(ap)));
        match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                out.shown.push(Shown { index: self.index.get(symbol.as_str()).copied(), xf: *xf, inline: false, unplaced });
            }
            NodeKind::Text(t) => {
                let index = |art: &InlineArt| self.index.get(art.symbol.as_str()).copied();
                let before = out.shown.len();
                out.shown.extend(inline_graphics(n).map(|art| Shown { index: index(art), xf: t.xf, inline: true, unplaced }));
                out.inline_graphics += out.shown.len() - before;
            }
            _ => {}
        }
        if let Some(mask) = n.extras().mask.as_deref() {
            self.shows(&mask.art, scope.mask_art(), unplaced || !scope.moves(mask), out);
        }
        for c in n.children().into_iter().flatten() {
            self.shows(c, scope, unplaced, out);
        }
    }

    /// The copy for each instance and inline graphic of `shows`, art that the file draws by `xf`. When the
    /// guides of the art apply, `placed` has the cell transform of each instance. With `unmeasured`, for art
    /// that type shows, the size of the instances is not known, and they are fitted as inline graphics are.
    fn resolve_all(&mut self, shows: &Shows, xf: Affine, placed: Option<&[Affine]>, depth: usize, unmeasured: bool) -> Vec<Option<usize>> {
        let mut placed = placed.map(|placed| placed.iter());
        let resolve = |s: &Shown| {
            let cell = placed.as_mut().filter(|_| !s.inline).and_then(Iterator::next);
            let xf = if s.unplaced { s.xf } else { cell.map_or_else(|| xf * s.xf, |cell| *cell) };
            if s.inline || unmeasured { self.resolve_live(s.index?, xf, depth, true) } else { self.resolve(s.index?, xf, depth) }
        };
        shows.shown.iter().map(resolve).collect()
    }

    /// Add `n` to the work done; false, with `too_many` set, when that goes past the limit.
    fn spend(&mut self, n: usize) -> bool {
        self.work = self.work.saturating_add(n as u64);
        self.too_many |= self.work > self.work_limit;
        !self.too_many
    }

    /// Add `n` to [`Self::looked`]; false, with nothing added, when that or the work is past half of the limit
    /// on work then.
    fn look(&mut self, n: usize) -> bool {
        let looked = self.looked.saturating_add(n as u64);
        let fits = looked.max(self.work) <= self.work_limit / 2;
        if fits {
            self.looked = looked;
        }
        fits
    }

    /// [`Self::resolve_shown`] without cut corners: the symbol and the ones it shows get only the copies that
    /// they need for something else.
    fn resolve_live(&mut self, index: usize, xf: Affine, depth: usize, inline: bool) -> Option<usize> {
        let before = std::mem::replace(&mut self.keep_live, true);
        let copy = self.resolve_shown(index, xf, depth, inline);
        self.keep_live = before;
        copy
    }

    /// The copy for an instance of symbol `index` that the file draws by `xf`; `None` when the
    /// symbol draws the same as it is, or shows itself.
    fn resolve(&mut self, index: usize, xf: Affine, depth: usize) -> Option<usize> {
        self.resolve_shown(index, xf, depth, false)
    }

    /// [`Self::resolve`], or the copy for an inline graphic in type that the file draws by `xf` when `inline`
    /// is set. The guides of the symbol do not apply in type. An uneven placement keeps the natural sizes of
    /// the symbols with guides that the graphic's art shows, because the layout of the type, which `xf` does
    /// not have, also sizes and turns them.
    fn resolve_shown(&mut self, index: usize, xf: Affine, depth: usize, inline: bool) -> Option<usize> {
        if self.too_many || depth > MAX_NESTED || self.open.contains(&index) {
            return None;
        }
        let frame = (!inline).then(|| self.frame(index)).flatten();
        if self.too_many {
            return None;
        }
        let measured = frame.and_then(|f| Some((f, f.bounds?)));
        let map = measured.and_then(|(f, bounds)| NineSliceMap::new(f.guides, bounds, f.natural, xf));
        // An instance drawn without its guides needs the placed size itself as its natural size.
        let natural_size = measured.filter(|_| map.is_none()).and_then(|(f, bounds)| {
            let inverse = f.natural.inverse();
            let b = f.natural.transform_rect_bbox(bounds);
            let usable = [b.x0, b.y0, b.x1, b.y1].into_iter().all(f64::is_finite) && b.width() > 1e-9 && b.height() > 1e-9;
            if usable && axis_scales(xf * inverse).is_some() { axis_scales(self.placement.m * xf * inverse) } else { None }
        });
        let mut size = if frame.is_some() { natural_size.unwrap_or_else(|| self.placement.resize(xf)) } else { (1.0, 1.0) };
        let adjust_width = map.is_some()
            && measured.is_some_and(|(f, bounds)| {
                NineSliceMap::new(f.guides, bounds, f.natural * Affine::scale_non_uniform(size.0, size.1), self.placement.m * xf).is_none()
            });
        if adjust_width {
            size.0 *= 1.0 + SLICE_WIDTH_GROWTH;
        }
        let uneven = !self.placement.even();
        let exact = uneven && self.sized.contains(&index) || natural_size.is_some();
        let met = self.met(index, xf, exact);
        // Slice state and width adjustment distinguish instances whose normalized transforms would have matched.
        let sliced = if map.is_some() { Some(true) } else { natural_size.map(|_| false) };
        let cuts = self.cuts(index);
        let cells = map.zip(measured).filter(|_| cuts).map(|(map, (_, bounds))| self.cell_cuts(index, &map, bounds)).unwrap_or_default();
        // A symbol without cut corners has one copy whether or not those around it keep theirs live.
        let keeps_live = self.keep_live && self.cornered.contains(&index);
        let key: Met = ((index, inline), sliced, adjust_width, keeps_live, linear(met), cut_key(&cells));
        if let Some(copy) = self.known.get(&key) {
            return *copy;
        }
        // Without guides in the symbols it shows, sliced art depends only on its size and the cuts in its cells.
        let cut = (cuts && map.is_some() && !self.sized.contains(&index)).then(|| (index, [rounded(size.0), rounded(size.1)], key.5.clone()));
        if let Some(copy) = cut.as_ref().and_then(|cut| self.cell_copies.get(cut)) {
            return *copy;
        }
        if cuts && !self.may_look_for_cuts() {
            return self.resolve_live(index, xf, depth, inline);
        }
        if self.known.len() >= self.src.symbols.len() + MAX_MET {
            self.too_many = true;
            return None;
        }
        let shows = self.read_symbol(index);
        let in_cells = self.sized.contains(&index) || !cells.is_empty();
        let sliced_art = map.filter(|_| in_cells).map(|map| (map, self.instance_pieces(index)));
        // The pieces leave out the inline graphics, which are resolved too.
        let pieces = sliced_art.as_ref().map_or(shows.shown.len(), |(_, pieces)| pieces.len() + shows.inline_graphics);
        if cuts && !self.look(pieces) {
            return self.resolve_live(index, xf, depth, inline);
        }
        if !cuts && !self.spend(pieces) {
            return None;
        }
        let placed = sliced_art.map(|(map, pieces)| map.instance_transforms(&pieces));
        let instances = shows.instances().count();
        debug_assert!(placed.as_ref().is_none_or(|placed| placed.len() == instances), "one transform for each instance in the art");
        let placed = placed.filter(|placed| placed.len() == instances);
        self.open.push(index);
        // The cells do not stretch the corners in sliced art here, so its instances keep those they show.
        let drawn = if uneven && map.is_some() && !in_cells { Affine::IDENTITY } else { met };
        let shown = self.resolve_all(&shows, drawn, placed.as_deref(), depth + 1, inline && uneven);
        self.open.pop();
        if self.too_many || self.known.len() >= self.src.symbols.len() + MAX_MET {
            self.too_many = true;
            return None;
        }
        let takes = self.takes(index, &shows);
        if self.too_many {
            return None;
        }
        let changed = takes.is_some() || size != (1.0, 1.0) || shown.iter().any(Option::is_some);
        let corners = if !uneven || !shows.cuts_corners {
            None
        } else if sliced == Some(true) {
            // A copy that sliced art needs for something else keeps the corners the symbol has.
            (cuts || changed).then_some(cells)
        } else {
            cuts.then(|| corner_stretch(met).map(|xf| (None, xf)).into_iter().collect())
        };
        let copy = if changed || corners.is_some() {
            let look = (index, [rounded(size.0), rounded(size.1)], shown.clone(), takes, corners.as_deref().map(cut_key));
            if let Some(&copy) = self.same.get(&look) {
                Some(copy)
            } else if cuts && !self.has_room_for(index) {
                // No earlier copy has these corners, and the symbols in this one can have taken the room.
                let copy = self.resolve_live(index, xf, depth, inline);
                if self.may_look_for_cuts() {
                    self.known.insert(key, copy);
                }
                return copy;
            } else {
                if self.copied.contains(&(index, cuts)) && self.copied_again >= self.copy_limit {
                    self.too_many = true;
                    return None;
                }
                if !self.copied.insert((index, cuts)) && !self.copy_again(index, shows.nodes) {
                    return None;
                }
                let copy = self.copies.len();
                self.copies.push(Copy { index, size, shows: shown, corners, placement: self.placement });
                self.same.insert(look, copy);
                Some(copy)
            }
        } else {
            None
        };
        self.known.insert(key, copy);
        if let Some(cut) = cut {
            self.cell_copies.insert(cut, copy);
        }
        copy
    }
}

/// Remove translation and uniform size while preserving the relative scales of the axes.
fn normalized_linear(xf: Affine) -> Affine {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let scale = a.abs().max(b.abs()).max(c.abs()).max(d.abs());
    if scale.is_finite() && scale > 0.0 {
        Affine::new([a / scale, b / scale, c / scale, d / scale, 0.0, 0.0])
    } else {
        Affine::new([a, b, c, d, 0.0, 0.0])
    }
}

/// The scale of `xf` along the axes of the art it places, as 9-slice scaling measures an instance;
/// `None` when it flattens the art.
fn axis_scales(xf: Affine) -> Option<(f64, f64)> {
    let [a, b, ..] = xf.as_coeffs();
    let w = a.hypot(b);
    if !w.is_normal() {
        return None;
    }
    let h = xf.determinant().abs() / w;
    h.is_normal().then_some((w, h))
}

/// Whether `xf`, which scales art by `size` along its axes ([`axis_scales`]), scales it by the same
/// amount in every direction.
fn scales_evenly(xf: Affine, (w, h): (f64, f64)) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    (w - h).abs() <= 1e-9 * w && (a * c + b * d).abs() <= 1e-9 * w * h
}

/// The transform that the corners of live shapes placed by `xf` are cut for: the stretch and shear of
/// `xf`. Its translation, turn, reflection and size do not change how the corners are cut. `None` when
/// it is even, which leaves the corners as they are, and when it flattens the shapes.
fn corner_stretch(xf: Affine) -> Option<Affine> {
    let (w, h) = axis_scales(xf).filter(|size| !scales_evenly(xf, *size))?;
    let [a, b, c, d, ..] = xf.as_coeffs();
    Some(normalized_linear(Affine::new([w, 0.0, (a * c + b * d) / w, h, 0.0, 0.0])))
}

/// Make the live shapes with cut corners in symbol art `art` the plain paths that an instance draws,
/// so an uneven placement of the instance stretches their corners. `cuts` are the transforms they are
/// drawn by. `cells` has the cells of the 9-slice guides that place the shapes, when the symbol has
/// guides: a shape keeps the corners it has when no single cell places it, and when the others would take
/// it out of its cell or move the guides ([`CellCorners::keeps_place`]).
fn keep_drawn_corners(art: &mut Node, cuts: &[(Option<SliceCell>, Affine)], cells: Option<&CellCorners>) {
    let mut shapes = cells.into_iter().flat_map(|cells| &cells.shapes);
    each_mut(art, &mut |n| {
        let NodeKind::Path { path, live, .. } = &mut n.kind else { return };
        let Some(mut shape) = live.take_if(|l| l.cuts_corners()) else { return };
        let cell = shapes.next().copied().flatten();
        let cut = cuts.iter().find(|(of, _)| of.is_none() || *of == cell);
        if let Some((of, xf)) = cut
            && let back = xf.inverse()
            && back.is_finite()
            && shape.transform(*xf)
        {
            let mut drawn = shape.to_path();
            drawn.transform(back);
            if of.is_none() || cells.is_some_and(|cells| cells.keeps_place(cell, path.bounds(), drawn.bounds())) {
                *path = drawn;
            }
        }
    });
}

/// Whether a shape of art with the box `art` leaves that box as it is when its own box changes from
/// `from` to `to`.
fn reaches_alike(art: Rect, from: Rect, to: Rect) -> bool {
    let eps = 1e-9 * art.width().max(art.height()).max(1.0);
    // How far each edge lies inside the edge of the art.
    let inside = |b: Rect| [b.x0 - art.x0, b.y0 - art.y0, art.x1 - b.x1, art.y1 - b.y1];
    inside(from).into_iter().zip(inside(to)).all(|(from, to)| to >= -eps && (from > eps || to <= eps))
}

/// A transform that art is placed by, and how it scales the art.
#[derive(Clone, Copy)]
struct Placement {
    m: Affine,
    /// The scale along the art's axes ([`axis_scales`]).
    size: (f64, f64),
}

impl Placement {
    /// `None` when `m` leaves art where it is, or flattens it.
    fn of(m: Affine) -> Option<Self> {
        let size = axis_scales(m).filter(|_| m != Affine::IDENTITY && m.is_finite())?;
        Some(Self { m, size })
    }

    /// Whether it scales art by the same amount in every direction.
    fn even(&self) -> bool {
        scales_evenly(self.m, self.size)
    }

    /// How much larger it makes art that `xf` draws, along that art's own axes: 1 when it does not
    /// resize it.
    fn resize(&self, xf: Affine) -> (f64, f64) {
        let (w, h) = match (axis_scales(xf), axis_scales(self.m * xf)) {
            (Some(from), Some(to)) if !self.even() => (to.0 / from.0, to.1 / from.1),
            _ => self.size,
        };
        if (w - 1.0).abs() > 1e-9 || (h - 1.0).abs() > 1e-9 { (w, h) } else { (1.0, 1.0) }
    }

    /// Place what symbol art `art` draws in the file's coordinates. Its other geometry stays: the
    /// instances place it, the unlinked masks of a graph's design copies included. `masks` is for
    /// all the symbols placed.
    fn place(&self, art: &mut Node, masks: &mut PlacedMasks) {
        if masks.by != self.m {
            (masks.by, masks.drawn, masks.followed) = (self.m, ChangedMasks::default(), ChangedMasks::default());
        }
        place_unlinked_masks(art, self.m, Scaling { stretch_corners: true, ..Default::default() }, &mut masks.moved);
        each_mut_with(art, &mut masks.drawn, &mut |n| {
            transform_pattern_paints(n, self.m);
            place_override_tiles(n, self.m);
        });
        place_symbol_effects(art, self.m, &mut masks.followed);
    }
}

/// The opacity masks that [`Placement::place`] has placed, which the objects that shared them go on
/// sharing, those of other symbols with the same placement included.
#[derive(Default)]
struct PlacedMasks {
    /// The unlinked masks moved.
    moved: TransformedMasks,
    /// The masks whose tiles take the placement `by`.
    drawn: ChangedMasks,
    /// The masks whose effects follow the placement `by`.
    followed: ChangedMasks,
    by: Affine,
}

/// Whether object `n` of a symbol's art, `scope` being the scope of its mask, draws pattern tiles or
/// an unlinked opacity mask in the file's coordinates, which [`Placement::place`] moves.
fn drawn_in_file(n: &Node, scope: MaskScope) -> bool {
    n.extras().mask.as_ref().is_some_and(|mask| !scope.moves(mask))
        || has_tiles(&n.appearance.items)
        || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_ref().is_some_and(|ap| has_tiles(&ap.items)))
        || overrides_tiles(n)
}

/// Whether a fill or stroke of `items` has a pattern paint.
fn has_tiles(items: &[AppearanceItem]) -> bool {
    items.iter().any(|i| is_tiled(i.paint()) || matches!(i, AppearanceItem::Stroke(s) if s.plate_source.as_deref().is_some_and(is_tiled)))
}

fn has_effects(ap: &Appearance) -> bool {
    !ap.effects.is_empty() || ap.items.iter().any(|i| !i.effects().is_empty())
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, Rect, shapes};
    use serde_json::json;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::{Effect, GraphDesign, GraphSpec, OpacityMask, PatternDef, Symbol, SymbolNineSlice, SymbolOverride};

    use super::*;

    fn square(d: &mut Document, paint: Paint) -> Node {
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0))
    }

    fn symbol(d: &mut Document, name: &str, art: Node) {
        d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }

    fn instance(d: &mut Document, name: &str) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
    }

    fn fit(d: &mut Document, nodes: &mut [Node], m: Affine) {
        super::fit(d, nodes, m, "file.place").unwrap();
    }

    /// Naming a template source in an opacity mask that placed objects and a symbol share leaves them one mask.
    #[test]
    fn naming_changed_sources_keeps_opacity_masks_shared() {
        use vectorcraft_doc::{RepeatKind, RepeatSpec, SymbolVariant};

        let mut d = Document::new(100.0, 100.0);
        for name in ["Card", "Changed"] {
            let art = square(&mut d, Paint::None);
            symbol(&mut d, name, art);
        }
        d.set_symbol_variant("Changed", Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(instance(&mut d, "Changed"))], Arc::new(square(&mut d, Paint::None)));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        grid.geometry = vectorcraft_doc::repeater::RepeaterGeometry::Template;
        let mask = OpacityMask::new(Node::new(d.alloc_id(), NodeKind::Repeat(repeat)), true);
        let mut nodes = [0; 3].map(|_| square(&mut d, Paint::None).with_mask(Some(Box::new(mask.clone()))));
        symbol(&mut d, "Masked", nodes[2].clone());

        name_changed_sources(&mut d, &mut nodes);
        let art = |n: &Node| n.extras().mask.as_deref().unwrap().art.clone();
        let named = art(&nodes[0]);
        assert_eq!([&nodes[1], &nodes[2], &*d.symbols[2].art].map(|n| Arc::ptr_eq(&art(n), &named)), [true; 3]);
        let NodeKind::Repeat(repeat) = &named.kind else { panic!("expected a Repeater") };
        assert_eq!(repeat.source[0].name.as_deref(), Some("Card"));
    }

    /// `count` objects that share an opacity mask, whose art is `art`.
    fn masked(d: &mut Document, count: usize, art: Node) -> Vec<Node> {
        let mask = OpacityMask::new(art, true);
        (0..count).map(|_| square(d, Paint::None).with_mask(Some(Box::new(mask.clone())))).collect()
    }

    fn mask_art(n: &Node) -> &Arc<Node> {
        &n.extras().mask.as_deref().unwrap().art
    }

    /// Objects whose shared opacity mask shows a symbol that is copied and renamed for the placement go on sharing it.
    #[test]
    fn objects_that_show_fitted_symbols_go_on_sharing_an_opacity_mask() {
        let mut d = Document::new(100.0, 100.0);
        let mut blurred = square(&mut d, Paint::solid(Color::BLACK));
        blurred.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        symbol(&mut d, "Dot", blurred);
        let tile = instance(&mut d, "Dot");
        d.patterns.push(PatternDef::new("Dots", vec![Arc::new(tile)]));
        let shown = instance(&mut d, "Dot");
        let mut renamed = masked(&mut d, 2, shown);
        // A placed tile shows the symbol too, so the instances show the copy under another name.
        let mut nodes = renamed.clone();
        nodes.push(square(&mut d, pattern_paint("Dots")));
        let mut kept = d.clone();

        fit(&mut d, &mut renamed, Affine::scale(2.0));
        fit(&mut kept, &mut nodes, Affine::scale(2.0));
        assert_eq!([&renamed, &nodes].map(|nodes| shows(mask_art(&nodes[0]))), ["Dot", "Dot 2"]);
        assert_eq!([&renamed, &nodes].map(|nodes| Arc::ptr_eq(mask_art(&nodes[0]), mask_art(&nodes[1]))), [true; 2]);
    }

    /// Objects that share an opacity mask, nested masks included, share its copy when its instances show the same
    /// copies for them, and the instances after the masks take their own.
    #[test]
    fn a_shared_opacity_mask_is_copied_for_the_copies_it_shows() {
        let mut d = Document::new(100.0, 100.0);
        let inner = instance(&mut d, "A");
        let inner = Node::group(d.alloc_id(), masked(&mut d, 2, inner).into_iter().map(Arc::new).collect());
        let mut nodes = masked(&mut d, 4, inner);
        nodes.push(instance(&mut d, "A"));
        let same = mask_art(&nodes[3]).clone();
        let names = ["B", "C"].map(String::from);

        let (b, c) = (Some(0), Some(1));
        show_copies(&mut nodes, &[b, b, b, c, b, b, None, None, c], &names);

        let inner = |n: &Node| [0, 1].map(|i| mask_art(&mask_art(n).children().unwrap()[i]).clone());
        let shown: Vec<_> = nodes[..4].iter().map(|n| inner(n).map(|art| shows(&art).to_string())).collect();
        assert_eq!(shown, [["B", "B"], ["B", "C"], ["B", "B"], ["A", "A"]]);
        assert_eq!(shows(&nodes[4]), "C");
        let [first, second] = inner(&nodes[0]);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!([1, 2].map(|i| Arc::ptr_eq(mask_art(&nodes[0]), mask_art(&nodes[i]))), [false, true]);
        assert!(Arc::ptr_eq(mask_art(&nodes[3]), &same));
    }

    fn shows(n: &Node) -> &str {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => symbol,
            kind => panic!("not an instance: {kind:?}"),
        }
    }

    fn names(d: &Document) -> Vec<&str> {
        d.symbols.iter().map(|s| s.name.as_str()).collect()
    }

    fn art<'a>(d: &'a Document, name: &str) -> &'a Node {
        &d.symbols.iter().find(|s| s.name == name).unwrap().art
    }

    fn fill_xf(n: &Node) -> Affine {
        match n.appearance.fill().unwrap().paint {
            Paint::Pattern { xf, .. } => xf,
            ref paint => panic!("not a pattern: {paint:?}"),
        }
    }

    /// Tiles, unlinked masks and effect distances in nested symbols' art take the placement once,
    /// the geometry the instances place stays, and a symbol that draws the same is left alone.
    #[test]
    fn symbol_art_drawn_in_the_files_coordinates_takes_the_placement() {
        let mut d = Document::new(100.0, 100.0);
        let tile = square(&mut d, Paint::solid(Color::BLACK));
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let mut inner = square(&mut d, pattern_paint("Tile"));
        let mut mask = OpacityMask::new(square(&mut d, pattern_paint("Tile")), true);
        mask.linked = false;
        inner.extras_mut().mask = Some(Box::new(mask));
        inner.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        symbol(&mut d, "Inner", inner);
        let shown = instance(&mut d, "Inner");
        symbol(&mut d, "Outer", shown);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Plain", plain);
        let before = d.symbols[2].clone();
        let mut nodes = vec![instance(&mut d, "Outer"), instance(&mut d, "Plain")];

        let m = Affine::new([2.0, 0.0, 0.0, 2.0, 30.0, 40.0]);
        fit(&mut d, &mut nodes, m);

        let mut all = names(&d);
        all.sort_unstable();
        assert_eq!(all, ["Inner", "Outer", "Plain"]);
        assert_eq!((shows(&nodes[0]), shows(&nodes[1]), shows(art(&d, "Outer"))), ("Outer", "Plain", "Inner"));
        assert_eq!(d.symbols.iter().find(|s| s.name == "Plain"), Some(&before));
        let inner = art(&d, "Inner");
        assert_eq!(inner.geometric_bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
        assert_eq!(fill_xf(inner), m);
        assert_eq!(inner.appearance.effects[0].params["radius"], json!(4.0));
        let mask = &inner.extras().mask.as_ref().unwrap().art;
        assert_eq!(mask.geometric_bounds(), Some(Rect::new(30.0, 40.0, 50.0, 60.0)));
        assert_eq!(fill_xf(mask), m);
    }

    /// Objects of a symbol, and of two symbols, that share an unlinked opacity mask share the placed one.
    #[test]
    fn placed_symbols_go_on_sharing_an_opacity_mask() {
        let mut d = Document::new(100.0, 100.0);
        let tile = square(&mut d, Paint::solid(Color::BLACK));
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let mask = OpacityMask { linked: false, ..OpacityMask::new(square(&mut d, pattern_paint("Tile")), true) };
        for name in ["A", "B"] {
            let members = [0; 2].map(|_| Arc::new(square(&mut d, Paint::None).with_mask(Some(Box::new(mask.clone()))))).to_vec();
            let group = Node::group(d.alloc_id(), members);
            symbol(&mut d, name, group);
        }
        let mut nodes = vec![instance(&mut d, "A"), instance(&mut d, "B")];

        let m = Affine::new([2.0, 0.0, 0.0, 2.0, 30.0, 40.0]);
        fit(&mut d, &mut nodes, m);

        let [a, b] = ["A", "B"].map(|name| [0, 1].map(|i| mask_art(&art(&d, name).children().unwrap()[i])));
        assert_eq!([a[1], b[0], b[1]].map(|art| Arc::ptr_eq(a[0], art)), [true; 3]);
        assert_eq!(a[0].geometric_bounds(), Some(Rect::new(30.0, 40.0, 50.0, 60.0)));
        assert_eq!(fill_xf(a[0]), m);
    }

    /// The instances of a symbol place the unlinked mask of a graph's copy of a design with the copy,
    /// so it does not take the placement a second time. The unlinked mask of another object in the
    /// graph takes it once, and a symbol with masks on design copies only stays as it is.
    #[test]
    fn unlinked_masks_of_graph_design_copies_in_symbol_art_stay() {
        let mut d = Document::new(100.0, 100.0);
        let dot = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Dot", dot);
        let mut masked = |design: bool| {
            let mut bar = square(&mut d, Paint::solid(Color::BLACK));
            let shape = square(&mut d, Paint::solid(Color::BLACK));
            let shown = instance(&mut d, "Dot");
            let mut mask = OpacityMask::new(Node::group(d.alloc_id(), vec![Arc::new(shape), Arc::new(shown)]), true);
            mask.linked = false;
            bar.extras_mut().mask = Some(Box::new(mask));
            bar.extras_mut().graph_design_art = design;
            Arc::new(bar)
        };
        let (only, copy, other) = (masked(true), masked(true), masked(false));
        for (name, members) in [("Copies", vec![only]), ("Mixed", vec![copy, other])] {
            let mut graph = Node::group(d.alloc_id(), members);
            graph.extras_mut().graph = Some(Box::default());
            symbol(&mut d, name, graph);
        }
        let before = d.symbols[1].clone();
        let m = Affine::new([2.0, 0.0, 0.0, 2.0, 30.0, 40.0]);
        {
            let placement = Placement::of(m).unwrap();
            let shows = Fitter::new(&d, &placement).read_symbol(2);
            assert_eq!(shows.shown.iter().map(|s| s.unplaced).collect::<Vec<_>>(), [false, true]);
        }
        let mut nodes = vec![instance(&mut d, "Copies"), instance(&mut d, "Mixed")];

        fit(&mut d, &mut nodes, m);

        assert_eq!((shows(&nodes[0]), shows(&nodes[1])), ("Copies", "Mixed"));
        assert_eq!(d.symbols.iter().find(|s| s.name == "Copies"), Some(&before));
        let shapes = art(&d, "Mixed").children().unwrap().iter().map(|n| {
            let mask = &n.extras().mask.as_ref().unwrap().art;
            mask.children().unwrap()[0].geometric_bounds().unwrap()
        });
        assert_eq!(shapes.collect::<Vec<_>>(), [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(30.0, 40.0, 50.0, 60.0)]);
    }

    /// Effects scale even in symbols nested more deeply than the object depth limit.
    #[test]
    fn deeply_nested_symbol_effects_take_the_placement() {
        let mut d = Document::new(100.0, 100.0);
        let mut blurred = square(&mut d, Paint::solid(Color::BLACK));
        blurred.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        symbol(&mut d, "Symbol 39", blurred);
        for i in (0..39).rev() {
            let shown = instance(&mut d, &format!("Symbol {}", i + 1));
            symbol(&mut d, &format!("Symbol {i}"), shown);
        }
        let mut nodes = vec![instance(&mut d, "Symbol 0")];
        fit(&mut d, &mut nodes, Affine::scale(2.0));
        let mut shown = &nodes[0];
        for _ in 0..40 {
            shown = art(&d, shows(shown));
        }
        assert_eq!(shown.appearance.effects[0].params["radius"], json!(4.0));
    }

    fn with_effects(mut n: Node, effects: &[(&str, Value)]) -> Node {
        n.appearance.effects.extend(effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }));
        n
    }

    /// The numbers under `keys` in the parameters of effect `index` of `n`.
    fn numbers<const N: usize>(n: &Node, index: usize, keys: [&str; N]) -> [f64; N] {
        keys.map(|key| n.appearance.effects[index].params[key].as_f64().unwrap_or(f64::NAN))
    }

    fn assert_near<const N: usize>(got: [f64; N], want: [f64; N], what: &str) {
        assert!(got.iter().zip(want).all(|(got, want)| (got - want).abs() < 1e-9), "{what}: {got:?}, expected {want:?}");
    }

    /// The effects in symbol art follow a turn and an uneven scale: a Transform effect moves along the
    /// placed axes, a shadow falls to the placed side, and only a blur takes the mean scale.
    #[test]
    fn effects_in_symbol_art_follow_a_turn_and_an_uneven_scale() {
        let quarter_turn = Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 0.0]);
        for (m, moved, shadow, blur) in [
            (Affine::scale_non_uniform(1.0, 4.0), [10.0, 12.0], [5.0, 8.0], 6.0),
            (Affine::scale_non_uniform(2.0, 0.5), [20.0, 1.5], [10.0, 1.0], 3.0),
            (quarter_turn, [-3.0, 10.0], [-2.0, 5.0], 3.0),
        ] {
            for place in ["object", "member", "mask"] {
                let mut d = Document::new(100.0, 100.0);
                let effects = [
                    ("stylize.dropShadow", json!({"x": 5, "y": 2, "blur": 0})),
                    ("blur.gaussian", json!({"radius": 3})),
                    ("distort.transform", json!({"moveH": 10, "moveV": 3})),
                ];
                let mut n = with_effects(square(&mut d, Paint::solid(Color::BLACK)), &effects);
                if place == "member" {
                    n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
                } else if place == "mask" {
                    n = masked(&mut d, 1, n).remove(0);
                }
                symbol(&mut d, "Star", n);
                let mut nodes = vec![instance(&mut d, "Star")];
                fit(&mut d, &mut nodes, m);
                let star = art(&d, shows(&nodes[0]));
                let star = match place {
                    "member" => star.children().unwrap()[0].as_ref(),
                    "mask" => mask_art(star).as_ref(),
                    _ => star,
                };
                assert_near(numbers(star, 0, ["x", "y"]), shadow, &format!("{place}, {m:?}: shadow"));
                assert_near(numbers(star, 1, ["radius"]), [blur], &format!("{place}, {m:?}: blur"));
                assert_near(numbers(star, 2, ["moveH", "moveV"]), moved, &format!("{place}, {m:?}: move"));
            }
        }
    }

    /// A turn does not change a blur, so a symbol with only that stays as it is.
    #[test]
    fn a_turn_leaves_a_symbol_whose_effects_have_no_direction() {
        let quarter_turn = Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 0.0]);
        for (id, params, copied) in [("blur.gaussian", json!({"radius": 3}), false), ("stylize.dropShadow", json!({"x": 5, "y": 2}), true)] {
            let mut d = Document::new(100.0, 100.0);
            let n = with_effects(square(&mut d, Paint::solid(Color::BLACK)), &[(id, params)]);
            symbol(&mut d, "Star", n);
            let before = d.symbols[0].art.clone();
            let mut nodes = vec![instance(&mut d, "Star")];
            fit(&mut d, &mut nodes, quarter_turn);
            assert_eq!(!Arc::ptr_eq(&d.symbols[0].art, &before), copied, "{id}");
        }
    }

    /// The Transform effect of a group changes how a move in the group follows an uneven scale, also when the
    /// scale changes neither of the two effects on its own. A random move has the length it has in the file.
    #[test]
    fn a_move_in_a_turned_group_of_symbol_art_follows_an_uneven_scale() {
        for random in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let params = json!({"moveH": 10, "random": random});
            let moved = with_effects(square(&mut d, Paint::solid(Color::BLACK)), &[("distort.transform", params)]);
            let in_file = if random { 10.0 * vectorcraft_doc::random_transform::share(moved.id.0, 2) } else { 10.0 };
            let turned = with_effects(Node::group(d.alloc_id(), vec![Arc::new(moved)]), &[("distort.transform", json!({"rotate": 45}))]);
            symbol(&mut d, "Star", turned);
            let m = Affine::scale_non_uniform(1.0, 4.0);
            let turn = craft_geom::rotate_deg(-45.0);
            let mut nodes = vec![instance(&mut d, "Star")];
            fit(&mut d, &mut nodes, m);
            let star = art(&d, "Star");
            assert_eq!(numbers(star, 0, ["rotate"]), [45.0]);
            let moved = &star.children().unwrap()[0];
            assert_eq!(moved.appearance.effects[0].params["random"], json!(false));
            let [x, y] = numbers(moved, 0, ["moveH", "moveV"]);
            let (got, want) = (turn * Point::new(x, y), m * (turn * Point::new(in_file, 0.0)));
            assert_near([got.x, got.y], [want.x, want.y], &format!("the move that the group turns, random {random}"));
        }
    }

    /// A blur is the same whichever way the art is turned, so placements of one size share a copy.
    #[test]
    fn placements_that_give_the_same_effects_share_a_symbol() {
        let turned = |degrees: f64| craft_geom::rotate_deg(degrees) * Affine::scale(2.0);
        for (id, params, copies) in [("blur.gaussian", json!({"radius": 3}), 1), ("stylize.dropShadow", json!({"x": 5, "y": 2}), 3)] {
            let mut d = Document::new(100.0, 100.0);
            let n = with_effects(square(&mut d, Paint::solid(Color::BLACK)), &[(id, params)]);
            symbol(&mut d, "Star", n);
            let nodes = [instance(&mut d, "Star")];
            let mut fitter = Fitter::new(&d, &Placement::of(turned(10.0)).unwrap());
            let mut shown = Shows::default();
            fitter.shows(&nodes[0], MaskScope::default(), false, &mut shown);
            for degrees in [10.0, 20.0, 30.0] {
                fitter.start(&Placement::of(turned(degrees)).unwrap());
                fitter.resolve_all(&shown, Affine::IDENTITY, None, 0, false);
            }
            assert_eq!(fitter.copies.len(), copies, "{id}");
        }
    }

    /// Objects of two symbols that share an opacity mask share its copy, whose effects follow the placement.
    #[test]
    fn a_mask_with_effects_stays_shared_by_the_symbols_it_is_in() {
        let mut d = Document::new(100.0, 100.0);
        let shadowed = with_effects(square(&mut d, Paint::solid(Color::BLACK)), &[("stylize.dropShadow", json!({"x": 5, "y": 2}))]);
        let mut nodes = vec![];
        for (name, n) in ["A", "B"].into_iter().zip(masked(&mut d, 2, shadowed)) {
            symbol(&mut d, name, n);
            nodes.push(instance(&mut d, name));
        }
        fit(&mut d, &mut nodes, Affine::scale_non_uniform(1.0, 4.0));
        let [a, b] = ["A", "B"].map(|name| mask_art(art(&d, name)));
        assert_near(numbers(a, 0, ["x", "y"]), [5.0, 8.0], "shadow");
        assert!(Arc::ptr_eq(a, b));
    }

    /// Random takes its shares of a move along the axes of the file, and the move it gives turns with the art.
    #[test]
    fn a_random_move_in_symbol_art_turns_with_the_values_it_has_in_the_file() {
        use vectorcraft_doc::random_transform::share;

        let mut d = Document::new(100.0, 100.0);
        let random = json!({"moveH": 40, "moveV": 10, "random": true});
        let n = with_effects(square(&mut d, Paint::solid(Color::BLACK)), &[("distort.transform", random)]);
        let (h, v) = (40.0 * share(n.id.0, 2), 10.0 * share(n.id.0, 3));
        symbol(&mut d, "Star", n);
        let mut nodes = vec![instance(&mut d, "Star")];
        fit(&mut d, &mut nodes, Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 0.0]));
        let star = art(&d, "Star");
        assert_near(numbers(star, 0, ["moveH", "moveV"]), [0.0 - v, h], "move");
        assert_eq!(star.appearance.effects[0].params["random"], json!(false));
    }

    /// A random turn follows a placement by the angle it has in the file. Placements that scale a quarter turn
    /// differently do not share a symbol, though they give the effects the same mean scale.
    #[test]
    fn a_random_turn_in_symbol_art_follows_each_placement_by_its_own_angle() {
        use vectorcraft_doc::random_transform::share;

        let mut d = Document::new(100.0, 100.0);
        let n = square(&mut d, Paint::solid(Color::BLACK));
        let turn = json!({"rotate": 90.0 / share(n.id.0, 4), "random": true});
        symbol(&mut d, "Star", with_effects(n, &[("blur.gaussian", json!({"radius": 3})), ("distort.transform", turn)]));
        let mut nodes = vec![instance(&mut d, "Star")];
        let placements = [Affine::scale_non_uniform(2.0, 4.0), Affine::scale_non_uniform(4.0, 2.0)];
        fit_all(&mut d, &mut nodes, &placements, &mut Spent::default(), "object.expand").unwrap();
        assert_eq!(names(&d), ["Star", "Star 2"]);
        for (name, scales) in [("Star", [200.0, 50.0]), ("Star 2", [50.0, 200.0])] {
            assert_near(numbers(art(&d, name), 1, ["scaleH", "scaleV"]), scales, name);
        }
    }

    /// A blend with random keys that finds no room before its symbol is fitted takes its shares of the values in
    /// the file when it becomes a group later.
    #[test]
    fn a_blend_that_becomes_a_group_after_the_turn_keeps_the_moves_of_the_file() {
        use vectorcraft_doc::random_transform::share;

        let mut d = Document::new(100.0, 100.0);
        let mut blend = random_blend(&mut d, None);
        let first = blend.children().unwrap()[0].id.0;
        Placement::of(Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 0.0])).unwrap().place(&mut blend, &mut PlacedMasks::default());
        symbol(&mut d, "Star", blend);
        let mut nodes = vec![instance(&mut d, "Star")];
        let mut out = Document::new(100.0, 100.0);
        crate::placed::adopt::adopt(&mut out, &d, &mut nodes, "file.place").unwrap();
        let children = art(&out, "Star").children().unwrap();
        assert_near(numbers(&children[0], 0, ["moveH", "moveV"]), [-10.0 * share(first, 3), 40.0 * share(first, 2)], "key");
        assert_near(numbers(&children[1], 0, ["moveH", "moveV"]), [-10.0 * share(0, 3), 40.0 * share(0, 2)], "step");
    }

    /// A blend with two steps between two keys that move at random: instances of the symbol `shown`, or squares.
    fn random_blend(d: &mut Document, shown: Option<&str>) -> Node {
        use vectorcraft_doc::{BlendSpacing, BlendSpec};

        let random = json!({"moveH": 40, "moveV": 10, "random": true});
        let keys = [0.0, 60.0].map(|x| {
            let n = match shown {
                Some(name) => Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((x, 0.0)) }),
                None => {
                    let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
                    Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
                }
            };
            Arc::new(with_effects(n, &[("distort.transform", random.clone())]))
        });
        let spec = BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() };
        Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) })
    }

    /// A blend whose keys move at random becomes a group in placed symbol art. Its keys and steps move as they
    /// do in the file, and those moves turn with the art. The blend in a dynamic symbol stays a blend.
    #[test]
    fn a_blend_with_random_keys_in_symbol_art_turns_with_the_moves_it_has_in_the_file() {
        use vectorcraft_doc::random_transform::share;

        let quarter_turn = Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 0.0]);
        for dynamic in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let blend = random_blend(&mut d, None);
            let [first, last] = [0, 1].map(|key: usize| blend.children().unwrap()[key].id.0);
            symbol(&mut d, "Star", blend);
            d.symbols[0].dynamic = dynamic;
            let mut nodes = vec![instance(&mut d, "Star")];
            fit(&mut d, &mut nodes, quarter_turn);
            let mut out = Document::new(100.0, 100.0);
            for time in 1..=2 {
                crate::placed::adopt::adopt(&mut out, &d, &mut nodes.clone(), "file.place").unwrap();
                assert_eq!(names(&out), ["Star"], "dynamic {dynamic}, time {time}");
            }
            let star = art(&out, "Star");
            assert_eq!(matches!(star.kind, NodeKind::Blend { .. }), dynamic);
            if dynamic {
                continue;
            }
            let children = star.children().unwrap();
            assert_eq!(children.len(), 4);
            // The steps of a blend take the shares of id 0.
            for (n, id) in children.iter().zip([first, 0, 0, last]) {
                let want = [-10.0 * share(id, 3), 40.0 * share(id, 2)];
                assert_near(numbers(n, 0, ["moveH", "moveV"]), want, &format!("the move with the shares of {id}"));
            }
        }
    }

    /// The steps of a blend that becomes a group in placed symbol art show the symbols fitted for them, as the
    /// objects after the blend do.
    #[test]
    fn steps_of_a_random_blend_show_the_fitted_symbols() {
        let mut d = Document::new(100.0, 100.0);
        for (name, radius) in [("Dot", 2), ("Ring", 5)] {
            let blurred = with_effects(square(&mut d, Paint::solid(Color::BLACK)), &[("blur.gaussian", json!({"radius": radius}))]);
            symbol(&mut d, name, blurred);
        }
        let (blend, ring) = (random_blend(&mut d, Some("Dot")), instance(&mut d, "Ring"));
        let star = Node::group(d.alloc_id(), vec![Arc::new(blend), Arc::new(ring)]);
        symbol(&mut d, "Star", star);
        // The tiles keep the symbols as they are in the file, so the placed art shows copies.
        let tile = [instance(&mut d, "Dot"), instance(&mut d, "Ring")].map(Arc::new).to_vec();
        d.patterns.push(PatternDef::new("Dots", tile));
        let mut nodes = vec![instance(&mut d, "Star"), square(&mut d, pattern_paint("Dots"))];

        fit(&mut d, &mut nodes, Affine::scale(3.0));

        let star = art(&d, "Star").children().unwrap();
        let dots: Vec<&str> = star[0].children().unwrap().iter().map(|n| shows(n)).collect();
        assert_eq!(dots, ["Dot 2"; 4]);
        assert_eq!(shows(&star[1]), "Ring 2");
    }

    /// A symbol that a graph's design shows too keeps its definition for the design, which stores its
    /// art in the coordinates of the file, and the placed instance shows a copy.
    #[test]
    fn a_symbol_shown_in_a_graph_design_keeps_its_definition_for_the_design() {
        let mut d = Document::new(100.0, 100.0);
        let mut blurred = square(&mut d, Paint::solid(Color::BLACK));
        blurred.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        symbol(&mut d, "Dot", blurred);
        let design = instance(&mut d, "Dot");
        d.graph_designs.push(GraphDesign { name: "Coin".into(), art: Arc::new(design) });
        let mut graph = Node::group(d.alloc_id(), vec![]);
        graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers: vec![Some("Coin".into())], ..Default::default() }));
        let mut nodes = vec![instance(&mut d, "Dot"), graph];

        fit(&mut d, &mut nodes, Affine::scale(3.0));

        assert_eq!(names(&d), ["Dot", "Dot 2"]);
        assert_eq!((shows(&nodes[0]), shows(&d.graph_designs[0].art)), ("Dot 2", "Dot"));
        let radius = |name: &str| art(&d, name).appearance.effects[0].params["radius"].as_f64();
        assert_eq!((radius("Dot"), radius("Dot 2")), (Some(2.0), Some(6.0)));
    }

    /// A symbol that a pattern tile shows too keeps its definition for the tile, and the placed
    /// instance shows a copy.
    #[test]
    fn a_symbol_shown_in_a_pattern_tile_keeps_its_definition_for_the_tile() {
        let mut d = Document::new(100.0, 100.0);
        let mut blurred = square(&mut d, Paint::solid(Color::BLACK));
        blurred.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        symbol(&mut d, "Dot", blurred);
        let tile = instance(&mut d, "Dot");
        d.patterns.push(PatternDef::new("Dots", vec![Arc::new(tile)]));
        let mut nodes = vec![instance(&mut d, "Dot"), square(&mut d, pattern_paint("Dots"))];

        fit(&mut d, &mut nodes, Affine::scale(3.0));

        assert_eq!(names(&d), ["Dot", "Dot 2"]);
        assert_eq!((shows(&nodes[0]), shows(&d.patterns[0].art[0])), ("Dot 2", "Dot"));
        let radius = |name: &str| art(&d, name).appearance.effects[0].params["radius"].as_f64();
        assert_eq!((radius("Dot"), radius("Dot 2")), (Some(2.0), Some(6.0)));
    }

    /// Type that shows the symbols `names` inline.
    fn type_with(d: &mut Document, names: &[&str]) -> Node {
        let mut t = vectorcraft_doc::TextObject::point((0.0, 0.0).into(), "", Default::default());
        t.runs = names.iter().map(|name| vectorcraft_doc::TextRun::inline(InlineArt::new(*name), Default::default())).collect();
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    }

    /// The symbols that `n` shows inline.
    fn inline(n: &Node) -> Vec<&str> {
        inline_graphics(n).map(|art| art.symbol.as_str()).collect()
    }

    /// The tiles and effect distances in the art of an inline graphic take the placement, in type that is
    /// placed itself, in the art of a symbol and in an opacity mask. An instance of the same symbol shows the
    /// same definition, and a graphic that draws the same keeps its symbol.
    #[test]
    fn the_art_of_inline_graphics_takes_the_placement() {
        let mut d = Document::new(100.0, 100.0);
        let mut dot = square(&mut d, pattern_paint("Tile"));
        dot.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        symbol(&mut d, "Dot", dot);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Plain", plain);
        let label = type_with(&mut d, &["Dot"]);
        symbol(&mut d, "Label", label);
        let mut masked = type_with(&mut d, &["Plain", "Dot"]);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(type_with(&mut d, &["Dot"]), true)));
        let mut nodes = vec![masked, instance(&mut d, "Label"), instance(&mut d, "Dot")];
        // A tile shows the symbol too, so that keeps the definition of the file.
        let tile = instance(&mut d, "Dot");
        d.patterns.push(PatternDef::new("Dots", vec![Arc::new(tile)]));
        nodes.push(square(&mut d, pattern_paint("Dots")));

        let m = Affine::new([3.0, 0.0, 0.0, 3.0, 30.0, 40.0]);
        fit(&mut d, &mut nodes, m);

        assert_eq!(inline(&nodes[0]), ["Plain", "Dot 2"]);
        assert_eq!(inline(&nodes[0].extras().mask.as_ref().unwrap().art), ["Dot 2"]);
        assert_eq!((shows(&nodes[1]), inline(art(&d, "Label"))), ("Label", vec!["Dot 2"]));
        assert_eq!((shows(&nodes[2]), shows(&d.patterns[0].art[0])), ("Dot 2", "Dot"));
        let drawn = |name: &str| (fill_xf(art(&d, name)), art(&d, name).appearance.effects[0].params["radius"].as_f64());
        assert_eq!((drawn("Dot"), drawn("Dot 2")), ((Affine::IDENTITY, Some(2.0)), (m, Some(6.0))));
    }

    /// Type shows a symbol with 9-slice guides at its natural size without the guides, so that size stays as
    /// it is for an inline graphic, and an instance of the symbol gets a copy with the placed size.
    #[test]
    fn inline_graphics_keep_the_natural_size_of_symbols_with_guides() {
        for m in [Affine::scale(2.0), Affine::scale_non_uniform(2.0, 3.0)] {
            let mut d = Document::new(100.0, 100.0);
            let plain = square(&mut d, Paint::solid(Color::BLACK));
            symbol(&mut d, "Panel", plain);
            d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
            let natural = d.symbol_natural_xf("Panel");
            let mut nodes = vec![type_with(&mut d, &["Panel"]), instance(&mut d, "Panel")];
            fit(&mut d, &mut nodes, m);
            assert_eq!((inline(&nodes[0]), shows(&nodes[1])), (vec!["Panel"], "Panel 2"), "{m:?}");
            assert_eq!((d.symbol_natural_xf("Panel"), d.symbol_natural_xf("Panel 2")), (natural, m * natural), "{m:?}");
        }
    }

    /// An instance with 9-slice guides in the art of an inline graphic takes the size of an even placement. A
    /// placement that stretches the file keeps its natural size, also when it changes a blur in that art.
    #[test]
    fn stretched_files_keep_the_natural_size_of_symbols_nested_in_inline_graphics() {
        for (m, size, radius) in [(Affine::scale(2.0), 2.0, 4.0), (Affine::scale_non_uniform(2.0, 8.0), 1.0, 8.0)] {
            let mut d = Document::new(100.0, 100.0);
            let mut panel = square(&mut d, Paint::solid(Color::BLACK));
            panel.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
            symbol(&mut d, "Panel", panel);
            d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
            let shown = instance(&mut d, "Panel");
            symbol(&mut d, "Outer", shown);
            let natural = d.symbol_natural_xf("Panel");
            let mut nodes = vec![type_with(&mut d, &["Outer"])];
            fit(&mut d, &mut nodes, m);
            assert_eq!((inline(&nodes[0]), shows(art(&d, "Outer"))), (vec!["Outer"], "Panel"), "{m:?}");
            assert_eq!(d.symbol_natural_xf("Panel"), Affine::scale(size) * natural, "{m:?}");
            assert_eq!(art(&d, "Panel").appearance.effects[0].params["radius"].as_f64(), Some(radius), "{m:?}");
        }
    }

    /// Copies of a file at several sizes show the inline graphics fitted to their own.
    #[test]
    fn copies_of_a_file_show_inline_graphics_fitted_to_their_placements() {
        let mut d = Document::new(100.0, 100.0);
        let mut blurred = square(&mut d, Paint::solid(Color::BLACK));
        blurred.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        symbol(&mut d, "Dot", blurred);
        let mut nodes = vec![type_with(&mut d, &["Dot"]), instance(&mut d, "Dot")];
        let placements = [Affine::scale(2.0), Affine::scale(3.0)];
        let mut fitted = fit_all(&mut d, &mut nodes, &placements, &mut Spent::default(), "object.expand").unwrap();
        let mut out = Document::new(100.0, 100.0);
        fitted.adopt(&mut out, &d, &mut nodes, "object.expand").unwrap();
        let radii = [0, 1].map(|at| {
            let mut copy = nodes.clone();
            fitted.show(at, &mut copy);
            [inline(&copy[0])[0], shows(&copy[1])].map(|name| art(&out, name).appearance.effects[0].params["radius"].as_f64())
        });
        assert_eq!(radii, [[Some(4.0); 2], [Some(6.0); 2]]);
    }

    /// An instance of a symbol with 9-slice guides scales as a whole when its file is placed at
    /// another size, evenly or not, and its own scaling keeps using the guides.
    #[test]
    fn nine_slice_guides_ignore_the_scale_of_the_placement() {
        for m in [Affine::scale(2.0), Affine::scale_non_uniform(2.0, 3.0), Affine::rotate(0.5) * Affine::scale(2.0)] {
            let mut d = Document::new(100.0, 100.0);
            let plain = square(&mut d, Paint::solid(Color::BLACK));
            symbol(&mut d, "Panel", plain);
            d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
            let mut nodes = vec![instance(&mut d, "Panel")];
            assert!(d.symbol_slice_map("Panel", m).is_some());
            fit(&mut d, &mut nodes, m);
            assert_eq!((names(&d), shows(&nodes[0])), (vec!["Panel"], "Panel"));
            assert!(d.symbol_slice_map("Panel", m).is_none(), "{m:?}");
            assert!(d.symbol_slice_map("Panel", m * Affine::scale_non_uniform(2.0, 1.0)).is_some(), "{m:?}");
        }
    }

    /// An uneven placement keeps a sheared instance that does not use its guides at its natural size.
    #[test]
    fn uneven_placements_keep_sheared_instances_unsliced() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let xf = Affine::new([1.0, 0.5, 0.0, 1.0, 0.0, 0.0]);
        let m = Affine::scale_non_uniform(2.0, 3.0);
        let larger = xf * Affine::scale(2.0);
        let mut nodes = vec![
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf }),
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: larger }),
        ];
        assert!(d.symbol_slice_map("Panel", xf).is_none());
        assert!(d.symbol_slice_map("Panel", larger).is_some());
        fit(&mut d, &mut nodes, m);
        assert!(d.symbol_slice_map(shows(&nodes[0]), m * xf).is_none());
        assert!(d.symbol_slice_map(shows(&nodes[1]), m * larger).is_some());
    }

    /// A shear that would make the fitted guides inactive keeps the original slice state.
    #[test]
    fn a_shear_keeps_sliced_instances_sliced() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let xf = Affine::scale_non_uniform(2.0, 0.5);
        let m = Affine::new([1.0, 0.0, 3f64.sqrt(), 1.0, 0.0, 0.0]);
        let larger = xf * Affine::scale(2.0);
        let mut nodes = vec![
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: larger }),
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf }),
        ];
        let sliced = |d: &Document, nodes: &[Node], m: Affine| {
            [(&nodes[0], larger), (&nodes[1], xf)].map(|(n, xf)| d.symbol_slice_map(shows(n), m * xf).is_some())
        };
        assert_eq!(sliced(&d, &nodes, Affine::IDENTITY), [true, true], "before");
        fit(&mut d, &mut nodes, m);
        assert_eq!(sliced(&d, &nodes, m), [true, true], "after");
    }

    /// Only copies beyond the first for a symbol count toward the additional art limit.
    #[test]
    fn additional_symbol_copies_are_limited_by_their_art_size() {
        let mut d = Document::new(100.0, 100.0);
        let mut plain = square(&mut d, Paint::solid(Color::BLACK));
        plain.extras_mut().mask = Some(Box::new(OpacityMask::new(square(&mut d, Paint::solid(Color::BLACK)), true)));
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let placement = Placement::of(Affine::scale_non_uniform(2.0, 3.0)).unwrap();
        let mut fitter = Fitter::new(&d, &placement);
        fitter.copy_node_limit = 1;
        assert!(fitter.resolve(0, Affine::IDENTITY, 0).is_some());
        assert!(!fitter.too_many);
        assert_eq!(fitter.copied_nodes, 0);
        assert_eq!(fitter.resolve(0, Affine::IDENTITY, 0), Some(0));
        assert!(fitter.resolve(0, Affine::rotate(std::f64::consts::FRAC_PI_2), 0).is_none());
        assert!(fitter.too_many);
    }

    /// Additional copies are limited by the anchors and other content in them as well as by their
    /// objects, counted before they are made.
    #[test]
    fn additional_symbol_copies_are_limited_by_their_content() {
        let mut d = Document::new(100.0, 100.0);
        let mut plain = square(&mut d, Paint::solid(Color::BLACK));
        plain.extras_mut().mask = Some(Box::new(OpacityMask::new(square(&mut d, Paint::solid(Color::BLACK)), true)));
        let content = weight(&plain);
        assert!(content >= 8, "the anchors of the square and of its mask: {content}");
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let placement = Placement::of(Affine::scale_non_uniform(2.0, 3.0)).unwrap();
        let turn = |i: u32| Affine::rotate(f64::from(i) * 0.1);
        let mut fitter = Fitter::new(&d, &placement);
        assert_eq!(fitter.copy_weight_limit, MAX_READ_ANCHORS);
        fitter.copy_weight_limit = 2 * content;
        for i in 0..3 {
            assert_eq!(fitter.resolve(0, turn(i), 0), Some(i as usize));
            assert_eq!((fitter.copied_weight, fitter.too_many), (i as usize * content, false));
        }
        assert_eq!(fitter.resolve(0, turn(3), 0), None);
        assert!(fitter.too_many && fitter.copies.len() == 3);
    }

    /// Ruler guides in symbol art count as objects of its copies.
    #[test]
    fn additional_symbol_copies_count_ruler_guides() {
        let mut d = Document::new(100.0, 100.0);
        let mut children = vec![Arc::new(square(&mut d, Paint::solid(Color::BLACK)))];
        for i in 0..5 {
            let guide = NodeKind::RulerGuide { vertical: true, pos: f64::from(i), angle: 0.0, artboard: None };
            children.push(Arc::new(Node::new(d.alloc_id(), guide)));
        }
        let kind = NodeKind::Layer {
            color: vectorcraft_doc::LayerColor::Preset(0),
            template: false,
            printable: true,
            children,
            clip: false,
            preview: true,
            dim_images: None,
            dim_all_art: false,
        };
        let layer = Node::new(d.alloc_id(), kind);
        symbol(&mut d, "Panel", layer);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let placement = Placement::of(Affine::scale_non_uniform(2.0, 3.0)).unwrap();
        let mut fitter = Fitter::new(&d, &placement);
        fitter.copy_node_limit = 6;
        assert!(fitter.resolve(0, Affine::IDENTITY, 0).is_some());
        assert!(fitter.resolve(0, Affine::rotate(std::f64::consts::FRAC_PI_2), 0).is_none());
        assert!(fitter.too_many);
        assert_eq!(fitter.copied_nodes, 7);
    }

    /// The first fit of a symbol goes through the instances in its art and the groups around them,
    /// not through the pieces its other art would be cut into, and that work is limited too.
    #[test]
    fn the_first_fit_of_a_symbol_does_not_place_its_art() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        // Each gradient square crosses all four guides: placing it makes a clip group in nine cells.
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let mut members: Vec<Arc<Node>> = (0..20).map(|_| Arc::new(square(&mut d, gradient.clone()))).collect();
        members.push(Arc::new(instance(&mut d, "Panel")));
        let outer = Node::group(d.alloc_id(), members);
        symbol(&mut d, "Outer", outer);
        for name in ["Panel", "Outer"] {
            d.set_symbol_nine_slice(name, Some(SymbolNineSlice::default()));
        }
        let xf = Affine::scale(2.0);
        let map = d.symbol_slice_map("Outer", xf).unwrap();
        assert_eq!(map.most_placed(&d.symbols[1].art, &d), 20 * vectorcraft_doc::MAX_SLICE_GROWTH + 2);
        let placement = Placement::of(Affine::scale_non_uniform(2.0, 3.0)).unwrap();
        let mut fitter = Fitter::new(&d, &placement);
        fitter.work_limit = 2;
        assert!(fitter.resolve(1, xf, 0).is_some());
        assert_eq!((fitter.work, fitter.too_many), (2, false));
        let mut fitter = Fitter::new(&d, &placement);
        fitter.work_limit = 1;
        assert_eq!(fitter.resolve(1, xf, 0), None);
        assert!(fitter.too_many && fitter.copies.is_empty());
    }

    /// The inline graphics in the type of a symbol with 9-slice guides count in the work of fitting it, next to
    /// the instances in its art.
    #[test]
    fn fitting_sliced_art_counts_its_inline_graphics() {
        let work = |names: &[&str]| {
            let mut d = Document::new(100.0, 100.0);
            let plain = square(&mut d, Paint::solid(Color::BLACK));
            symbol(&mut d, "Panel", plain);
            let members = vec![square(&mut d, Paint::solid(Color::BLACK)), instance(&mut d, "Panel"), type_with(&mut d, names)];
            let outer = Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect());
            symbol(&mut d, "Outer", outer);
            for name in ["Panel", "Outer"] {
                d.set_symbol_nine_slice(name, Some(SymbolNineSlice::default()));
            }
            let placement = Placement::of(Affine::scale_non_uniform(2.0, 3.0)).unwrap();
            let mut fitter = Fitter::new(&d, &placement);
            assert!(fitter.resolve(1, Affine::scale(2.0), 0).is_some());
            fitter.work
        };
        let [without, with] = [&[][..], &["Panel"; 30]].map(work);
        assert_eq!(with - without, 30);
    }

    /// The art of a symbol that shows itself, which has no kept box, is measured once however many
    /// instances show it, and measuring it counts as work.
    #[test]
    fn symbol_art_without_a_kept_box_is_measured_once() {
        let mut d = Document::new(100.0, 100.0);
        let mut members: Vec<Arc<Node>> = (0..50).map(|_| Arc::new(square(&mut d, Paint::solid(Color::BLACK)))).collect();
        members.push(Arc::new(instance(&mut d, "Loop")));
        let art = Node::group(d.alloc_id(), members);
        let nodes = art.count() as u64;
        symbol(&mut d, "Loop", art);
        d.set_symbol_nine_slice("Loop", Some(SymbolNineSlice::default()));
        let placement = Placement::of(Affine::scale_non_uniform(2.0, 3.0)).unwrap();
        assert!(d.symbol_boxes().quick().art_bounds("Loop").is_none());
        let mut fitter = Fitter::new(&d, &placement);
        for size in 2..12 {
            assert!(fitter.resolve(0, Affine::scale(f64::from(size)), 0).is_some());
        }
        // The group and the instance in it are gone through for each size.
        assert_eq!((fitter.work, fitter.too_many), (nodes + 10 * 2, false));
        let mut fitter = Fitter::new(&d, &placement);
        fitter.work_limit = nodes - 1;
        assert_eq!(fitter.resolve(0, Affine::scale(2.0), 0), None);
        assert!(fitter.too_many && fitter.copies.is_empty());
    }

    /// The work of fitting a symbol for its sizes adds up to a limit, even when every size gives
    /// the same copy.
    #[test]
    fn fitting_a_symbol_for_many_sizes_is_limited() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        let shown = instance(&mut d, "Panel");
        symbol(&mut d, "Outer", shown);
        for name in ["Panel", "Outer"] {
            d.set_symbol_nine_slice(name, Some(SymbolNineSlice::default()));
        }
        let placement = Placement::of(Affine::scale_non_uniform(2.0, 3.0)).unwrap();
        let outer = 1;
        let mut fitter = Fitter::new(&d, &placement);
        fitter.work_limit = 1;
        assert!(fitter.resolve(outer, Affine::scale(2.0), 0).is_some());
        assert_eq!((fitter.work, fitter.too_many), (1, false));
        assert!(fitter.resolve(outer, Affine::scale(2.0), 0).is_some());
        assert_eq!((fitter.work, fitter.too_many), (1, false));
        assert_eq!(fitter.resolve(outer, Affine::scale(3.0), 0), None);
        assert!(fitter.too_many);

        let mut fitter = Fitter::new(&d, &placement);
        let mut work = vec![];
        for size in 2..6 {
            fitter.resolve(outer, Affine::scale(f64::from(size)), 0);
            work.push(fitter.work);
        }
        // The one instance in the outer symbol's art, for each size.
        assert_eq!((work, fitter.too_many), (vec![1, 2, 3, 4], false));
    }

    /// Instances turned differently show copies of their own when the placement scales the art
    /// unevenly, and an instance in another symbol's art is measured as the file draws it.
    #[test]
    fn uneven_placements_fit_nine_slice_symbols_to_the_turn_of_their_instances() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let shown = instance(&mut d, "Panel");
        symbol(&mut d, "Outer", shown);
        let turn = Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
        let turned = |d: &mut Document, name: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: turn });
        let mut nodes = vec![instance(&mut d, "Panel"), turned(&mut d, "Panel"), turned(&mut d, "Outer"), instance(&mut d, "Panel")];
        let m = Affine::scale_non_uniform(2.0, 3.0);
        fit(&mut d, &mut nodes, m);
        assert_eq!(nodes.iter().map(shows).collect::<Vec<_>>(), ["Panel", "Panel 2", "Outer", "Panel"]);
        assert_eq!(shows(art(&d, "Outer")), "Panel 2");
        assert!(d.symbol_slice_map("Panel", m).is_none() && d.symbol_slice_map("Panel 2", m).is_some());
        assert!(d.symbol_slice_map("Panel 2", m * turn).is_none() && d.symbol_slice_map("Panel", m * turn).is_some());
    }

    /// An uneven placement stretches the corners that an instance of a live rectangle shows in the file:
    /// circles, also where the instance itself scales unevenly. Turned instances share a definition, an
    /// even placement leaves the shape live, and so does a shape without cut corners.
    #[test]
    fn uneven_placements_stretch_the_corners_of_live_shapes_in_symbols() {
        let live = |radius: f64| {
            let mut d = Document::new(100.0, 100.0);
            let shape =
                LiveShape::Rectangle { w: 80.0, h: 60.0, radii: [radius; 4], kinds: Default::default(), radii_relative: false, xf: Affine::IDENTITY };
            let mut card = square(&mut d, Paint::solid(Color::BLACK));
            let NodeKind::Path { path, live, .. } = &mut card.kind else { panic!("not a path") };
            (*path, *live) = (shape.to_path(), Some(Box::new(shape)));
            symbol(&mut d, "Card", card);
            let shown = instance(&mut d, "Card");
            symbol(&mut d, "Outer", shown);
            let stretched = Affine::scale_non_uniform(2.0, 1.0);
            let nodes: Vec<Node> =
                [("Card", Affine::IDENTITY), ("Card", Affine::rotate(0.5) * Affine::scale(3.0)), ("Card", stretched), ("Outer", stretched)]
                    .map(|(name, xf)| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf }))
                    .into();
            (d, nodes)
        };
        let (mut d, mut nodes) = live(10.0);
        fit(&mut d, &mut nodes, Affine::scale_non_uniform(4.0, 1.0));
        assert_eq!(nodes.iter().map(shows).collect::<Vec<_>>(), ["Card", "Card", "Card 2", "Outer"]);
        assert_eq!(shows(art(&d, "Outer")), "Card 2");
        // The width and height of the first corner arc in the file, under the transform of an instance.
        let arc = |name: &str, xf: Affine| {
            let art = art(&d, name);
            assert!(art.live_shape().is_none(), "{name}: the placement would cut the corners again");
            let anchors = &art.path_data().unwrap().subpaths[0].anchors;
            let corner = xf * anchors[2].p - xf * anchors[1].p;
            (corner.x.abs(), corner.y.abs())
        };
        let near = |got: (f64, f64), want: f64| (got.0 - want).abs() < 1e-6 && (got.1 - want).abs() < 1e-6;
        assert!(near(arc("Card", Affine::IDENTITY), 10.0), "{:?}", arc("Card", Affine::IDENTITY));
        let stretched = arc("Card 2", Affine::scale_non_uniform(2.0, 1.0));
        assert!((stretched.0 - stretched.1).abs() < 1e-6 && stretched.0 > 1.0, "{stretched:?}");

        for (radius, m) in [(10.0, Affine::scale(4.0)), (0.0, Affine::scale_non_uniform(4.0, 1.0))] {
            let (mut d, mut nodes) = live(radius);
            fit(&mut d, &mut nodes, m);
            assert_eq!(names(&d), ["Card", "Outer"], "a radius of {radius}");
            assert!(matches!(art(&d, "Card").live_shape(), Some(LiveShape::Rectangle { w: 80.0, .. })), "a radius of {radius}");
        }
    }

    /// Instances with the same stretch at different turns share the definition with their corners, and
    /// more stretches than the limits on copies allow for do not stop an uneven placement.
    #[test]
    fn stretched_corners_in_symbols_stay_within_the_limits_on_copies() {
        let mut d = Document::new(100.0, 100.0);
        for name in ["A", "B", "C", "D", "E"] {
            let card = rounded_card(&mut d, (80.0, 60.0), 10.0, Affine::IDENTITY);
            symbol(&mut d, name, card);
        }
        let placement = Placement::of(Affine::scale_non_uniform(4.0, 1.0)).unwrap();
        let mut fitter = Fitter::new(&d, &placement);
        let stretch = Affine::scale_non_uniform(2.0, 1.0);
        for i in 0..300 {
            fitter.resolve(0, Affine::rotate(f64::from(i) * 0.01) * stretch, 0).unwrap();
        }
        assert_eq!(fitter.copies.len(), 1, "one stretch");
        for i in 0..300 {
            for index in 0..5 {
                fitter.resolve(index, Affine::scale_non_uniform(2.0 + f64::from(i), 1.0), 0);
            }
        }
        assert_eq!((fitter.too_many, fitter.copied_again), (false, MAX_ORIENTATIONS / 2));
        assert_eq!(fitter.resolve(0, stretch, 0), Some(0), "a stretch with a copy keeps it");
        assert_eq!(fitter.resolve(0, Affine::scale_non_uniform(301.0, 1.0), 0), None, "a stretch past the half shows the symbol itself");
    }

    /// Past half of the limit on copies, stretched and even instances of any number of symbols with cut
    /// corners add no copies, whether the symbol stays as it is, takes the placement for its tiles or
    /// shows the rounded shape by an instance.
    #[test]
    fn corners_past_the_limit_do_not_add_copies_for_each_symbol() {
        for (what, paint, nested) in
            [("plain", Paint::solid(Color::BLACK), false), ("tiled", pattern_paint("Tile"), false), ("nested", Paint::solid(Color::BLACK), true)]
        {
            let mut d = Document::new(100.0, 100.0);
            let mut placed = vec![];
            for i in 0..6 {
                let mut card = rounded_card(&mut d, (80.0, 60.0), 10.0, Affine::IDENTITY);
                card.appearance = Appearance::basic(paint.clone(), Paint::None, 0.0).into();
                let name = format!("Card {i}");
                symbol(&mut d, &name, card);
                if nested {
                    let shown = instance(&mut d, &name);
                    symbol(&mut d, &format!("Outer {i}"), shown);
                }
                placed.push(d.symbols.len() - 1);
            }
            let placement = Placement::of(Affine::scale_non_uniform(4.0, 1.0)).unwrap();
            let mut fitter = Fitter::new(&d, &placement);
            fitter.copy_limit = 4;
            let mut last = vec![];
            for xf in [Affine::scale_non_uniform(2.0, 1.0), Affine::IDENTITY, Affine::scale_non_uniform(3.0, 1.0)] {
                last = placed.iter().map(|&index| fitter.resolve(index, xf, 0)).collect();
            }
            assert_eq!((fitter.too_many, fitter.copied_again), (false, 2), "{what}");
            for copy in last {
                // Only the tiles need a copy, and it keeps the corners live.
                assert_eq!(copy.map(|copy| fitter.copies[copy].corners.clone()), (what == "tiled").then_some(None), "{what}");
            }
        }
    }

    /// A rounded symbol in the corner cell of a sliced one keeps circular corners in the file, since the
    /// cell does not stretch it with the instance.
    #[test]
    fn corners_in_a_corner_cell_do_not_follow_the_stretch_of_the_instance() {
        let mut d = Document::new(100.0, 100.0);
        let shape =
            LiveShape::Rectangle { w: 80.0, h: 60.0, radii: [10.0; 4], kinds: Default::default(), radii_relative: false, xf: Affine::IDENTITY };
        let mut card = square(&mut d, Paint::solid(Color::BLACK));
        let NodeKind::Path { path, live, .. } = &mut card.kind else { panic!("not a path") };
        (*path, *live) = (shape.to_path(), Some(Box::new(shape)));
        symbol(&mut d, "Card", card);
        let mut frame = square(&mut d, Paint::solid(Color::BLACK));
        frame.transform(Affine::scale(4.0), false);
        let small = Affine::translate((5.0, 5.0)) * Affine::scale(0.05);
        let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: small });
        let panel = Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(inner)]);
        symbol(&mut d, "Panel", panel);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let mut nodes = vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf })];
        fit(&mut d, &mut nodes, Affine::scale_non_uniform(4.0, 1.0));
        let card = art(&d, shows(&art(&d, shows(&nodes[0])).children().unwrap()[1]));
        assert!(card.live_shape().is_none(), "the placement would cut the corners again");
        let anchors = &card.path_data().unwrap().subpaths[0].anchors;
        let corner = anchors[2].p - anchors[1].p;
        assert!((corner.x.abs() - 10.0).abs() < 1e-6 && (corner.y.abs() - 10.0).abs() < 1e-6, "{corner:?}");
    }

    /// A live rectangle with corners of `radius` that lies at `xf`.
    fn rounded_card(d: &mut Document, (w, h): (f64, f64), radius: f64, xf: Affine) -> Node {
        let shape = LiveShape::Rectangle { w, h, radii: [radius; 4], kinds: Default::default(), radii_relative: false, xf };
        let mut card = square(d, Paint::solid(Color::BLACK));
        let NodeKind::Path { path, live, .. } = &mut card.kind else { panic!("not a path") };
        (*path, *live) = (shape.to_path(), Some(Box::new(shape)));
        card
    }

    /// A 40 pt square symbol "Panel" with guides 10 pt from its edges, which holds `members` too.
    fn panel(d: &mut Document, members: Vec<Node>) {
        let mut frame = square(d, Paint::solid(Color::BLACK));
        frame.transform(Affine::scale(4.0), false);
        let art = Node::group(d.alloc_id(), std::iter::once(frame).chain(members).map(Arc::new).collect());
        symbol(d, "Panel", art);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
    }

    /// The width and height of the first corner arc of a rectangle that is no live shape.
    fn first_corner(n: &Node) -> (f64, f64) {
        assert!(n.live_shape().is_none(), "the placement would cut the corners again");
        let anchors = &n.path_data().unwrap().subpaths[0].anchors;
        let corner = anchors[2].p - anchors[1].p;
        (corner.x.abs(), corner.y.abs())
    }

    fn placed_as(d: &mut Document, name: &str, xf: Affine) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf })
    }

    /// The cells of 9-slice guides stretch the corners of the live shapes and symbols in them as the file
    /// draws them: circles in the file, also in a cell that is stretched. A shape across a guide keeps the
    /// corners of the symbol.
    #[test]
    fn stretched_cells_keep_the_corners_that_the_file_draws_in_them() {
        let mut d = Document::new(100.0, 100.0);
        let card = rounded_card(&mut d, (80.0, 60.0), 10.0, Affine::IDENTITY);
        symbol(&mut d, "Card", card);
        let mut members = vec![];
        // In the top left cell, in the top middle one, and across the guide between them.
        for x in [2.0, 16.0, 7.0] {
            members.push(rounded_card(&mut d, (6.0, 8.0), 1.0, Affine::translate((x, 1.0))));
        }
        members.push(placed_as(&mut d, "Card", Affine::translate((16.0, 2.0)) * Affine::scale(0.05)));
        panel(&mut d, members);
        let mut nodes = vec![placed_as(&mut d, "Panel", Affine::scale_non_uniform(3.0, 1.0))];
        fit(&mut d, &mut nodes, Affine::scale_non_uniform(4.0, 1.0));
        let members = art(&d, shows(&nodes[0])).children().unwrap();
        // The middle column is 20 pt wide in the symbol, and 100 pt in the instance. A radius grows by the
        // mean of the two scales, and the corner is a circle in the instance.
        let k = 5.0_f64.sqrt();
        let near = |(w, h): (f64, f64), want: (f64, f64)| (w - want.0).abs() < 1e-6 && (h - want.1).abs() < 1e-6;
        for (what, n, want) in [
            ("a corner cell", &*members[1], (1.0, 1.0)),
            ("the middle column", &*members[2], (k / 5.0, k)),
            ("across a guide", &*members[3], (1.0, 1.0)),
            ("a symbol in the middle column", art(&d, shows(&members[4])), (2.0 * k, 10.0 * k)),
        ] {
            assert!(near(first_corner(n), want), "{what}: {:?}", first_corner(n));
        }
    }

    /// Instances of different sizes share the definition when their guides keep the cells with corners at
    /// one size. Sizes that stretch the corners differently make copies up to half of a limit, and more of
    /// them do not stop the placement.
    #[test]
    fn corners_in_cells_stay_within_the_limits_on_copies() {
        let placement = Placement::of(Affine::scale_non_uniform(4.0, 1.0)).unwrap();
        for (x, several) in [(2.0, false), (16.0, true)] {
            let mut d = Document::new(100.0, 100.0);
            let card = rounded_card(&mut d, (80.0, 60.0), 10.0, Affine::IDENTITY);
            symbol(&mut d, "Card", card);
            let shown = placed_as(&mut d, "Card", Affine::translate((x, 2.0)) * Affine::scale(0.05));
            let own = rounded_card(&mut d, (6.0, 4.0), 1.0, Affine::translate((x, 2.0)));
            panel(&mut d, vec![shown, own]);
            let mut fitter = Fitter::new(&d, &placement);
            for i in 0..2 * MAX_ORIENTATIONS {
                fitter.resolve(1, Affine::scale_non_uniform(2.0 + i as f64 * 0.01, 1.0), 0).unwrap();
            }
            assert!(!fitter.too_many, "a card at {x}");
            if several {
                let half = MAX_ORIENTATIONS / 2;
                assert!((half..half + 4).contains(&fitter.copied_again), "{} copies", fitter.copied_again);
            } else {
                // One of the panel and one of the card.
                assert_eq!((fitter.copies.len(), fitter.copied_again), (2, 0));
            }
        }
    }

    /// An instance turned by half shares the cut corners of an earlier copy when there is no room for
    /// another, and finding the corners in cells takes no more than half of the work.
    #[test]
    fn corners_in_cells_share_copies_and_leave_half_of_the_work() {
        let mut d = Document::new(100.0, 100.0);
        let own = rounded_card(&mut d, (6.0, 8.0), 1.0, Affine::translate((16.0, 1.0)));
        panel(&mut d, vec![own]);
        let placement = Placement::of(Affine::scale_non_uniform(4.0, 1.0)).unwrap();
        let stretch = Affine::scale_non_uniform(3.0, 1.0);
        let mut fitter = Fitter::new(&d, &placement);
        let first = fitter.resolve(0, stretch, 0).unwrap();
        fitter.copied_again = fitter.copy_limit / 2;
        assert_eq!(fitter.resolve(0, Affine::scale(-1.0) * stretch, 0), Some(first), "turned by half");
        let other = fitter.resolve(0, Affine::scale_non_uniform(5.0, 1.0), 0).unwrap();
        assert_eq!(fitter.copies[other].corners, Some(vec![]), "a new stretch without room");

        // A panel whose card, own corners or both need a copy finds the ones there are at any size of the
        // panel that cuts the corners in the same way.
        let mut fitter = Fitter::new(&d, &placement);
        let first = fitter.resolve(0, stretch, 0).unwrap();
        fitter.known.clear();
        fitter.cell_copies.clear();
        fitter.copied_again = fitter.copy_limit / 2;
        assert_eq!(fitter.resolve(0, stretch, 0), Some(first), "an earlier copy with the same corners");
        assert_eq!((fitter.copies.len(), fitter.copied_again), (1, fitter.copy_limit / 2));

        let mut fitter = Fitter::new(&d, &placement);
        fitter.work_limit = 4;
        let copy = fitter.resolve(0, stretch, 0).unwrap();
        assert_eq!((fitter.copies[copy].corners.clone(), fitter.too_many), (Some(vec![]), false), "little work left");
    }

    /// Looking for a copy with cut corners takes nothing from the work of the copies made without them, so a
    /// placement that fits with live corners is made when the look finds nothing or would take too long.
    #[test]
    fn a_look_for_cut_corners_leaves_the_work_for_live_corners() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Plain", plain);
        let mut members = vec![rounded_card(&mut d, (80.0, 60.0), 10.0, Affine::IDENTITY)];
        members.extend((0..3).map(|_| instance(&mut d, "Plain")));
        let board = Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect());
        symbol(&mut d, "Board", board);
        let placement = Placement::of(Affine::scale_non_uniform(4.0, 1.0)).unwrap();
        let stretch = |x: f64| Affine::scale_non_uniform(x, 1.0);

        let mut fitter = Fitter::new(&d, &placement);
        fitter.work_limit = 8;
        assert!(fitter.resolve(1, stretch(3.0), 0).is_some(), "a first copy with cut corners");
        fitter.copied_again = fitter.copy_limit / 2;
        assert_eq!((fitter.resolve(1, stretch(5.0), 0), fitter.too_many), (None, false), "no room for another");
        assert_eq!((fitter.looked, fitter.work, fitter.copies.len()), (3, 3, 1));

        let mut fitter = Fitter::new(&d, &placement);
        fitter.work_limit = 4;
        assert_eq!((fitter.resolve(1, stretch(3.0), 0), fitter.too_many), (None, false), "a look past half of the limit");
        assert_eq!((fitter.looked, fitter.work), (0, 3));
    }

    /// A shape that other corners would take across a guide, such as a star with rounded points, does not
    /// keep its place.
    #[test]
    fn a_shape_keeps_its_place_only_inside_its_cell() {
        let mut d = Document::new(100.0, 100.0);
        panel(&mut d, vec![]);
        let map = d.symbol_slice_map("Panel", Affine::scale_non_uniform(3.0, 1.0)).unwrap();
        let cells = CellCorners { shapes: vec![], cells: BTreeSet::new(), bounds: Rect::new(0.0, 0.0, 40.0, 40.0), map };
        let place = |x0: f64| Some(Rect::new(x0, 2.0, 20.0, 8.0));
        let keeps = |to: f64| cells.keeps_place(Some((1, 0)), place(12.0), place(to));
        assert_eq!([keeps(11.0), keeps(10.0), keeps(9.0)], [true, true, false], "the guide is at 10");
        assert!(!cells.keeps_place(None, place(12.0), place(12.0)), "no cell");
    }

    /// A shape at the edge of the art keeps its own path when other corners would move that edge, which
    /// places the guides.
    #[test]
    fn a_shape_reaches_alike_only_while_the_box_of_the_art_stays() {
        let art = Rect::new(0.0, 0.0, 40.0, 40.0);
        let inside = Rect::new(5.0, 5.0, 10.0, 10.0);
        assert!(reaches_alike(art, inside, Rect::new(4.0, 5.0, 11.0, 10.0)), "inside the art");
        assert!(!reaches_alike(art, inside, Rect::new(-1.0, 5.0, 10.0, 10.0)), "past the edge");
        let edge = Rect::new(0.0, 5.0, 10.0, 10.0);
        assert!(!reaches_alike(art, edge, Rect::new(1.0, 5.0, 10.0, 10.0)), "off the edge");
        assert!(reaches_alike(art, edge, Rect::new(0.0, 6.0, 10.0, 10.0)), "on the edge");
    }

    /// Placements and instances that scale by 1e9 and more keep a copy for each turn.
    #[test]
    fn large_sizes_keep_a_copy_for_each_turn() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let shown = instance(&mut d, "Panel");
        symbol(&mut d, "Outer", shown);
        // The copies of `Outer` for turned instances, each showing the panel fitted to its turn.
        {
            let placement = Placement::of(Affine::scale_non_uniform(2.0, 3.0)).unwrap();
            let mut fitter = Fitter::new(&d, &placement);
            for angle in [0.5, 1.0] {
                let outer = fitter.resolve(1, Affine::rotate(angle) * Affine::scale(1e10), 0).unwrap();
                let panel = fitter.copies[outer].shows[0].unwrap();
                let (got, want) = (fitter.copies[panel].size, placement.resize(Affine::rotate(angle)));
                assert!((got.0 - want.0).abs() < 1e-6 && (got.1 - want.1).abs() < 1e-6, "{angle}: {got:?}, expected {want:?}");
            }
        }
        let turn = Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
        let turned = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: turn });
        let mut nodes = vec![instance(&mut d, "Panel"), turned];
        let m = Affine::scale_non_uniform(1e9, 2e9);
        fit(&mut d, &mut nodes, m);
        assert_eq!((shows(&nodes[0]), shows(&nodes[1])), ("Panel", "Panel 2"));
        // Both turns draw the whole panel at the size of the placement, without its guides.
        assert!(d.symbol_slice_map("Panel", m).is_none() && d.symbol_slice_map("Panel 2", m * turn).is_none());
    }

    /// Nested guides use the transform of the outer cell that draws the inner instance.
    #[test]
    fn uneven_placements_fit_nested_nine_slice_guides() {
        fn inner_instance(d: &Document, name: &str, xf: Affine) -> (String, Affine) {
            let placed = d.symbol_slice_map(name, xf).unwrap().place(art(d, name), d);
            let NodeKind::SymbolInstance { symbol, xf } = &placed.children().unwrap()[1].kind else { panic!("the inner instance stays an instance") };
            (symbol.clone(), *xf)
        }

        let mut d = Document::new(100.0, 100.0);
        let panel = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", panel);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let frame = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let turn = Affine::translate((18.0, 13.0)) * Affine::rotate(30.0_f64.to_radians());
        let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: turn });
        let outer = Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(inner)]);
        symbol(&mut d, "Outer", outer);
        d.set_symbol_nine_slice("Outer", Some(SymbolNineSlice::default()));

        let xf = Affine::scale_non_uniform(3.0, 1.0);
        let m = Affine::scale_non_uniform(2.0, 3.0);
        let mut nodes = vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf })];
        let (name, before) = inner_instance(&d, "Outer", xf);
        let before_map = d.symbol_slice_map(&name, before);
        fit(&mut d, &mut nodes, m);
        let (name, after) = inner_instance(&d, shows(&nodes[0]), m * xf);
        let after_map = d.symbol_slice_map(&name, after);

        for (x, y) in [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (2.6, 5.0), (5.0, 2.6), (7.4, 5.0), (5.0, 7.4)] {
            let p = Point::new(x, y);
            let want = m * before_map.map_or_else(|| before * p, |map| map.map_point(p));
            let got = after_map.map_or_else(|| after * p, |map| map.map_point(p));
            assert!((got - want).hypot() < 1e-6, "{p:?}: {got:?} != {want:?}");
        }
    }

    /// Unused guides do not make ordinary symbols depend on their instances' turns or sizes.
    #[test]
    fn unused_nine_slice_guides_do_not_limit_ordinary_instances() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let mut blurred = square(&mut d, Paint::solid(Color::BLACK));
        blurred.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        symbol(&mut d, "Dot", blurred);
        let mut nodes: Vec<Node> = (0..MAX_ORIENTATIONS + 2)
            .map(|i| {
                let xf = Affine::rotate(i as f64 * 1e-3) * Affine::scale(i as f64 + 1.0);
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf })
            })
            .collect();
        let m = Affine::scale_non_uniform(2.0, 3.0);
        {
            let placement = Placement::of(m).unwrap();
            let mut fitter = Fitter::new(&d, &placement);
            let mut shown = Shows::default();
            for n in &nodes {
                fitter.shows(n, MaskScope::default(), false, &mut shown);
            }
            let copies = fitter.resolve_all(&shown, Affine::IDENTITY, None, 0, false);
            assert!(copies.iter().all(|copy| *copy == Some(0)));
            assert_eq!(fitter.known.len(), 1);
            assert_eq!(fitter.copies.len(), 1);
        }
        fit(&mut d, &mut nodes, m);
        assert_eq!(names(&d), ["Panel", "Dot"]);
        assert!(nodes.iter().all(|n| shows(n) == "Dot"));
        assert!(art(&d, "Dot").appearance.effects[0].params["radius"].as_f64().unwrap() > 2.0);
    }

    /// Instances with the same turn and different uniform sizes share one fitted definition.
    #[test]
    fn uniform_instance_sizes_share_one_nine_slice_orientation() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let mut nodes: Vec<Node> = (0..MAX_ORIENTATIONS + 2)
            .map(|i| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::scale(i as f64 + 1.0) }))
            .collect();
        let m = Affine::scale_non_uniform(2.0, 3.0);
        fit(&mut d, &mut nodes, m);
        assert_eq!(names(&d), ["Panel"]);
        assert_eq!(nodes.iter().filter(|n| shows(n) == "Panel").count(), MAX_ORIENTATIONS + 2);
        assert!(d.symbol_slice_map("Panel", m).is_none());
    }

    /// Nested 9-slice symbols can reuse fitted copies across many different uniform sizes.
    #[test]
    fn uniform_outer_instance_sizes_share_fitted_copies() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let shown = instance(&mut d, "Panel");
        symbol(&mut d, "Outer", shown);
        let mut nodes: Vec<Node> = (0..MAX_ORIENTATIONS + 10)
            .map(|i| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::scale(i as f64 + 2.0) }))
            .collect();
        fit(&mut d, &mut nodes, Affine::scale_non_uniform(2.0, 3.0));
        let mut all = names(&d);
        all.sort_unstable();
        assert_eq!(all, ["Outer", "Panel"]);
        assert_eq!(nodes.iter().filter(|n| shows(n) == "Outer").count(), MAX_ORIENTATIONS + 10);
        assert_eq!(shows(art(&d, "Outer")), "Panel");
    }

    /// Uneven placements of art that needs too many fitted copies fail and leave the art unchanged.
    /// Even placements need one copy for the symbol.
    #[test]
    fn too_many_orientations_are_an_error() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Panel", plain);
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let mut nodes: Vec<Node> = (0..MAX_ORIENTATIONS + 2)
            .map(|i| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::rotate(i as f64 * 1e-3) }))
            .collect();
        let e = super::fit(&mut d, &mut nodes, Affine::scale_non_uniform(2.0, 3.0), "object.expand").unwrap_err();
        assert!(e.to_string().contains("9-slice"), "{e}");
        assert_eq!(names(&d), ["Panel"]);
        assert_eq!(nodes.iter().filter(|n| shows(n) == "Panel").count(), MAX_ORIENTATIONS + 2);
        fit(&mut d, &mut nodes, Affine::scale(2.0));
        assert!(names(&d) == ["Panel"] && d.symbol_slice_map("Panel", Affine::scale(2.0)).is_none());
    }

    /// Copies of a file at several places and sizes share the definitions of the symbols that draw
    /// the same in them, and each shows the ones fitted to its own placement.
    #[test]
    fn copies_of_a_file_show_symbols_fitted_to_their_placements() {
        let mut d = Document::new(100.0, 100.0);
        let mut blurred = square(&mut d, Paint::solid(Color::BLACK));
        blurred.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        symbol(&mut d, "Dot", blurred);
        let tiled = square(&mut d, pattern_paint("Tile"));
        symbol(&mut d, "Tiled", tiled);
        let plain = square(&mut d, Paint::solid(Color::BLACK));
        symbol(&mut d, "Plain", plain);
        let mut nodes = vec![instance(&mut d, "Dot"), instance(&mut d, "Tiled"), instance(&mut d, "Plain")];
        let placements = [Affine::scale(2.0), Affine::translate((5.0, 6.0)) * Affine::scale(2.0), Affine::scale(3.0), Affine::IDENTITY];

        let mut fitted = fit_all(&mut d, &mut nodes, &placements, &mut Spent::default(), "object.expand").unwrap();
        let mut out = Document::new(100.0, 100.0);
        fitted.adopt(&mut out, &d, &mut nodes, "object.expand").unwrap();

        assert_eq!(nodes.len(), 3);
        let mut dots = vec![];
        for (at, m) in placements.iter().enumerate() {
            let mut copy = nodes.clone();
            fitted.show(at, &mut copy);
            dots.push((shows(&copy[0]).to_string(), art(&out, shows(&copy[0])).appearance.effects[0].params["radius"].as_f64().unwrap()));
            assert_eq!(fill_xf(art(&out, shows(&copy[1]))), *m, "copy {at}");
            assert_eq!(shows(&copy[2]), "Plain", "copy {at}");
        }
        assert_eq!(dots.iter().map(|d| d.1).collect::<Vec<_>>(), [4.0, 4.0, 6.0, 2.0]);
        assert_eq!(dots[0], dots[1], "copies of one size share the dot");
        assert_eq!(out.symbols.len(), 3 + 4 + 1, "a dot for each size, tiles for each place, one plain symbol");
    }

    /// The thousand sizes that a blend's steps can have give a symbol as many definitions. The
    /// definitions for all copies of a file count toward one limit, and past it the art stays as it is.
    #[test]
    fn definitions_for_many_copies_of_a_file_are_limited_together() {
        let mut d = Document::new(100.0, 100.0);
        for name in ["Tiled", "Other"] {
            let tiled = square(&mut d, pattern_paint("Tile"));
            symbol(&mut d, name, tiled);
        }
        let mut nodes = vec![instance(&mut d, "Tiled"), instance(&mut d, "Other")];
        let placements: Vec<Affine> = (1..=MAX_PLACED_COPIES / 2 + 2).map(|i| Affine::translate((i as f64, 0.0))).collect();
        let fit = |d: &mut Document, nodes: &mut [Node], placements: &[Affine]| fit_all(d, nodes, placements, &mut Spent::default(), "object.expand");
        let Err(e) = fit(&mut d, &mut nodes, &placements) else { panic!("the copies need too many definitions") };
        assert!(e.to_string().contains("a blend with fewer steps"), "{e}");
        assert_eq!((names(&d), shows(&nodes[0]), shows(&nodes[1])), (vec!["Tiled", "Other"], "Tiled", "Other"));

        fit(&mut d, &mut nodes[..1], &placements[..1000]).unwrap();
        assert_eq!(d.symbols.iter().filter(|s| s.name.starts_with("Tiled")).count(), 1000);
    }

    /// The copies of a file that several passes of one command make count toward each limit together.
    #[test]
    fn passes_of_one_command_share_the_limits() {
        let pass = |places: &[f64], spent: &mut Spent| {
            let mut d = Document::new(100.0, 100.0);
            for name in ["Tiled", "Other"] {
                let tiled = square(&mut d, pattern_paint("Tile"));
                symbol(&mut d, name, tiled);
            }
            let mut nodes = vec![instance(&mut d, "Tiled"), instance(&mut d, "Other")];
            let placements: Vec<Affine> = places.iter().map(|x| Affine::translate((*x, 0.0))).collect();
            fit_all(&mut d, &mut nodes, &placements, spent, "object.expand").map(|_| ())
        };
        let mut spent = Spent::default();
        pass(&[1.0, 2.0], &mut spent).unwrap();
        assert_eq!((spent.copied_again, spent.copied_nodes), (2, 2), "one definition of each symbol is not counted");
        let weight = spent.copied_weight;
        assert!(weight > 0);
        pass(&[3.0], &mut spent).unwrap();
        assert_eq!((spent.copied_again, spent.copied_nodes, spent.copied_weight), (4, 4, weight * 2));

        // Room for the two definitions of one more place.
        spent.copied_again = MAX_PLACED_COPIES - 2;
        pass(&[4.0], &mut spent).unwrap();
        let symbols = || BTreeSet::from([(0, false), (1, false)]);
        let full = [
            ("definitions", spent),
            ("objects", Spent { copied: symbols(), copied_nodes: vectorcraft_doc::node::MAX_READ_NODES, placements: 1, ..Default::default() }),
            ("anchors", Spent { copied: symbols(), copied_weight: MAX_READ_ANCHORS, placements: 1, ..Default::default() }),
            ("work", Spent { copied: symbols(), work: vectorcraft_doc::node::MAX_READ_NODES as u64 + 1, placements: 1, ..Default::default() }),
        ];
        for (what, mut spent) in full {
            let e = pass(&[5.0], &mut spent).unwrap_err().to_string();
            assert!(e.contains("a blend with fewer steps"), "{what}: {e}");
        }
    }

    /// Effects on the path of type in symbol art scale with the placement.
    #[test]
    fn effects_on_type_paths_in_symbol_art_scale() {
        let mut d = Document::new(100.0, 100.0);
        let mut ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        ap.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        let mut label = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "A", Default::default());
        label.type_path_paint = Some(Box::new(ap));
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(label)));
        symbol(&mut d, "Label", n);
        let mut nodes = vec![instance(&mut d, "Label")];
        fit(&mut d, &mut nodes, Affine::scale(2.0));
        let NodeKind::Text(t) = &art(&d, "Label").kind else { panic!("the label stays type") };
        assert_eq!(t.type_path_paint.as_ref().unwrap().effects[0].params["radius"], json!(4.0));
    }

    /// The pattern paints an instance puts on its symbol's art move with the placement.
    #[test]
    fn override_tiles_take_the_placement() {
        let mut d = Document::new(100.0, 100.0);
        let mut n = instance(&mut d, "Star");
        n.extras_mut().symbol_overrides = vec![SymbolOverride { fill: Some(pattern_paint("Tile")), ..Default::default() }];
        let m = Affine::new([2.0, 0.0, 0.0, 2.0, 30.0, 40.0]);
        let n = vectorcraft_engine_art::placed(n, m);
        let Some(Paint::Pattern { xf, .. }) = n.extras().symbol_overrides[0].fill else { panic!("the override keeps its pattern") };
        assert_eq!(xf, m);
        assert_eq!(n.art_stroke_scale(), 2.0);
    }

    /// A symbol that shows itself is fitted once, and the instance in its art keeps showing it as
    /// it was.
    #[test]
    fn a_symbol_that_shows_itself_is_fitted_once() {
        let mut d = Document::new(100.0, 100.0);
        d.patterns.push(PatternDef::new("Tile", vec![]));
        let tiled = square(&mut d, pattern_paint("Tile"));
        let own = instance(&mut d, "Loop");
        let art = Node::group(d.alloc_id(), vec![Arc::new(tiled), Arc::new(own)]);
        symbol(&mut d, "Loop", art);
        let mut nodes = vec![instance(&mut d, "Loop")];
        let m = Affine::translate((5.0, 6.0));
        fit(&mut d, &mut nodes, m);
        assert_eq!((names(&d), shows(&nodes[0])), (vec!["Loop", "Loop 2"], "Loop 2"));
        let kids = self::art(&d, "Loop 2").children().unwrap();
        assert_eq!((fill_xf(&kids[0]), shows(&kids[1])), (m, "Loop"));
    }
}
