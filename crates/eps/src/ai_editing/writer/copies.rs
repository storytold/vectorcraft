//! How many anchors and names the copies of art hold, and the definitions there was no room for.
//!
//! The object limit counts a path by its subpaths, as the reader does, so a path of many anchors is
//! one object however large it is. The document's own paths are each written as often as the document
//! holds them, but a symbol instance written as its art, an inline graphic, a brushed stroke written
//! as its brush's art and a pattern fill written as its tiles repeat the paths of one symbol, brush or
//! pattern. The anchors of these copies have a limit of their own ([`MAX_COPIED_ANCHORS`]), which the
//! document's own art doesn't count against. The type in a copy counts too: by the bytes of its text
//! ([`type_size`]) where it is written as type, and by the anchors of its outlines where it is written
//! as those. A long text that a copy can't be written without (the name of a swatch it is painted
//! with or of its graphic style, a linked file's path, the changes of a dynamic instance) counts by
//! its bytes too ([`long_text`]), and so does each line that places a stop of a gradient past the
//! second ([`gradient_lines`]). A copy of a symbol's art with a path, an image or type past the limit
//! is left out whole ([`Writer::copy_whole`]). The pieces of a brush and the tiles of a pattern are left
//! out object by object. The names of the objects in copies have a limit of their own
//! ([`MAX_COPIED_NAMES`]), past which an object is written without its name.
//!
//! The copies that Transform effects, repeats and blends make count by their anchors, their type and the
//! lines of their gradients, before any art is written when baking makes them
//! ([`vectorcraft_effects::with_copied_anchor_limit`]) and as the object is written otherwise
//! ([`Writer::expanded_in_room`]). They count the anchors of the paths copied: a stroke written as its
//! outline adds none, and each piece of the outline is an object toward the object limit. Their other
//! long texts count only in a copy of symbol, brush or pattern art. Their names count as those of the
//! other copies do: a name written more often than objects of the document have it is a copy's
//! ([`Writer::own_names`]). An object whose own copies don't fit is written without them, or left out
//! with the copy of a symbol's art it is in.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, PathEl, Point, Rect, Shape, SubPath, Vec2, shapes};
use craft_pathops::BoolOp;
use vectorcraft_brush::{Brush, type_size};
use vectorcraft_color::Paint;
use vectorcraft_doc::live::{EnvelopeKind, gradient_lines, paint_lines, with_copy_room_of, without_copies};
use vectorcraft_doc::swatches::{walk_with_mask_uses, walk_with_masks_once};
use vectorcraft_doc::{
    ChangedMasks, Document, FillLayer, LinkInfo, Node, NodeId, NodeKind, PatternDef, RepeatKind, StrokeLayer, SymbolBoxes, TextKind,
};
use vectorcraft_effects::{BakedCopies, noting_incomplete_effects_as_drawn, with_copied_anchor_limit, written_anchors};

use super::images::placed_folder;
use super::meshes::PLACES;
use super::texts::TextMark;
use super::{Charges, INCOMPLETE_EFFECTS, MAX_NEST, OBJECT_LIMIT, Writer, Xy};

/// The most anchors the copies of art hold in all: 400 copies of a path of 10,000 anchors, or 40 of
/// one of 100,000. An anchor of a curve takes 63 to 75 bytes in most drawings, so the copies take up
/// to about 300 MB of the data. The reader opens at least 512 MiB of data on a 64-bit computer, and
/// 256 MiB in a 32-bit or web build ([`crate::import::ai::MIN_DATA`]), which the copies alone can pass.
pub(in crate::ai_editing) const MAX_COPIED_ANCHORS: usize = 4_000_000;

/// The most bytes the names of the objects and layers in copies of art hold in all. A name is written
/// as an XML id of up to five times its bytes, numbered, and each id is kept until the save ends.
pub(in crate::ai_editing) const MAX_COPIED_NAMES: usize = 4_000_000;

/// The bytes of a text in a copy that count as part of its object, which has a limit of its own
/// ([`long_text`]).
pub(in crate::ai_editing) const SHORT_TEXT: usize = 64;

/// The copies made hold at most this many times the anchors that may be written, and one copy more.
/// Copies are made and not written when they don't fit, or when a clipping object cuts them away.
const MADE_LIMITS: usize = 4;

/// The anchors that the outlines of a byte of text are taken to hold before the text is laid out,
/// for type written as its outlines. It only decides whether a copy is still laid out once room is
/// scarce ([`Writer::last_room`]); what is charged is what is written.
const OUTLINE_ANCHORS: usize = 32;

#[cfg(test)]
thread_local! {
    /// How many type objects have been laid out on this thread, to be written as their outlines.
    pub(in crate::ai_editing) static TYPE_OUTLINED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many type objects with Dynamic Text have been laid out on this thread for the sizes they
    /// are drawn at, to be written as type.
    pub(in crate::ai_editing) static TYPE_FITTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// [`MAX_COPIED_ANCHORS`] for the writers made on this thread.
    pub(in crate::ai_editing) static COPIED_ANCHOR_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COPIED_ANCHORS) };
    /// [`MAX_COPIED_NAMES`] for the writers made on this thread.
    pub(in crate::ai_editing) static COPIED_NAME_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COPIED_NAMES) };
    /// How many times the art of a symbol's or pattern's definition has been written on this thread.
    pub(in crate::ai_editing) static DEFINITIONS_WRITTEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many symbol instances have had their art placed on this thread, to be written as that art.
    pub(in crate::ai_editing) static INSTANCES_PLACED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many pieces of the art of brushes have been made on this thread.
    pub(in crate::ai_editing) static PIECES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many tiles of pattern fills written as their tiles have been made on this thread.
    pub(in crate::ai_editing) static TILES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many anchors the regions that those tiles were cut to had, in all.
    pub(in crate::ai_editing) static TILE_CLIP_ANCHORS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The bytes of long names ([`long_names`]) in the copies of symbols' art and the pieces of brushes
    /// made on this thread to write them.
    pub(in crate::ai_editing) static NAMES_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`Writer::max_copied_anchors`] of a new writer.
pub(in crate::ai_editing) fn copied_anchor_limit() -> usize {
    #[cfg(test)]
    {
        COPIED_ANCHOR_LIMIT.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        MAX_COPIED_ANCHORS
    }
}

/// [`Writer::max_copied_names`] of a new writer.
pub(super) fn copied_name_limit() -> usize {
    #[cfg(test)]
    {
        COPIED_NAME_LIMIT.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        MAX_COPIED_NAMES
    }
}

/// What a text of `bytes` bytes in a copy counts beside the anchors of paths: a byte as one, past
/// the first [`SHORT_TEXT`].
pub(super) fn long_text(bytes: usize) -> usize {
    bytes.saturating_sub(SHORT_TEXT)
}

/// [`long_text`] of what a placed file is written with of `link`: its path, twice, and its folder
/// relative to the document's ([`placed_folder`]).
pub(super) fn link_text(link: &LinkInfo) -> usize {
    let folder = placed_folder(link).map_or(0, |f| long_text(f.len()));
    long_text(link.path.len()).saturating_mul(2).saturating_add(folder)
}

/// The name of the color or gradient swatch that `paint` is linked to.
fn swatch_name(paint: &Paint) -> Option<&str> {
    match paint {
        Paint::Solid { swatch, .. } => swatch.as_deref(),
        Paint::Gradient(g) => g.swatch.as_deref(),
        Paint::Pattern { .. } | Paint::None => None,
    }
}

/// The room there was for a definition whose art didn't all fit: the room for objects when it held
/// too many of them, and the room for the anchors of copies when it held too many of those.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Shortfall {
    objects: Option<usize>,
    anchors: Option<usize>,
    /// The objects of the definitions written by then ([`Writer::definition_objects`]). A definition
    /// takes less room once one it uses is written.
    defined: usize,
    /// How many definitions were being written around it when a symbol in its art was too deep to be
    /// defined ([`Writer::depth_refusals`]), so its art was written instead.
    deep: Option<usize>,
    /// How many times its art was written.
    tries: u32,
    /// Whether its art held too many objects the last time it was written.
    lacked_objects: bool,
}

impl Shortfall {
    /// Whether the definition's art held more objects than there was room for the last time it was
    /// written. One that has fit its objects since then lacks only the room for its copied anchors.
    pub(super) fn lacked_objects(&self) -> bool {
        self.lacked_objects
    }
}

/// How many times the art of a definition is written, in all, for others written since it fell short,
/// and the story of a thread for frames that fell short ([`Writer::styled_frame`]).
pub(super) const MAX_TRIES: u32 = 8;

/// The anchors of `subpaths`.
pub(super) fn anchor_count<'a>(subpaths: impl IntoIterator<Item = &'a SubPath>) -> usize {
    subpaths.into_iter().fold(0, |n, sp| n.saturating_add(sp.anchors.len()))
}

/// The ids of `doc`'s symbol instances, on its layers and in its symbols' and patterns' art, their
/// opacity masks' art included. Baking replaces an instance with live effects by its art, which keeps
/// the instance's id. An id that another kind of object has too is not among them, nor is id 0, which
/// the pieces of a brush and the tiles of a pattern have.
pub(in crate::ai_editing) fn instance_ids(doc: &Document) -> HashSet<NodeId> {
    let roots = || doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| p.art.iter()));
    let instance = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. });
    let (mut ids, mut seen) = (HashSet::new(), HashSet::new());
    for n in roots() {
        walk_with_masks_once(n, &mut seen, &mut |n| {
            if instance(n) && n.id != NodeId(0) {
                ids.insert(n.id);
            }
        });
    }
    if !ids.is_empty() {
        seen.clear();
        for n in roots() {
            walk_with_masks_once(n, &mut seen, &mut |n| {
                if !instance(n) {
                    ids.remove(&n.id);
                }
            });
        }
    }
    ids
}

/// How many objects and layers of `doc`, whose brushes are `brushes`, have each name, in each place that
/// one is written ([`Writer::art_place`]): on its layers and in its patterns' and brushes' art, and in its
/// symbols' art. Those in the art of opacity masks count too. A name that one of `stand_ins` stands for
/// counts in its place.
pub(in crate::ai_editing) fn own_names<'a>(
    doc: &'a Document,
    brushes: &'a [Brush],
    stand_ins: &'a StandIns,
) -> HashMap<&'a str, [usize; 2 * PLACES]> {
    let global = doc.layers.iter().chain(doc.patterns.iter().flat_map(|p| p.art.iter())).map(|n| &**n);
    let roots = global.chain(brushes.iter().flat_map(Brush::art)).map(|n| (n, 0)).chain(doc.symbols.iter().map(|s| (&*s.art, PLACES)));
    let mut names: HashMap<&str, [usize; 2 * PLACES]> = HashMap::new();
    for (n, place) in roots {
        walk_with_mask_uses([n], &mut |n, uses| {
            if let Some(name) = n.name.as_deref() {
                let name = stand_ins.long(name).map_or(name, |long| &**long);
                let places = names.entry(name).or_default().iter_mut().skip(place).take(PLACES);
                places.for_each(|left| *left = left.saturating_add(uses));
            }
        });
    }
    names
}

/// The bytes of the names in `n`, itself and its opacity masks' art included, that are longer than
/// [`SHORT_TEXT`]. The others hold no more than the objects they name.
pub(super) fn long_names(n: &Node) -> usize {
    let mut bytes = 0_usize;
    walk_with_mask_uses([n], &mut |n, uses| {
        if let Some(name) = n.name.as_deref().filter(|name| name.len() > SHORT_TEXT) {
            bytes = bytes.saturating_add(name.len().saturating_mul(uses));
        }
    });
    bytes
}

/// Each name in `n` that [`long_names`] counts becomes what `short` gives for it, the same each time. `masks`:
/// for the opacity masks of one call or of several with the same `short`.
fn shorten_names(n: &mut Node, masks: &mut ChangedMasks, short: &mut dyn FnMut(&str) -> String) {
    if let Some(name) = n.name.as_mut().filter(|name| name.len() > SHORT_TEXT) {
        *name = short(name);
    }
    if let Some(mask) = n.extras_if_any().and_then(|x| x.mask.as_mut()) {
        let shortened = masks.changed(&mask.art, |art, masks| {
            let mut art = Node::clone(art);
            shorten_names(&mut art, masks, short);
            Some(Arc::new(art))
        });
        if let Some(art) = shortened {
            mask.art = art;
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        shorten_names(Arc::make_mut(c), masks, short);
    }
}

/// Short names, each of which stands for a long one until it is written ([`Writer::name_in_room`]).
#[derive(Clone)]
pub(in crate::ai_editing) struct StandIns {
    /// The long names, by the short ones.
    names: HashMap<String, Arc<str>>,
    /// The short names, by the long ones.
    shorts: HashMap<Arc<str>, String>,
    /// Drawn at random and part of each short name, so that no object of a document has one.
    mark: u64,
}

impl Default for StandIns {
    fn default() -> Self {
        Self { names: HashMap::new(), shorts: HashMap::new(), mark: RandomState::new().hash_one(0) }
    }
}

impl StandIns {
    /// The short name that stands for `name`: always the same, so that art with the same names still
    /// compares alike.
    fn add(&mut self, name: &str) -> String {
        if let Some(short) = self.shorts.get(name) {
            return short.clone();
        }
        let (short, long) = (format!("\u{1}{:x}.{}", self.mark, self.names.len()), Arc::<str>::from(name));
        self.names.insert(short.clone(), long.clone());
        self.shorts.insert(long, short.clone());
        short
    }

    /// The name that `short` stands for.
    pub(in crate::ai_editing) fn long(&self, short: &str) -> Option<&Arc<str>> {
        self.names.get(short)
    }
}

/// `doc` with short names in place of its objects' and layers' long ones ([`long_names`]), on its layers
/// and in the art of its symbols and patterns, and the names they stand for. Effects, repeats and blends
/// then copy the short ones as the document is baked. The names that a repeat finds its sources by stay
/// ([`finds_by_name`]).
pub(in crate::ai_editing) fn without_long_names(doc: &Document) -> (Cow<'_, Document>, StandIns) {
    let (mut stand_ins, mut masks) = (StandIns::default(), ChangedMasks::default());
    let mut short = Cow::Borrowed(doc);
    for (i, n) in doc.layers.iter().enumerate() {
        if let Some(n) = shortened(n, false, &mut stand_ins, &mut masks) {
            short.to_mut().layers[i] = n;
        }
    }
    for (i, s) in doc.symbols.iter().enumerate() {
        if let Some(n) = shortened(&s.art, false, &mut stand_ins, &mut masks) {
            let short = short.to_mut();
            short.keep_inline_sizes_of(doc);
            short.symbols[i].art = n;
        }
    }
    for (i, p) in doc.patterns.iter().enumerate() {
        for (j, n) in p.art.iter().enumerate() {
            if let Some(n) = shortened(n, false, &mut stand_ins, &mut masks) {
                short.to_mut().patterns[i].art[j] = n;
            }
        }
    }
    (short, stand_ins)
}

/// `n` with a name of `stand_ins` in place of each long one in it, its opacity masks' art included, or
/// `None` when it has none. `n` itself keeps its name with `keep`. `masks`: for the opacity masks of all the
/// art that gets names of the same `stand_ins`.
fn shortened(n: &Node, keep: bool, stand_ins: &mut StandIns, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
    let mask = n.extras().mask.as_ref().and_then(|m| masks.changed(&m.art, |art, masks| shortened(art, false, stand_ins, masks)));
    let members = n.children().into_iter().flatten().map(|c| shortened(c, finds_by_name(n, c), stand_ins, masks)).collect();
    let changed = crate::ai_editing::with_parts(n, mask, members);
    let Some(name) = n.name.as_deref().filter(|name| !keep && name.len() > SHORT_TEXT) else { return changed };
    let mut n = changed.map_or_else(|| n.clone(), Arc::unwrap_or_clone);
    n.name = Some(stand_ins.add(name));
    Some(Arc::new(n))
}

/// Is the name of `c`, a member of `n`, one that finds it among the sources of a repeat: by the areas of
/// a Repeater's template, or as that of a symbol whose copy the source shows
/// ([`Document::read_symbols_apart`])?
fn finds_by_name(n: &Node, c: &Node) -> bool {
    let NodeKind::Repeat(repeat) = &n.kind else { return false };
    matches!(c.kind, NodeKind::SymbolInstance { .. }) || matches!(&repeat.kind, RepeatKind::Repeater(grid) if grid.template.is_some())
}

/// An empty group with all that `n` has but its art, which isn't copied.
pub(super) fn emptied(n: &Node) -> Node {
    Node {
        id: n.id,
        name: n.name.clone(),
        visible: n.visible,
        locked: n.locked,
        opacity: n.opacity,
        blend: n.blend,
        isolate: n.isolate,
        knockout: n.knockout,
        knockout_shape: n.knockout_shape,
        appearance: n.appearance.clone(),
        kind: NodeKind::Group { children: vec![], clip: false },
        bbox_angle: n.bbox_angle,
        extras: n.extras.clone(),
    }
}

/// The most anchors of a region that copies are looked for in, and the most lines it is made into.
const MAX_REGION_ANCHORS: usize = 1000;

/// A region art is cut to (filled non-zero), as lines, to tell which boxes it reaches.
pub(super) struct Region {
    lines: Vec<(Point, Point)>,
    /// How far the lines may be from the region's curves.
    tolerance: f64,
}

impl Region {
    /// `None` for a region of too many anchors or lines ([`MAX_REGION_ANCHORS`]), or not finite.
    pub(super) fn new(path: &PathData) -> Option<Self> {
        if anchor_count(&path.subpaths) > MAX_REGION_ANCHORS {
            return None;
        }
        let path = path.to_bezpath();
        let size = path.bounding_box();
        let tolerance = size.width().max(size.height()) * 1e-3;
        if !tolerance.is_finite() {
            return None;
        }
        let (mut lines, mut start, mut at) = (vec![], Point::ZERO, Point::ZERO);
        craft_geom::flatten(path.iter(), tolerance.max(1e-9), |el| match el {
            PathEl::MoveTo(p) => {
                lines.push((at, start));
                (start, at) = (p, p);
            }
            PathEl::ClosePath => {
                lines.push((at, start));
                at = start;
            }
            PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => {
                lines.push((at, p));
                at = p;
            }
        });
        lines.push((at, start));
        lines.retain(|(a, b)| a != b);
        (lines.len() <= MAX_REGION_ANCHORS).then_some(Self { lines, tolerance })
    }

    /// Whether the region reaches `r`. A box that isn't finite counts as reached.
    pub(super) fn meets(&self, r: Rect) -> bool {
        if !r.is_finite() {
            return true;
        }
        let r = r.inflate(self.tolerance, self.tolerance);
        let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(Point::from);
        let mut winding = 0;
        for &(a, b) in &self.lines {
            let side = |p: Point| (b - a).cross(p - a);
            let near = a.x.min(b.x) <= r.x1 && a.x.max(b.x) >= r.x0 && a.y.min(b.y) <= r.y1 && a.y.max(b.y) >= r.y0;
            let sides = corners.map(side);
            if near && !sides.iter().all(|s| *s > 0.0) && !sides.iter().all(|s| *s < 0.0) {
                return true;
            }
            // No line crosses the box unless this returns, so all of it is inside or outside, as its
            // first corner is.
            let c = corners[0];
            if (a.y <= c.y) != (b.y <= c.y) && (sides[0] > 0.0) == (b.y > a.y) {
                winding += if b.y > a.y { 1 } else { -1 };
            }
        }
        winding != 0
    }
}

/// The anchors of a shape times its pattern tiles from which on the shape is cut down to the tiles
/// ([`TileClips`]) before each of them is cut to it.
const MIN_TILE_CLIP_WORK: usize = 1_000_000;

/// A region of at most this many anchors isn't cut down further for the tiles in it.
const SMALL_TILE_CLIP: usize = 64;

/// How many times a region is cut down to a run of tiles, each time a little farther out, before the run
/// keeps the region around it.
const CUT_TRIES: u32 = 3;

/// The region that a shape's pattern tiles are cut to, cut down to what each tile can reach. The tiles
/// are halved in the order they are written, and each half gets its part of the region of both, so all
/// tiles together read each anchor of the shape about as often as the tiles can be halved, not once each.
pub(super) struct TileClips<'o> {
    offsets: &'o [Vec2],
    /// The box a tile of offset 0 paints in, with some room around it.
    reach: Rect,
    /// The tiles from which the last region was asked for on, each run a half of the one before, and the
    /// region in the pattern's space that they can reach.
    runs: Vec<TileRun>,
}

/// Tiles of [`TileClips`] and the region they are cut to.
struct TileRun {
    tiles: Range<usize>,
    region: Rc<PathData>,
    /// The region couldn't be cut down to these tiles, so it is that of the run around them, and it isn't
    /// cut down further.
    uncut: bool,
}

impl<'o> TileClips<'o> {
    /// For the tiles at `offsets` that paint in `reach`, relative to their offset, and are cut to
    /// `region`, filled non-zero. `None` when a box or the region isn't finite.
    fn new(region: &PathData, reach: Rect, offsets: &'o [Vec2]) -> Option<Self> {
        let room = (reach.width().max(reach.height()) * 0.01).max(1e-3);
        let reach = reach.inflate(room, room);
        if !reach.is_finite() || !region.to_bezpath().bounding_box().is_finite() {
            return None;
        }
        Some(Self { offsets, reach, runs: vec![TileRun { tiles: 0..offsets.len(), region: Rc::new(region.clone()), uncut: false }] })
    }

    /// The region that tile `i` is cut to, in the pattern's space. The tiles are asked for in their order.
    fn at(&mut self, i: usize) -> Option<&PathData> {
        while self.runs.len() > 1 && self.runs.last().is_some_and(|run| !run.tiles.contains(&i)) {
            self.runs.pop();
        }
        while let Some(TileRun { tiles, region, uncut: false }) = self.runs.last()
            && tiles.len() > 1
            && anchor_count(&region.subpaths) > SMALL_TILE_CLIP
        {
            let mid = tiles.start + tiles.len() / 2;
            let half = if i < mid { tiles.start..mid } else { mid..tiles.end };
            let part = self.cut_down(region, half.clone());
            let uncut = part.is_none();
            let region = part.unwrap_or_else(|| region.clone());
            self.runs.push(TileRun { tiles: half, region, uncut });
        }
        self.runs.last().map(|run| &*run.region)
    }

    /// The part of `region` that the tiles `run` can reach. A cut whose edge takes a piece off a detailed
    /// outline that is too thin to keep is made again a little farther out. Returns `None` if each of
    /// [`CUT_TRIES`] cuts fails or drops a contour.
    fn cut_down(&self, region: &Rc<PathData>, run: Range<usize>) -> Option<Rc<PathData>> {
        let area = self.offsets.get(run)?.iter().map(|o| self.reach + *o).reduce(|a, b| a.union(b))?;
        if area.contains_rect(region.to_bezpath().bounding_box()) {
            return Some(region.clone());
        }
        let rule = FillRule::NonZero;
        let step = self.reach.width().max(self.reach.height()) * 0.01;
        (0..CUT_TRIES).find_map(|k| {
            let room = step * f64::from(k);
            let area = shapes::rectangle(area.inflate(room, room));
            // The tiles are cut to the part again, so it is made finer than what is written.
            let precision = craft_pathops::DEFAULT_PRECISION * 0.01;
            craft_pathops::try_boolean_checked(region, rule, &area, rule, BoolOp::Intersect, precision).ok().map(Rc::new)
        })
    }
}

/// Adds to `ink` the box of the letters of the type in `n`, art of `doc`, which can stand out of the box
/// that the type is measured by. `false` when `n` can paint outside its measured box otherwise: it
/// holds hidden art, a placed file, or type whose letters aren't measured or are moved by an effect, a
/// live object or a symbol instance, or symbols nested [`MAX_NEST`] deep. `moved`: `n` is in one of these.
/// `seen`: the symbols looked at; `nest`: how many of them `n` is in.
fn add_letters<'d>(doc: &'d Document, n: &'d Node, (moved, nest): (bool, u32), seen: &mut HashSet<&'d str>, ink: &mut Option<Rect>) -> bool {
    let still =
        matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_));
    let moved = moved || !still || n.appearance.effects.iter().any(|e| e.visible);
    if !n.visible {
        return false;
    }
    match &n.kind {
        NodeKind::PlacedDocument(_) => return false,
        NodeKind::Text(t) => {
            let Some(letters) = t.ink().filter(|_| !moved) else { return false };
            let paint = t.char_paint_reach() + n.appearance.outset();
            *ink = craft_geom::union_opt(*ink, letters.map(|r| t.xf.transform_rect_bbox(r).inflate(paint, paint)));
        }
        NodeKind::SymbolInstance { .. } if nest >= MAX_NEST => return false,
        NodeKind::SymbolInstance { symbol, .. } if seen.insert(symbol) => {
            let art = doc.symbols.iter().find(|s| s.name == *symbol).map(|s| &*s.art);
            if !art.is_none_or(|art| add_letters(doc, art, (true, nest + 1), seen, ink)) {
                return false;
            }
        }
        _ => {}
    }
    n.children().into_iter().flatten().all(|c| add_letters(doc, c, (moved, nest), seen, ink))
}

/// The region that the tile of `def` at `offset`, tile `i`, is cut to, in the space of its art: the part of
/// the shape in `clips`, or else all of it, `region`, which `inverse` takes from the art's space there.
pub(super) fn tile_clip(
    clips: &mut Option<TileClips<'_>>,
    i: usize,
    (def, offset): (&PatternDef, Vec2),
    (region, inverse): (&PathData, Affine),
) -> PathData {
    let (mut clip, inverse) = match clips.as_mut().and_then(|clips| clips.at(i)) {
        Some(part) => (part.clone(), def.instance_xf(offset).inverse()),
        None => (region.clone(), inverse),
    };
    clip.transform(inverse);
    #[cfg(test)]
    TILE_CLIP_ANCHORS.with(|c| c.set(c.get() + anchor_count(&clip.subpaths)));
    clip
}

/// The anchors and mesh points that art holds, which a copy of it copies: those of its paths and of
/// the frames and paths its type is in or on, which the writer charges ([`Writer::take_art`]), those of
/// its meshes, envelopes, blend spines and text wraps, which it doesn't, the size of its type
/// ([`type_size`]) with the lines of its gradients ([`paint_lines`]), and all of those of its opacity
/// masks' art. Art that is charged more than `most` ([`Self::written`]), or that holds more than `all`
/// ([`Self::made`]), isn't counted further. The paths of the objects `unshown` are copied too, but they
/// are cut away before they are charged.
struct Held<'a> {
    charged: usize,
    other: usize,
    typed: usize,
    /// Whether the objects counted are members of a compound path, which paints them instead.
    members: bool,
    /// Whether it holds an image with a long text ([`link_text`], [`swatch_name`]), which the writer
    /// counts as made with the image ([`Writer::image_text_made`]). A link has one with `links` only.
    texts: bool,
    links: bool,
    most: usize,
    all: usize,
    unshown: Option<&'a HashSet<*const Node>>,
    /// What the art of the opacity masks counted with the same `unshown` adds to `charged`, `other` and
    /// `typed`, by its address and `members` there. The art stays in memory and unchanged meanwhile.
    masks: HashMap<(*const Node, bool), [usize; 3]>,
}

impl<'a> Held<'a> {
    fn new(most: usize, all: usize) -> Self {
        let masks = HashMap::new();
        Self { charged: 0, other: 0, typed: 0, members: false, texts: false, links: false, most, all, unshown: None, masks }
    }

    /// Count the next art with the paths of the objects `unshown` cut away.
    fn cut(&mut self, unshown: Option<&'a HashSet<*const Node>>) {
        if self.unshown.is_some() || unshown.is_some() {
            self.masks.clear();
        }
        self.unshown = unshown;
    }

    /// The anchors, mesh points and bytes of type counted, charged or not.
    fn made(&self) -> usize {
        self.charged.saturating_add(self.other).saturating_add(self.typed)
    }

    /// What a copy written with its type as type is charged, the lines of its gradients included.
    fn written(&self) -> usize {
        self.charged.saturating_add(self.typed)
    }

    fn done(&self) -> bool {
        self.written() > self.most || self.made() > self.all
    }

    /// Count `n` with its opacity mask.
    fn node(&mut self, n: &Node) {
        if self.unshown.is_some_and(|u| u.contains(&std::ptr::from_ref(n))) {
            self.other = self.other.saturating_add(anchors_held(n));
            return;
        }
        self.art(n);
        if !self.done()
            && let Some(m) = n.extras().mask.as_deref()
        {
            self.mask(&m.art);
        }
    }

    /// Count `art`, the art of an opacity mask, which several objects may share: it counts for each of them.
    fn mask(&mut self, art: &Arc<Node>) {
        let key = (Arc::as_ptr(art), self.members);
        let before = [self.charged, self.other, self.typed];
        if let Some([charged, other, typed]) = self.masks.get(&key).copied() {
            self.charged = self.charged.saturating_add(charged);
            self.other = self.other.saturating_add(other);
            self.typed = self.typed.saturating_add(typed);
            if !self.done() {
                return;
            }
            // A limit is passed in this art. Counting its objects stops at the one that passes it.
            [self.charged, self.other, self.typed] = before;
        }
        self.node(art);
        let [charged, other, typed] = before;
        self.masks.insert(key, [self.charged.saturating_sub(charged), self.other.saturating_sub(other), self.typed.saturating_sub(typed)]);
    }

    /// Count `n` without its own opacity mask.
    fn art(&mut self, n: &Node) {
        if self.done() {
            return;
        }
        let (charged, other) = match &n.kind {
            NodeKind::Path { path, .. } => (anchor_count(&path.subpaths), 0),
            NodeKind::Mesh(m) => (0, m.points.len()),
            NodeKind::Image(im) => {
                let color = n.extras().colorize.as_deref().and_then(swatch_name).map_or(0, |s| long_text(s.len()));
                self.texts |= color > 0 || (self.links && im.link.as_ref().is_some_and(|l| link_text(l) > 0));
                (0, 0)
            }
            NodeKind::Text(t) => {
                let frame = match &t.kind {
                    TextKind::Point => 0,
                    TextKind::Area { frame } => anchor_count(&frame.subpaths),
                    TextKind::OnPath { path, .. } => anchor_count(&path.subpaths),
                };
                self.typed = self.typed.saturating_add(type_size(t));
                (frame, anchor_count(t.wrap.iter().flat_map(|w| &w.path.subpaths)))
            }
            NodeKind::Envelope { kind, .. } => match &**kind {
                EnvelopeKind::Warp { .. } => (0, 0),
                EnvelopeKind::Mesh { points, .. } => (0, points.len()),
                EnvelopeKind::TopObject { path, .. } => (0, anchor_count(&path.subpaths)),
            },
            NodeKind::Blend { spec, .. } => (0, spec.spine.as_ref().map_or(0, |spine| anchor_count(&spine.subpaths))),
            _ => (0, 0),
        };
        self.charged = self.charged.saturating_add(charged);
        self.other = self.other.saturating_add(other);
        if !self.done() && !self.members {
            self.typed = self.typed.saturating_add(paint_lines(n));
        }
        let members = std::mem::replace(&mut self.members, matches!(n.kind, NodeKind::Compound { .. }));
        for c in n.children().into_iter().flatten() {
            self.node(c);
        }
        self.members = members;
    }
}

/// The anchors and mesh points that a copy of `n` holds ([`Held`]).
pub(super) fn anchors_held(n: &Node) -> usize {
    let mut held = Held::new(usize::MAX, usize::MAX);
    held.node(n);
    held.made()
}

/// Whether clipping objects cut away all that `n` shows. `cut`: `n` is in art cut to a region already.
/// Art in a clipping group is cut to its clipping object when that isn't a path, or in art cut to a
/// region; else it is written whole ([`Writer::clip_group`]). Only art that a copy places and scales
/// whole is looked at ([`scales_whole`]), so it lies outside the clipping object in every copy.
fn unshown(boxes: &SymbolBoxes, n: &Node, cut: bool) -> bool {
    let NodeKind::Group { children, clip } = &n.kind else { return false };
    if !n.appearance.effects.is_empty() {
        return false;
    }
    if !*clip {
        return !children.is_empty() && children.iter().all(|c| unshown(boxes, c, cut));
    }
    let Some((clip, mut rest)) = vectorcraft_doc::split_clipping_path(children) else { return false };
    let paint = clip.clip_paint();
    if (!cut && super::clip_path(clip).is_some()) || [&paint.background, &paint.fill, &paint.stroke].into_iter().any(Option::is_some) {
        return false;
    }
    let Some((outline, _)) = vectorcraft_effects::clip_outline(clip) else { return true };
    let Some(region) = Region::new(&PathData::from_bezpath(&outline)) else { return false };
    rest.all(|c| unshown(boxes, c, true) || away(boxes, c, &region))
}

/// Whether `n`, cut to `region`, is cut away in every copy ([`scales_whole`]).
fn away(boxes: &SymbolBoxes, n: &Node, region: &Region) -> bool {
    scales_whole(n) && vectorcraft_render::painted_bounds_with(boxes, n).is_some_and(|r| !region.meets(r))
}

/// Add to `found` the addresses of the objects in `n`, and `n`, that clipping objects cut away whole
/// ([`unshown`]), without the objects inside them.
fn find_unshown(boxes: &SymbolBoxes, n: &Node, cut: bool, found: &mut HashSet<*const Node>) {
    if unshown(boxes, n, cut) {
        found.insert(n);
        return;
    }
    if !matches!(n.kind, NodeKind::Group { .. }) || !n.appearance.effects.is_empty() {
        return;
    }
    let clip = n.clipping_path();
    let cuts = clip.is_some_and(|c| cut || super::clip_path(c).is_none());
    let region = clip.filter(|_| cuts).and_then(|c| vectorcraft_effects::clip_outline(c));
    let region = region.and_then(|(outline, _)| Region::new(&PathData::from_bezpath(&outline)));
    for c in n.children_over_clipping_path().skip(usize::from(clip.is_some())) {
        if region.as_ref().is_some_and(|r| away(boxes, c, r)) {
            found.insert(Arc::as_ptr(c));
        } else {
            find_unshown(boxes, c, cut || cuts, found);
        }
    }
}

/// Whether a copy of `n` draws what `n` draws, scaled with it: paths without strokes, images, gradient
/// meshes and groups of them, without effects.
fn scales_whole(n: &Node) -> bool {
    let look = &n.appearance;
    if !look.effects.is_empty() || look.items.iter().any(|i| !i.effects().is_empty()) || look.painted_strokes().next().is_some() {
        return false;
    }
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_) => true,
        NodeKind::Group { children, .. } => children.iter().all(|c| scales_whole(c)),
        _ => false,
    }
}

/// Where a copy of art started ([`Writer::copy_start`]).
pub(super) struct CopyStart {
    /// Its place in the art's lines.
    start: usize,
    /// The lock and hidden state and the transparency before it.
    state: (Option<(bool, bool)>, Option<Xy>),
    charged: Charges,
    /// The objects bound to variables and the assets before it.
    lists: (usize, usize),
    texts: TextMark,
    typed_definitions: usize,
    /// The objects of blends left to write live.
    blend_budget: usize,
    /// How the object before it was written.
    object: (bool, bool, bool, bool),
}

impl Writer<'_> {
    /// How many more objects fit ([`Writer::max_objects`]).
    pub(super) fn object_room(&self) -> usize {
        self.max_objects.saturating_sub(self.objects)
    }

    /// How many more anchors of copies fit ([`Writer::max_copied_anchors`]): none once the paths made
    /// for copies and then left out hold twice as many anchors as may be written, so the work on
    /// copies that aren't written stays bounded too.
    pub(super) fn copied_anchor_room(&self) -> usize {
        if self.refused_anchors >= self.max_copied_anchors.saturating_mul(2) {
            return 0;
        }
        self.max_copied_anchors.saturating_sub(self.copied_anchors)
    }

    /// How many more anchors of copies may be made, whether or not they are written ([`MADE_LIMITS`]).
    pub(super) fn made_room(&self) -> usize {
        self.max_copied_anchors.saturating_mul(MADE_LIMITS).saturating_sub(self.made_anchors)
    }

    /// How many objects and anchors of copies are worth making for one stroke: one more than fit. Art
    /// that holds `anchors` has the room for anchors too, as far as they may still be made
    /// ([`Self::made_room`]). Other art has the room for objects alone.
    pub(super) fn copies_worth_making(&self, anchors: bool) -> usize {
        let objects = self.object_room();
        let most = if anchors { objects.saturating_add(self.copied_anchor_room()).min(self.made_room()) } else { objects };
        most.saturating_add(1)
    }

    /// Whether `count` more objects with paths of `anchors` anchors stay within the limits. The
    /// anchors count in a copy of art only.
    pub(super) fn has_art_room(&self, count: usize, anchors: usize) -> bool {
        self.has_room(count) && (self.copied == 0 || anchors <= self.copied_anchor_room())
    }

    /// [`Writer::take_objects`] for `count` objects with paths of `anchors` anchors, which are charged
    /// in a copy of art. Without room for either, the art is left out, with a warning.
    pub(super) fn take_art(&mut self, count: usize, anchors: usize) -> bool {
        let anchors = if self.copied == 0 { 0 } else { anchors };
        if anchors > self.copied_anchor_room() {
            // One path counts as no more than the limit, so it can't stop the copies that fit alone, nor
            // can its fills and strokes together ([`Writer::shape`]).
            self.refused_anchors = self.refused_anchors.saturating_add(anchors.min(self.max_copied_anchors));
            self.leave_out(true);
            return false;
        }
        if !self.take_objects(count) {
            return false;
        }
        self.copied_anchors += anchors;
        true
    }

    /// The name that an object or a layer named `name` is written with, which is the long one that
    /// `name` stands for ([`Self::stand_ins`]), if any, or `None` when it is written without one. An object in a
    /// copy of symbol, brush or pattern art counts its name toward [`MAX_COPIED_NAMES`], in art that is
    /// taken out again too, because its id is kept. Elsewhere, a definition included, a name is written
    /// as often as objects of the document have it ([`Self::own_names`]) and counts after that: the
    /// copies that effects and repeats make have the names of the document's objects, and so do the
    /// objects inside a step of a blend that copies the nearer key. (The step itself has no name, nor
    /// has an object interpolated between two keys.) An object whose name doesn't fit is written
    /// without it, with a warning, and doesn't count as left out. A synthetic layer's name is resolved
    /// without using any room.
    pub(super) fn name_in_room<'n>(&mut self, name: &'n str, synthetic: bool) -> Option<Cow<'n, str>> {
        let long = self.stand_ins.long(name).cloned();
        let whole = long.as_deref().unwrap_or(name);
        if !synthetic && (self.copied > 0 || !self.take_own_name(whole)) {
            let names = self.copied_names.saturating_add(whole.len());
            if names > self.max_copied_names {
                self.warn_of_limit();
                return None;
            }
            self.copied_names = names;
        }
        Some(long.map_or(Cow::Borrowed(name), |long| Cow::Owned(long.to_string())))
    }

    /// Whether one of the document's objects named `name` is still to be written, which then is.
    fn take_own_name(&mut self, name: &str) -> bool {
        let place = self.art_place();
        let Some((&own, _)) = self.own_names.get_key_value(name) else { return false };
        let Some(left) = self.own_names.get_mut(name).and_then(|l| l.get_mut(place)).filter(|left| **left > 0) else { return false };
        *left -= 1;
        self.name_order.push((own, place));
        true
    }

    /// The names written since `names` were ([`Self::name_order`]) are in art that is taken out again.
    pub(super) fn names_back(&mut self, names: usize) {
        for (name, place) in self.name_order.drain(names.min(self.name_order.len())..) {
            if let Some(left) = self.own_names.get_mut(name).and_then(|l| l.get_mut(place)) {
                *left += 1;
            }
        }
    }

    /// `art`, of a symbol or a pattern, as copies are made of it: a short name stands for each long one
    /// ([`Self::stand_ins`]), which [`Self::name_in_room`] gives back where it is written. Each copy
    /// holds the names of its art in memory, whether or not there is room to write them.
    pub(super) fn art_to_copy(&mut self, art: &Arc<Node>) -> Arc<Node> {
        let key = Arc::as_ptr(art);
        if let Some((_, short)) = self.copied_art.get(&key) {
            return short.clone();
        }
        let mut short = art.clone();
        if long_names(art) > 0 {
            shorten_names(Arc::make_mut(&mut short), &mut ChangedMasks::default(), &mut |name| self.stand_ins.add(name));
        }
        self.copied_art.insert(key, (art.clone(), short.clone()));
        short
    }

    /// [`Self::art_to_copy`] for the art of `brush`: `None` when it has no long names.
    pub(super) fn brush_to_copy(&mut self, brush: &Brush) -> Option<Rc<Brush>> {
        if let Some(short) = self.copied_brushes.get(&brush.name) {
            return short.clone();
        }
        let long = brush.art().into_iter().any(|n| long_names(n) > 0);
        let short = long.then(|| {
            let (mut short, mut masks) = (brush.clone(), ChangedMasks::default());
            for n in short.art_mut() {
                shorten_names(n, &mut masks, &mut |name| self.stand_ins.add(name));
            }
            Rc::new(short)
        });
        self.copied_brushes.insert(brush.name.clone(), short.clone());
        short
    }

    /// The room for the texts of a live instance ([`long_text`]): any in the document's own art, and in
    /// a copy of art the room for anchors of copies. There is none once the changes serialized and then
    /// refused ([`Self::refuse_text`]) hold twice as many bytes as may be written.
    pub(super) fn text_room(&self) -> usize {
        if self.copied == 0 {
            usize::MAX
        } else if self.refused_texts >= self.max_copied_anchors.saturating_mul(2) {
            0
        } else {
            self.copied_anchor_room()
        }
    }

    /// A live instance's texts don't fit, for which up to `made` bytes were serialized. They count
    /// apart from the anchors left out, so the instance's art, written instead, keeps its room. In art
    /// nested too deep for that, the instance is left out, with a warning.
    pub(super) fn refuse_text(&mut self, made: usize) {
        self.refused_texts = self.refused_texts.saturating_add(made);
        if self.nest >= MAX_NEST {
            self.leave_out(true);
        }
    }

    /// An image in a copy of art was made to be written with `text` ([`long_text`]), which counts with
    /// the anchors of the copies made, whether or not it fits.
    pub(super) fn image_text_made(&mut self, text: usize) {
        if self.copied > 0 {
            self.made_anchors = self.made_anchors.saturating_add(text.min(self.max_copied_anchors));
        }
    }

    /// What the swatch name a path or image painted with `paint` is written with counts in a copy of
    /// art ([`long_text`]): that of a spot, global or gradient swatch. The names of patterns are cut
    /// short where they are written.
    pub(super) fn paint_text(&self, paint: &Paint) -> usize {
        // The document is searched only for a name that counts.
        let Some((name, text)) = swatch_name(paint).map(|n| (n, long_text(n.len()))).filter(|(_, text)| self.copied > 0 && *text > 0) else {
            return 0;
        };
        let written = self.doc.swatch(name).is_some_and(|s| s.spot || s.global || matches!(s.paint, Paint::Gradient(_)));
        if written { text } else { 0 }
    }

    /// What the `fill` and the `stroke` of one path count beside its anchors in a copy of art:
    /// [`Self::paint_text`], and the lines that place their gradients ([`gradient_lines`]).
    pub(super) fn look_text(&self, fill: Option<&FillLayer>, stroke: Option<&StrokeLayer>) -> usize {
        if self.copied == 0 {
            return 0;
        }
        let of = |paint: &Paint| self.paint_text(paint).saturating_add(gradient_lines(paint, None));
        fill.map_or(0, |f| of(&f.paint)).saturating_add(stroke.map_or(0, |s| of(&s.paint)))
    }

    /// The room for anchors of copies ([`Self::copied_anchor_room`]) once a copy of more anchors is no
    /// longer tried path by path: there is none, or the paths made and then left out hold as many as
    /// may be written.
    fn last_room(&self) -> Option<usize> {
        let room = self.copied_anchor_room();
        (room == 0 || self.refused_anchors >= self.max_copied_anchors).then_some(room)
    }

    /// Whether a path of `anchors` anchors that is made for a copy is left out before it is cut and
    /// its strokes are outlined ([`Self::last_room`]). It is then counted as left out.
    pub(super) fn path_left_out(&mut self, anchors: usize) -> bool {
        let out = self.last_room().is_some_and(|room| anchors > room);
        if out {
            self.leave_out(true);
        }
        out
    }

    /// [`Self::path_left_out`] for the art `n`, which is a copy already made. Its own opacity mask is
    /// no part of the copy and doesn't count. Art cut away whole isn't left out.
    pub(super) fn made_art_left_out(&mut self, n: &Node) -> bool {
        let Some(room) = self.last_room() else { return false };
        let mut held = Held::new(room, usize::MAX);
        held.art(n);
        held.written() > room && !self.cut_away(n) && self.path_left_out(held.written())
    }

    /// Whether the type `n` in a copy, which would be written as its outlines, is left out before it
    /// is laid out: its outlines are taken to hold more anchors than fit ([`OUTLINE_ANCHORS`]) and it is
    /// no longer tried ([`Self::last_room`]). It is then counted as left out. Type whose ink wasn't
    /// measured and whose bounds the clip cuts away is laid out: its letters may all be cut away.
    pub(super) fn outlines_left_out(&mut self, n: &Node) -> bool {
        let NodeKind::Text(t) = &n.kind else { return false };
        let anchors = type_size(t).saturating_mul(OUTLINE_ANCHORS);
        if self.last_room().is_none_or(|room| anchors <= room) || (t.ink().is_none() && self.out_of_clip(n, None)) {
            return false;
        }
        self.path_left_out(anchors)
    }

    /// The anchors of `pieces`, the outlines of type. In a copy of art they count as made.
    pub(super) fn outlines_made(&mut self, pieces: &[Arc<Node>]) -> usize {
        if self.copied == 0 {
            return 0;
        }
        let mut held = Held::new(usize::MAX, usize::MAX);
        for n in pieces {
            held.node(n);
        }
        self.made_anchors = self.made_anchors.saturating_add(held.made());
        held.made()
    }

    /// Write `pieces`, outlines of type. False once one of them in a copy of art is left out for its
    /// anchors ([`Writer::missing_anchors`]).
    pub(super) fn glyphs(&mut self, pieces: &[Arc<Node>]) -> bool {
        let missing = self.missing_anchors;
        for n in pieces {
            self.node(n);
            if self.copied > 0 && self.missing_anchors != missing {
                return false;
            }
        }
        true
    }

    /// The outlines of type, of `anchors` anchors, were made for a copy and didn't all fit, so none of
    /// them is written. They count as one path left out since the anchors left out were `before`.
    pub(super) fn refuse_outlines(&mut self, before: usize, anchors: usize) {
        let most = self.max_copied_anchors;
        let pieces = self.refused_anchors.min(before.saturating_add(most));
        self.refused_anchors = pieces.max(before.saturating_add(anchors.min(most)));
    }

    /// The anchors, mesh points and bytes of type that a copy of `art` holds ([`Held`]), up to the limit
    /// on the anchors of copies, or `None` when it is left out before it is made: its paths and type hold
    /// more than fits ([`Held::written`]) and it is no longer tried ([`Self::last_room`]), or it holds
    /// any of these or an image with a long text once the copies made hold [`MADE_LIMITS`] times as many
    /// as may be written. It is then counted as left out, whatever else it holds. Once many anchors are
    /// made ([`Self::made_many`]), art that shows nothing gives `None` too, and isn't counted as left out
    /// ([`unshown`]). `whole` says that the copy is the art as it is, moved, turned or scaled as one, so
    /// that what is cut away in the art is cut away in the copy.
    pub(super) fn copy_in_room<'n>(&mut self, art: impl IntoIterator<Item = &'n Node>, whole: bool) -> Option<usize> {
        let looks = whole && self.made_many();
        let art: Vec<(&Node, Option<Rc<HashSet<*const Node>>>)> = art.into_iter().map(|n| (n, looks.then(|| self.unshown_in(n)))).collect();
        if looks && !art.is_empty() && art.iter().all(|(n, hidden)| hidden.as_ref().is_some_and(|h| h.contains(&std::ptr::from_ref(*n)))) {
            return None;
        }
        let (all, room) = (self.max_copied_anchors, self.last_room());
        let mut held = Held { links: self.places_links(), ..Held::new(room.unwrap_or(usize::MAX), all) };
        for (n, hidden) in &art {
            held.cut(hidden.as_deref());
            held.node(n);
        }
        if room.is_some_and(|room| held.written() > room) || (self.made_room() == 0 && (held.made() > 0 || held.texts)) {
            self.leave_out(true);
            return None;
        }
        Some(held.made().min(all))
    }

    /// Whether the copies made hold as many anchors as may be written, or copies that hold more than
    /// fit are no longer tried ([`Self::last_room`]). From then on, art that a clipping object or the
    /// filled shape cuts away whole is looked for. It is neither made nor counted as left out.
    pub(super) fn made_many(&self) -> bool {
        self.made_anchors >= self.max_copied_anchors || self.last_room().is_some()
    }

    /// Whether the region the art is cut to cuts `n` away whole ([`Self::made_many`]). Type counts as
    /// cut away only when the ink of its letters, which can stand out of the frame or lines it is
    /// measured by, was measured.
    pub(super) fn cut_away(&mut self, n: &Node) -> bool {
        if !self.made_many() {
            return false;
        }
        let ink = match &n.kind {
            NodeKind::Text(t) => {
                let Some(ink) = t.ink() else { return false };
                let paint = t.char_paint_reach() + n.appearance.outset();
                ink.map(|r| t.xf.transform_rect_bbox(r).inflate(paint, paint))
            }
            _ => None,
        };
        self.out_of_clip(n, ink)
    }

    /// Whether the region the art is cut to doesn't reach the bounds `n` paints in, nor `ink`.
    fn out_of_clip(&mut self, n: &Node, ink: Option<Rect>) -> bool {
        let Some(region) = self.clip.as_ref().and_then(Region::new) else { return false };
        let reach = self.measured(|boxes| vectorcraft_render::painted_bounds_with(boxes, n));
        reach.map(|r| ink.map_or(r, |ink| r.union(ink))).is_some_and(|r| !region.meets(r))
    }

    /// `f` of the boxes of the symbols' art ([`Writer::symbol_boxes`]).
    fn measured<T>(&mut self, f: impl FnOnce(&SymbolBoxes) -> T) -> T {
        let doc = self.doc;
        let boxes = self.symbol_boxes.take().filter(|b| std::ptr::eq(b.document(), doc)).unwrap_or_else(|| doc.symbol_boxes());
        let out = f(&boxes);
        self.symbol_boxes = Some(boxes);
        out
    }

    /// The objects of `n`, the art of a symbol, a brush or a pattern, that show in no copy of it
    /// ([`find_unshown`]). Each art is looked at once.
    fn unshown_in(&mut self, n: &Node) -> Rc<HashSet<*const Node>> {
        let cut = self.clip.is_some();
        let key = (std::ptr::from_ref(n), cut);
        if let Some(known) = self.unshown.get(&key) {
            return known.clone();
        }
        let mut found = HashSet::new();
        self.measured(|boxes| find_unshown(boxes, n, cut, &mut found));
        let found = Rc::new(found);
        self.unshown.insert(key, found.clone());
        found
    }

    /// The region the art is cut to, with the box a tile of `def` can paint in, in the coordinates of
    /// its art. `None` when either isn't known.
    pub(super) fn tile_reach(&self, def: &PatternDef) -> Option<(Region, Rect)> {
        let region = Region::new(self.clip.as_ref()?)?;
        let boxes: Option<Vec<Rect>> = def.art.iter().map(|n| vectorcraft_render::painted_bounds(self.doc, n)).collect();
        Some((region, boxes?.into_iter().reduce(|a, b| a.union(b))?))
    }

    /// `region`, the shape that the tiles of `def` at `offsets` are cut to, in the pattern's space, cut
    /// down to them ([`TileClips`]). `None` where cutting each tile to all of it takes little work, and
    /// where what a tile paints isn't known.
    pub(super) fn tile_clips<'o>(&self, def: &PatternDef, region: &PathData, offsets: &'o [Vec2]) -> Option<TileClips<'o>> {
        let anchors = anchor_count(&region.subpaths);
        if anchors <= SMALL_TILE_CLIP || anchors.saturating_mul(offsets.len()) < MIN_TILE_CLIP_WORK {
            return None;
        }
        let (mut reach, mut seen) = (None, HashSet::new());
        for n in &def.art {
            if !add_letters(self.doc, n, (false, 0), &mut seen, &mut reach) {
                return None;
            }
            reach = craft_geom::union_opt(reach, vectorcraft_render::painted_bounds(self.doc, n));
        }
        TileClips::new(region, reach? - def.tile.origin().to_vec2(), offsets)
    }

    /// Whether a copy of `art` is left out before it is made ([`Self::copy_in_room`]). Otherwise its
    /// anchors count as made.
    pub(super) fn copy_left_out<'n>(&mut self, art: impl IntoIterator<Item = &'n Node>, whole: bool) -> bool {
        let Some(anchors) = self.copy_in_room(art, whole) else { return true };
        self.made_anchors = self.made_anchors.saturating_add(anchors);
        false
    }

    /// The copies that baking made count as copies written. Those it left out are left out here too,
    /// without taking from what may still be tried: baking has a limit of its own on that.
    pub(in crate::ai_editing) fn take_baked_copies(&mut self, copies: BakedCopies) {
        self.copied_anchors = self.copied_anchors.saturating_add(copies.anchors);
        self.made_anchors = self.made_anchors.saturating_add(copies.anchors);
        if copies.left_out {
            self.leave_out(true);
        }
    }

    /// Type `n`, as an instance on the layers places it, as baking leaves it; `None` when baking doesn't
    /// change it. The copies that its Transforms make count as made. When they don't fit in the room for
    /// copies, the type is baked without them, with a warning, and the whole room counts as made. Type
    /// of the same id is baked without copies from then on ([`Self::uncopied_type`]). An effect that could
    /// not be applied in full gives a warning too.
    pub(super) fn baked_type(&mut self, n: &Node) -> Option<Node> {
        let room = if self.uncopied_type.contains(&n.id) { 0 } else { self.copied_anchor_room().min(self.made_room()) };
        let doc = self.scratch_doc();
        let bake = || with_copied_anchor_limit(room, || vectorcraft_effects::bake_art(doc, n));
        let ((baked, copies), incomplete) = noting_incomplete_effects_as_drawn(bake);
        if incomplete {
            self.warn(INCOMPLETE_EFFECTS);
        }
        let made = if copies.left_out { room.max(copies.anchors) } else { copies.anchors };
        self.made_anchors = self.made_anchors.saturating_add(made);
        if copies.left_out {
            // The type itself is written, so the copy of art it is in lacks nothing.
            self.uncopied_type.insert(n.id);
            self.warn_of_limit();
        }
        baked
    }

    /// A copy of the document without its layers, in which art is baked and from which copies of objects
    /// take ids that no object of the document has.
    pub(super) fn scratch_doc(&mut self) -> &mut Document {
        let doc = self.doc;
        self.scratch.get_or_insert_with(|| {
            let mut copy = doc.clone();
            copy.layers.clear();
            copy
        })
    }

    /// What `expand` makes of a live object, of which `art` is the art, and the anchors that the copies
    /// in it hold, the art of symbol instances aside: the difference to the art it makes without
    /// copies. When they don't fit, the art is that without copies, and the anchors made for nothing,
    /// at most, are the error. In a copy of art, whose paths are charged as they are written
    /// ([`Self::take_art`]), the copies need only stay in the room for what is made.
    pub(super) fn expanded_in_room<T>(&self, expand: impl Fn() -> T, art: impl Fn(&T) -> &Node) -> (T, Result<usize, usize>) {
        let room = if self.copied == 0 { self.copied_anchor_room() } else { self.last_room().unwrap_or(usize::MAX) };
        let room = room.min(self.made_room());
        let (whole, made) = with_copy_room_of(room, self.max_copied_anchors, &expand);
        if !made.copied && !made.cut {
            return (whole, Ok(0));
        }
        let plain = without_copies(&expand);
        // One object counts as no more than the limit, as one path does ([`Self::take_art`]).
        let refused = Err(room.min(self.max_copied_anchors));
        if made.cut {
            return (plain, refused);
        }
        let own = written_anchors(self.doc, art(&plain), &self.instances, usize::MAX);
        // One anchor past the room tells that they don't fit.
        let copies = written_anchors(self.doc, art(&whole), &self.instances, own.saturating_add(room)).saturating_sub(own);
        if copies > room { (plain, refused) } else { (whole, Ok(copies)) }
    }

    /// The copies of a live object that is written as `made` tells ([`Self::expanded_in_room`]) are
    /// charged, unless they are in a copy of art, or are left out with a warning.
    pub(super) fn take_made_copies(&mut self, made: Result<usize, usize>) {
        let (Ok(anchors) | Err(anchors)) = made;
        self.made_anchors = self.made_anchors.saturating_add(anchors);
        if made.is_err() {
            self.refused_anchors = self.refused_anchors.saturating_add(anchors);
            self.leave_out(true);
        } else if self.copied == 0 {
            self.copied_anchors = self.copied_anchors.saturating_add(anchors);
        }
    }

    /// Count `anchors` as made for copies. False, leaving the copies out, when fewer may still be made
    /// ([`Self::made_room`]).
    pub(super) fn take_made(&mut self, anchors: usize) -> bool {
        if anchors > self.made_room() {
            self.leave_out(true);
            return false;
        }
        self.made_anchors += anchors;
        true
    }

    /// The warning about the object limit for what is written another way or without a part at it, and
    /// isn't counted as left out ([`Writer::left_out`]).
    pub(super) fn warn_of_limit(&mut self) {
        self.warn(OBJECT_LIMIT);
        self.limits_told += 1;
    }

    /// Art is left out at a limit, with a warning: that on the anchors of copies (`anchors`), or that
    /// on objects. One object counts as missing when the number needed is unknown.
    pub(super) fn leave_out(&mut self, anchors: bool) {
        self.warn(OBJECT_LIMIT);
        self.left_out += 1;
        self.objects_left_out = self.objects_left_out.saturating_add(1);
        self.left_out_anchors += usize::from(anchors);
        self.missing_anchors += usize::from(anchors);
    }

    /// Something else is written in place of the art taken out since `c`. Art left out of the first
    /// attempt no longer counts as missing from its parent ([`Writer::replaced`]) or from the copy
    /// ([`Writer::missing_anchors`]). Its objects and image data no longer count as missing
    /// ([`Writer::objects_left_out`], [`Writer::image_bytes_left_out`]).
    pub(super) fn replaced_since(&mut self, c: Charges) {
        self.replaced = c.replaced + (self.left_out - c.left_out);
        self.missing_anchors = c.missing_anchors;
        self.objects_left_out = c.objects_left_out;
        self.image_bytes_left_out = c.image_bytes_left_out;
    }

    /// The art written since `c` was taken out, and is written again another way: none of it counts as
    /// left out yet, for objects or for anchors.
    pub(super) fn forget_left_out(&mut self, c: Charges) {
        (self.left_out, self.left_out_anchors, self.on_path.cut) = (c.left_out, c.left_out_anchors, c.on_path_cut);
        self.replaced_since(c);
    }

    /// Where the copy of art written next starts, for [`Self::copy_whole`].
    pub(super) fn copy_start(&self) -> CopyStart {
        CopyStart {
            start: self.body.len(),
            state: (self.state, self.gs),
            charged: self.charges(),
            lists: (self.bound.len(), self.asset_order.len()),
            texts: self.texts.written(),
            typed_definitions: self.typed_definitions,
            blend_budget: self.blend_budget,
            object: (self.placed, self.typed, self.wrap_moved, self.deform),
        }
    }

    /// Whether the copy of art written since `c` was written whole. When some of it was left out for
    /// the limit on anchors, all of it is taken out again ([`Self::take_out`]).
    pub(super) fn copy_whole(&mut self, c: CopyStart) -> bool {
        let whole = self.missing_anchors == c.charged.missing_anchors;
        if !whole {
            self.take_out(c);
        }
        whole
    }

    /// Take out the copy of art written since `c`, its type and images included, except the
    /// definitions it wrote first. The symbol art it was made from stays charged
    /// ([`Writer::symbol_nodes`]), which bounds the copies made.
    pub(super) fn take_out(&mut self, c: CopyStart) {
        let lines = self.body.split_off(c.start);
        let made = self.symbol_nodes;
        if self.definition_objects == c.charged.kept_objects {
            self.blend_budget = c.blend_budget;
        }
        self.give_back(c.charged, &lines);
        self.symbol_nodes = made;
        self.bound.truncate(c.lists.0);
        self.assets_back(c.lists.1);
        self.texts_back(c.texts, c.typed_definitions);
        ((self.state, self.gs), self.block_end) = (c.state, usize::MAX);
        (self.placed, self.typed, self.wrap_moved, self.deform) = c.object;
        self.windowed = None;
    }

    /// Take out the stories of type written since `texts` with the art that named them, unless a
    /// definition written since, when [`Writer::typed_definitions`] was `typed`, holds type: it stays,
    /// and may name some of them. The patterns of its threads are looked at again either way
    /// ([`super::texts::TextDoc::look_again`]).
    pub(super) fn texts_back(&mut self, texts: TextMark, typed: usize) {
        self.texts.look_again(texts);
        if self.typed_definitions == typed {
            self.texts.take_back(texts);
        }
    }

    /// How often art was left out at the limit on objects.
    pub(super) fn left_out_objects(&self) -> usize {
        self.left_out - self.left_out_anchors
    }

    /// Whether a definition that fell short as `short` still can't fit: there is no more room than
    /// there was then, no other definition has been written since, and no symbol in it that was too deep
    /// to be defined is less deep now (or its art was already written [`MAX_TRIES`] times).
    pub(super) fn stays_short(&self, short: Shortfall) -> bool {
        let objects = short.objects.is_some_and(|room| self.object_room() <= room);
        let anchors = short.anchors.is_some_and(|room| self.copied_anchor_room() <= room);
        let changed = self.definition_objects != short.defined || short.deep.is_some_and(|deep| self.defining_symbols.len() < deep);
        (objects || anchors) && (!changed || short.tries >= MAX_TRIES)
    }

    /// [`Self::stays_short`], for a definition that the art being written needs: its art then counts as
    /// left out again, without being written.
    pub(super) fn still_short(&mut self, short: Option<Shortfall>) -> bool {
        let Some(short) = short.filter(|short| self.stays_short(*short)) else { return false };
        self.depth_refusals += usize::from(short.deep.is_some());
        let before = self.charges();
        self.leave_out(short.objects.is_none_or(|room| self.object_room() > room));
        self.replaced_since(before);
        true
    }

    /// What a definition that started at `c`, whose art didn't all fit and has been given back, fell
    /// short of, with the room there is for it now. `earlier` is what it fell short of before. The art
    /// that asked for the definition is written without it ([`Self::replaced_since`]).
    pub(super) fn shortfall(&mut self, c: Charges, earlier: Option<Shortfall>) -> Shortfall {
        self.shortfalls += 1;
        self.replaced_since(c);
        let anchors = self.left_out_anchors - c.left_out_anchors;
        let objects = self.left_out - c.left_out - anchors;
        let earlier = earlier.unwrap_or_default();
        Shortfall {
            objects: if objects > 0 { Some(self.object_room()) } else { earlier.objects },
            anchors: if anchors > 0 { Some(self.copied_anchor_room()) } else { earlier.anchors },
            defined: self.definition_objects,
            deep: (self.depth_refusals != c.depth_refusals).then_some(self.defining_symbols.len()),
            tries: earlier.tries + 1,
            lacked_objects: objects > 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;

    use super::*;

    /// A count that passes a limit in the art of a shared mask stops at the same object as in art that is not
    /// shared. The mask has a mesh, whose points are not charged, and then a square, whose anchors are.
    #[test]
    fn counting_stops_in_the_art_of_a_shared_mask_where_a_limit_is_passed() {
        use vectorcraft_doc::live::{GradientMesh, MeshPoint};
        use vectorcraft_doc::shared_mask_art::{LEVELS, nested, pair};

        let mut doc = Document::new(100.0, 100.0);
        let points = (0..4).map(|i| MeshPoint::new(Point::new(f64::from(i % 2), f64::from(i / 2)), Color::BLACK, 1.0, [Vec2::ZERO; 4])).collect();
        let mesh = Node::new(doc.alloc_id(), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points }));
        let square = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::default());
        let held = Node::group(doc.alloc_id(), vec![Arc::new(mesh), Arc::new(square)]);
        let own = pair(&mut doc, [Arc::new(held.clone()), Arc::new(held.clone())]);
        let shared = nested(&mut doc, held.clone(), 1);
        let deep = nested(&mut doc, held, LEVELS);
        // The most anchors that are charged and the most in all, and how many of both are counted.
        for (most, all, want) in [(7, 11, (4, 12)), (7, 12, (8, 16)), (7, 15, (8, 16)), (3, 15, (4, 8)), (8, 16, (8, 16)), (7, 16, (8, 16))] {
            for (name, art) in [("own masks", &own), ("a shared mask", &shared)] {
                let mut count = Held::new(most, all);
                count.node(art);
                assert_eq!((count.written(), count.made()), want, "{name}, at most {most} and {all}");
            }
        }
        let mut count = Held::new(usize::MAX, 1001);
        count.node(&deep);
        assert_eq!((count.written(), count.made()), (500, 1004), "shared masks in one another");
    }

    /// Names in opacity masks count for each object that has the mask. A short name in place of a long one leaves
    /// the mask shared.
    #[test]
    fn names_in_shared_masks_count_for_each_use_and_are_shortened_once() {
        use vectorcraft_doc::shared_mask_art::{read_each, rows, shared_levels};

        let mut doc = Document::new(100.0, 100.0);
        for (length, long) in [(SHORT_TEXT, 0), (SHORT_TEXT + 1, SHORT_TEXT + 1)] {
            let name = "n".repeat(length);
            let mut named = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
            named.name = Some(name.clone());
            for row in rows(&mut doc, &named) {
                let what = format!("{length} bytes, {}", row.name);
                let uses = row.copies << row.shared;
                assert_eq!(long_names(&row.art), long * uses, "{what}");

                let mut once = row.art.clone();
                shorten_names(&mut once, &mut ChangedMasks::default(), &mut |_| "short".into());
                let want = if long > 0 { "short" } else { &*name };
                assert_eq!(read_each(&once, |n| n.name.clone()), vec![want.to_string(); row.copies], "{what}");
                assert_eq!(shared_levels(&once), row.shared, "{what}");

                let mut own = Document::new(100.0, 100.0);
                own.layers = vec![Arc::new(row.art)];
                assert_eq!(instance_ids(&own), HashSet::from([named.id]), "{what}");
                let (short, stand_ins) = without_long_names(&own);
                let counts = own_names(&short, &[], &stand_ins);
                assert_eq!(counts.get(&*name), Some(&std::array::from_fn(|place| if place < PLACES { uses } else { 0 })), "{what}");
                assert_eq!(counts.len(), 1, "{what}");
                let stored = read_each(&short.layers[0], |n| n.name.clone());
                assert_eq!(stored.iter().map(|n| n.len() <= SHORT_TEXT).collect::<Vec<_>>(), vec![true; row.copies], "{what}");
                assert_eq!(shared_levels(&short.layers[0]), row.shared, "{what}");
            }
        }
    }

    /// A shape of many points cut down to its tiles cuts each tile as the whole shape does, and the parts
    /// of all tiles hold few of its points.
    #[test]
    fn a_shape_cut_down_to_its_tiles_cuts_each_tile_as_the_whole_shape_does() {
        const POINTS: usize = 5000;
        let at = |i: usize| Vec2::from_angle(i as f64 / POINTS as f64 * std::f64::consts::TAU);
        // The edges are jagged, so each of their points counts.
        let jagged = |i: usize, r: f64| (at(i) * if i.is_multiple_of(2) { r } else { r - 3.0 }).to_point();
        let ring = |r: f64| SubPath::polyline(&(0..POINTS).map(|i| jagged(i, r)).collect::<Vec<_>>(), true);
        let ring = PathData::new(vec![ring(100.0), ring(60.0)]);
        let shape = craft_pathops::boolean(&ring, FillRule::EvenOdd, &ring, FillRule::EvenOdd, BoolOp::Intersect);
        // Rows of tiles of 10 pt, each painting 2 pt past its tile, from above the shape to below it.
        let offsets: Vec<Vec2> = (-11..=11).flat_map(|j| (-11..=11).map(move |i| Vec2::new(f64::from(i), f64::from(j)) * 10.0)).collect();
        let reach = Rect::new(-2.0, -2.0, 12.0, 12.0);
        let mut clips = TileClips::new(&shape, reach, &offsets).unwrap();
        let area = |clip: &PathData, o: Vec2| {
            let tile = shapes::rectangle(reach + o);
            craft_pathops::boolean(&tile, FillRule::NonZero, clip, FillRule::NonZero, BoolOp::Intersect).to_bezpath().area().abs()
        };
        let (mut held, mut painted) = (0, 0);
        for (i, o) in offsets.iter().enumerate() {
            let clip = clips.at(i).unwrap().clone();
            held += anchor_count(&clip.subpaths);
            // The whole shape is cut to a few tiles only, as that takes long.
            if i % 23 == 5 {
                let (part, whole) = (area(&clip, *o), area(&shape, *o));
                assert!((part - whole).abs() < 0.5, "tile {i}: {part}, not {whole}");
                painted += usize::from(whole > 1.0);
            }
        }
        assert!(painted > 3, "{painted} tiles compared with art");
        assert!(held < 12 * POINTS, "{held} points for {} tiles", offsets.len());
    }

    /// Where cutting the shape down to a half of the tiles would drop a contour, that half is cut to the
    /// whole shape, and the other half still to the parts it reaches.
    #[test]
    fn a_contour_too_thin_to_keep_leaves_only_the_tiles_around_it_uncut() {
        // A comb in each of eight tiles in a row, and beside the first one a contour thinner than what a cut keeps.
        let comb = |tile: usize| {
            let x = tile as f64 * 10.0;
            let mut points: Vec<Point> =
                (0..40).map(|i| Point::new(x + 1.0 + f64::from(i) * 0.2, if i % 2 == 0 { 2.0 } else { 4.0 + f64::from(i) * 0.05 })).collect();
            points.extend([Point::new(x + 9.0, 9.0), Point::new(x + 1.0, 9.0)]);
            SubPath::polyline(&points, true)
        };
        let thin = shapes::rectangle(Rect::new(0.5, 2.0, 0.5 + 4e-5, 8.0));
        let shape = PathData::new((0..8).map(comb).chain(thin.subpaths).collect());
        let offsets: Vec<Vec2> = (0..8).map(|i| Vec2::new(f64::from(i) * 10.0, 0.0)).collect();
        let mut clips = TileClips::new(&shape, Rect::new(0.0, 0.0, 10.0, 10.0), &offsets).unwrap();
        let whole = anchor_count(&shape.subpaths);
        let held: Vec<usize> = (0..8).map(|i| anchor_count(&clips.at(i).unwrap().subpaths)).collect();
        assert_eq!(held[..4], [whole; 4]);
        assert!(held[4..].iter().max().is_some_and(|most| *most <= SMALL_TILE_CLIP), "{held:?}");
        assert!(held[4..].iter().min().is_some_and(|least| *least > 0), "{held:?}");
    }

    /// Where a tile's art can paint outside its measured box, the shape isn't cut down to the tiles: with
    /// hidden art, a placed file, type without measured letters, and type or symbols in a symbol.
    #[test]
    fn only_a_tile_that_paints_in_its_measured_box_gives_the_box_of_its_letters() {
        use vectorcraft_doc::{Effect, LinkInfo, PlacedDocument, Symbol, TextObject};

        let square = || {
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let within = |n: Node| Node::group(NodeId(2), vec![Arc::new(square()), Arc::new(n)]);
        let ink = Rect::new(-1.0, -8.0, 21.0, 3.0);
        let text = |measured: bool| {
            let mut t = TextObject::point(Point::new(10.0, 20.0), "Ag", Default::default());
            let bounds = Rect::new(0.0, -8.0, 20.0, 2.0);
            t.cached_bounds = Some(bounds);
            t.cached_ink = measured.then_some((bounds, Some(ink)));
            Node::new(NodeId(3), NodeKind::Text(Box::new(t)))
        };
        let instance = |symbol: &str| Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut hidden = square();
        hidden.visible = false;
        let mut moved = text(true);
        moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5}), visible: true });
        let placed = PlacedDocument {
            link: LinkInfo::new("/art/tile.vectorcraft"),
            key: "tile".into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut doc = Document::new(100.0, 100.0);
        let mut add = |name: String, art: Node| doc.symbols.push(Symbol { name, art: Arc::new(art), dynamic: false });
        add("Square".into(), square());
        add("Type".into(), text(true));
        // In an instance of `Nested 8`, the instance of `Square` is in nine symbols.
        add("Nested 0".into(), instance("Square"));
        for i in 1..=8 {
            add(format!("Nested {i}"), instance(&format!("Nested {}", i - 1)));
        }
        let lettered = Some(ink + Vec2::new(10.0, 20.0));
        for (what, n, known, letters) in [
            ("a square", square(), true, None),
            ("type", text(true), true, lettered),
            ("a symbol", instance("Square"), true, None),
            ("symbols in one another", instance("Nested 0"), true, None),
            ("hidden art", hidden, false, None),
            ("a placed file", Node::new(NodeId(5), NodeKind::PlacedDocument(Box::new(placed))), false, None),
            ("type that isn't measured", text(false), false, None),
            ("type an effect moves", moved, false, None),
            ("type in a symbol", instance("Type"), false, None),
            ("symbols too deep in one another", instance("Nested 8"), false, None),
        ] {
            let mut found = None;
            assert_eq!(add_letters(&doc, &within(n), (false, 0), &mut HashSet::new(), &mut found), known, "{what}");
            assert_eq!(found.is_some(), letters.is_some(), "{what}");
            if let (Some(found), Some(letters)) = (found, letters) {
                assert!(found.contains_rect(letters), "{what}: {found:?} around {letters:?}");
            }
        }
    }

    /// A marked clipping path above the art of its group cuts that art away as one below it does.
    #[test]
    fn a_marked_clipping_path_above_its_art_cuts_it_away() {
        let doc = Document::new(200.0, 100.0);
        let square = |id: u64, x: f64, fill: Paint| {
            let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
            Node::path(NodeId(id), path, Appearance::basic(fill, Paint::None, 0.0))
        };
        for (x, away) in [(100.0, true), (5.0, false)] {
            let mut clip = square(2, 0.0, Paint::None);
            clip.set_clipping_path(true);
            let children = vec![Arc::new(square(1, x, Paint::solid(Color::BLACK))), Arc::new(clip)];
            let group = Node::new(NodeId(3), NodeKind::Group { children, clip: true });
            assert_eq!(unshown(&doc.symbol_boxes(), &group, true), away, "art at {x}");
        }
    }

    /// A definition that fell short of objects first and then only of the anchors of copies keeps the
    /// room it lacked for objects, but no longer counts as lacking them.
    #[test]
    fn a_definition_lacks_what_its_last_attempt_lacked() {
        let doc = Document::new(100.0, 100.0);
        let mut w = Writer::new(&doc, Affine::IDENTITY, (0.0, 0.0));
        let start = w.charges();
        w.leave_out(false);
        let first = w.shortfall(start, None);
        assert!(first.lacked_objects());
        let start = w.charges();
        w.leave_out(true);
        let second = w.shortfall(start, Some(first));
        assert!(!second.lacked_objects());
        assert_eq!((second.objects, second.anchors.is_some()), (first.objects, true));
        let start = w.charges();
        w.leave_out(false);
        assert!(w.shortfall(start, Some(second)).lacked_objects());
    }
}
