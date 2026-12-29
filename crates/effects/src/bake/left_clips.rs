//! The clipping paths of objects that baking leaves as they are because what their effects make does not
//! fit in a limit.
//!
//! A writer draws such an object without its live effects, but it evaluates those of a clipping path to
//! find the region that the path clips to. That would make the copies that did not fit, outside the
//! limit and once for each clip group. So those clipping paths clip without the effects that make copies.
//!
//! Baking leaves the art of a placed file live, and measuring a document evaluates its clipping paths before
//! any limit has counted them. For these the copies are counted without making them.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::slice::from_ref;
use std::sync::Arc;

use vectorcraft_doc::color::Paint;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::pattern::MAX_TILE_DEPTH;
use vectorcraft_doc::placed_document::MAX_DEPTH;
use vectorcraft_doc::{Document, Effect, Node, NodeKind, PlacedDocument, RepeatKind, RepeatSpec};

use super::{holds_copying_effects, item_effects, makes_copies};
use crate::reshape::{geometry_copies, geometry_makes_copies};

thread_local! {
    /// Whether a limit has left art with live effects in it since [`noting_left`] started.
    static LEFT: Cell<bool> = const { Cell::new(false) };
}

/// Notes that a limit left art with live effects in it.
pub(super) fn note_left() {
    LEFT.set(true);
}

/// What `bake` gives, and whether a limit left art with live effects in it ([`note_left`]).
pub(super) fn noting_left<T>(bake: impl FnOnce() -> T) -> (T, bool) {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            LEFT.set(self.0);
        }
    }

    let _restore = Restore(LEFT.replace(false));
    let out = bake();
    (out, LEFT.get())
}

/// Takes the effects that make copies out of the clipping paths in baked document `d`. After a bake that
/// `places` symbols, for a writer that draws the instances left in `d` from their symbols, also out of
/// those in opacity masks, symbols and pattern tiles. Any other bake leaves those to the one after it.
pub(super) fn drop_clip_copies(d: &mut Document, places: bool) {
    let mut clips = Clips { masks: places, seen: HashMap::new() };
    for layer in &mut d.layers {
        clips.settle(layer);
    }
    if !places {
        return;
    }
    // Type that shows a symbol inline keeps its layout.
    let before = d.symbols.iter().any(|s| clips.settled(&s.art, false).is_some()).then(|| d.clone());
    for symbol in &mut d.symbols {
        clips.settle(&mut symbol.art);
    }
    if let Some(before) = before {
        d.keep_inline_sizes_of(&before);
    }
    for tile in d.patterns.iter_mut().flat_map(|p| &mut p.art) {
        clips.settle(tile);
    }
}

/// Removes copying effects from the clipping paths of one piece of art.
pub(super) fn drop_art_clip_copies(n: &Node) -> Option<Node> {
    Clips { masks: false, seen: HashMap::new() }.make(n, false)
}

/// Clipping path `clip` without the effects that make copies, in it and in its members.
pub fn clip_without_copies(clip: &Node) -> Node {
    Clips { masks: false, seen: HashMap::new() }.make(clip, true).unwrap_or_else(|| clip.clone())
}

/// `n` with every clipping path in it as [`clip_without_copies`] gives it, those in its opacity masks
/// too. `None` when they make no copies.
pub fn clips_without_copies(n: &Node) -> Option<Node> {
    Clips { masks: true, seen: HashMap::new() }.make(n, false)
}

/// `d` to measure its objects in, with every clipping path as [`clip_without_copies`] gives it: those of
/// its symbols, patterns and placed files too. `None` when all the copies that the clipping paths make fit
/// in the limit on generated objects, those of a symbol or file counted wherever `d` shows it. Measuring
/// each object of `d` would make them again for each clip group.
pub fn measured_without_clip_copies(d: &Document) -> Option<Document> {
    measured_layers_without_clip_copies(d, &d.layers)
}

/// [`measured_without_clip_copies`] of `d` with `layers` in place of its own.
pub fn measured_layers_without_clip_copies(d: &Document, layers: &[Arc<Node>]) -> Option<Document> {
    if !clip_copies_pass_limit(d, layers) {
        return None;
    }
    Some(layers_without_clip_copies(d, layers))
}

/// Checks whether the clipping path copies in `d` with `layers` exceed the generated object limit.
pub fn clip_copies_pass_limit(d: &Document, layers: &[Arc<Node>]) -> bool {
    ClipCopies::measured(d, layers) > super::made::limit()
}

/// `d` with `layers` in place of its own and every clipping path as [`clip_without_copies`] gives it, those
/// of its symbols, patterns and placed files too.
pub fn layers_without_clip_copies(d: &Document, layers: &[Arc<Node>]) -> Document {
    let mut out = d.clone();
    out.layers = layers.to_vec();
    let mut out = out.with_placed_art().into_owned();
    drop_clip_copies(&mut out, true);
    drop_file_clip_copies(&mut out);
    out
}

/// Whether the clipping paths in the placed files of prepared document `d` make more copies than the limit
/// on generated objects, those of a file counted wherever the export draws it. A writer makes them as it
/// draws the art of the files. `masks`: whether an export that places no symbols writes opacity masks.
/// `enter_layer` is called for each top-level layer before it is looked into.
pub(super) fn files_pass_limit(d: &Document, masks: bool, enter_layer: &dyn Fn(&Node)) -> bool {
    ClipCopies::written_in_files(d, masks, enter_layer) > super::made::limit()
}

/// Takes the effects that make copies out of the clipping paths in the placed files of prepared document
/// `d`, for whatever draws or measures the files in `d`.
pub(super) fn drop_file_clip_copies(d: &mut Document) {
    let mut clips = Clips { masks: true, seen: HashMap::new() };
    for (key, art) in d.placed_art() {
        if let Some(art) = clips.settled(&art, false) {
            d.set_placed_art(&key, art);
        }
    }
}

/// The copies counted in a piece of art where it is drawn at one level.
#[derive(Clone, Copy)]
struct DrawnCount {
    copies: usize,
    /// How many levels the art draws below that one. `None` when the drawing depth limit cut the count short.
    levels: Option<usize>,
}

/// What is known of the copies in a piece of art that can be drawn at several levels.
#[derive(Default)]
struct DrawnCounts {
    /// Whether the art is being counted. Art that shows itself counts as nothing there.
    counting: bool,
    /// The copies in all of the art and the levels it draws.
    whole: Option<(usize, usize)>,
    /// The copies above the drawing depth limit, by the level that the art is drawn at.
    cut_short: HashMap<usize, usize>,
}

impl DrawnCounts {
    /// The count at `level`, when it is known.
    fn at(&self, level: usize) -> Option<DrawnCount> {
        if self.counting {
            return Some(DrawnCount { copies: 0, levels: Some(0) });
        }
        let whole = self.whole.filter(|(_, levels)| level + levels <= MAX_DRAWN_DEPTH);
        whole
            .map(|(copies, levels)| DrawnCount { copies, levels: Some(levels) })
            .or_else(|| self.cut_short.get(&level).map(|&copies| DrawnCount { copies, levels: None }))
    }

    /// Keeps the `count` made at `level`.
    fn keep(&mut self, level: usize, count: DrawnCount) {
        self.counting = false;
        if let Some(levels) = count.levels {
            self.whole = Some((count.copies, levels));
        } else {
            self.cut_short.insert(level, count.copies);
        }
    }
}

/// The tile costs of unmounted files, shared by all placements.
#[derive(Default)]
struct FileTiles {
    files: HashMap<*const Document, CountedTiles>,
}

/// The tiles counted in a file, held to keep its address unique.
struct CountedTiles {
    _file: Arc<Document>,
    copies: HashMap<String, usize>,
}

impl FileTiles {
    fn count(&mut self, file: &Arc<Document>, name: &str, copies: usize) {
        let tiles = self.files.entry(Arc::as_ptr(file)).or_insert_with(|| CountedTiles { _file: file.clone(), copies: HashMap::new() });
        let counted = tiles.copies.entry(name.to_owned()).or_default();
        // A shallower walk can reach more of the same tile.
        *counted = (*counted).max(copies);
    }

    fn total(&self) -> usize {
        self.files.values().flat_map(|tiles| tiles.copies.values().copied()).fold(0, usize::saturating_add)
    }
}

/// Counts the copies that the clipping paths of a document make each time all of it is drawn.
struct ClipCopies<'a, 'tiles> {
    d: &'a Document,
    file_tiles: &'tiles mut FileTiles,
    /// The art of each symbol, by name: that of the first symbol of the name.
    art: HashMap<&'a str, &'a Arc<Node>>,
    /// The tile art of each pattern, by name: that of the first pattern of the name.
    tiles: HashMap<&'a str, &'a [Arc<Node>]>,
    /// The copies in the art of each symbol, opacity mask and placed file looked into, by its name, address
    /// or key and whether clipping paths outside placed files count there. The masks are held so that no
    /// other takes their address.
    symbols: HashMap<(&'a str, bool), DrawnCounts>,
    masks: HashMap<(*const Node, bool), (Arc<Node>, DrawnCounts)>,
    files: HashMap<String, DrawnCounts>,
    /// The patterns found so far and the tiles still to count.
    patterns: HashSet<(&'a str, bool)>,
    pending_tiles: VecDeque<PendingTile<'a>>,
    /// How many tiles surround the art being counted.
    tile_depth: u32,
    /// Whether an export writes opacity masks, when only what it writes counts ([`super::written_layers`]).
    written: Option<bool>,
    layers: Option<super::WrittenLayers>,
    /// How many files `d` is placed in.
    files_around: usize,
    /// How deep the art looked into draws, the art around `d` included.
    level: usize,
    /// The deepest level that the art being counted draws at, and whether the depth limit left some of it out.
    deepest: usize,
    cut_short: bool,
}

/// A tile to count with its nesting level and export settings.
struct PendingTile<'a> {
    name: &'a str,
    own: bool,
    layers: Option<super::WrittenLayers>,
    depth: u32,
}

impl<'a, 'tiles> ClipCopies<'a, 'tiles> {
    fn new(d: &'a Document, file_tiles: &'tiles mut FileTiles, written: Option<bool>, files_around: usize, level: usize) -> Self {
        Self {
            d,
            file_tiles,
            art: d.symbols.iter().rev().map(|s| (s.name.as_str(), &s.art)).collect(),
            tiles: d.patterns.iter().rev().map(|p| (p.name.as_str(), &p.art[..])).collect(),
            symbols: HashMap::new(),
            masks: HashMap::new(),
            files: HashMap::new(),
            patterns: HashSet::new(),
            pending_tiles: VecDeque::new(),
            tile_depth: 0,
            written,
            layers: None,
            files_around,
            level,
            deepest: level,
            cut_short: false,
        }
    }

    /// The copies in `d` with `layers` as its layers, those in hidden objects too.
    fn measured(d: &'a Document, layers: &[Arc<Node>]) -> usize {
        let mut tiles = FileTiles::default();
        let mut copies = ClipCopies::new(d, &mut tiles, None, 0, 0);
        let sum = copies.sum(layers, true);
        copies.with_tiles(sum, None).saturating_add(tiles.total())
    }

    /// The copies in the placed files of `d` that an export writes ([`files_pass_limit`]).
    fn written_in_files(d: &'a Document, masks: bool, enter_layer: &dyn Fn(&Node)) -> usize {
        let mut tiles = FileTiles::default();
        let mut copies = ClipCopies::new(d, &mut tiles, Some(masks), 0, 0);
        let mut sum = 0_usize;
        for layer in &d.layers {
            enter_layer(layer);
            copies.set_layers(super::written_layers());
            sum = sum.saturating_add(copies.within(layer, false));
        }
        copies.with_tiles(sum, None).saturating_add(tiles.total())
    }

    fn set_layers(&mut self, layers: Option<super::WrittenLayers>) {
        if self.layers != layers {
            self.layers = layers;
            self.symbols.clear();
            self.masks.clear();
            self.files.clear();
        }
    }

    /// Adds each used tile once, including tiles used by other tiles.
    /// Visits tiles in order of nesting depth, so the first visit is the shallowest.
    /// An unmounted file's tiles count separately from the art each placement draws.
    fn with_tiles(&mut self, mut sum: usize, file: Option<&Arc<Document>>) -> usize {
        while let Some(PendingTile { name, own, layers, depth }) = self.pending_tiles.pop_front() {
            self.set_layers(layers);
            self.tile_depth = depth;
            let tile = self.tiles[name];
            let copies = super::with_blend(false, || self.sum(tile, own));
            if let Some(file) = file {
                self.file_tiles.count(file, name, copies);
            } else {
                sum = sum.saturating_add(copies);
            }
        }
        sum
    }

    /// The copies of a `count` known at this level ([`DrawnCounts::at`]), noting how deep its art draws.
    fn reuse(&mut self, count: Option<DrawnCount>) -> Option<usize> {
        let count = count?;
        match count.levels {
            Some(levels) => self.deepest = self.deepest.max(self.level + levels),
            None => self.cut_short = true,
        }
        Some(count.copies)
    }

    /// Counts what `draw` draws at this level, with how deep it draws, through cached art too.
    fn count(&mut self, draw: impl FnOnce(&mut Self) -> usize) -> DrawnCount {
        let deepest = std::mem::replace(&mut self.deepest, self.level);
        let cut_short = std::mem::take(&mut self.cut_short);
        let copies = super::with_blend(false, || draw(self));
        let levels = if self.cut_short { None } else { Some(self.deepest - self.level) };
        self.deepest = self.deepest.max(deepest);
        self.cut_short |= cut_short;
        DrawnCount { copies, levels }
    }

    fn sum<'n>(&mut self, art: impl IntoIterator<Item = &'n Arc<Node>>, own: bool) -> usize {
        art.into_iter().fold(0, |sum, n| sum.saturating_add(self.within(n, own)))
    }

    /// Whether the export draws nothing of `n`.
    fn leaves_out(&self, n: &Node) -> bool {
        if self.written.is_none() {
            return false;
        }
        // The steps of a blend can show its hidden members.
        let in_blend = super::IN_BLEND.get();
        let left_out = self.layers.map_or(!n.visible, |layers| layers.leave_out(n)) && (n.is_layer() || !in_blend);
        left_out || n.opacity <= 0.0 && !in_blend || n.is_template()
    }

    /// The copies in `n`, made again for each copy that the effects of `n` make of it.
    fn within(&mut self, n: &Node, own: bool) -> usize {
        if self.leaves_out(n) { 0 } else { self.shown(n, own) }
    }

    /// [`Self::within`] for `n` that shows also when it is hidden, as the root of symbol art does. Nothing
    /// draws past [`MAX_DRAWN_DEPTH`].
    fn shown(&mut self, n: &Node, own: bool) -> usize {
        if self.level >= MAX_DRAWN_DEPTH {
            self.cut_short = true;
            return 0;
        }
        self.level += 1;
        self.deepest = self.deepest.max(self.level);
        let copies = self.shown_here(n, own);
        self.level -= 1;
        copies
    }

    fn shown_here(&mut self, n: &Node, own: bool) -> usize {
        let repeat = match &n.kind {
            NodeKind::Repeat(r) => Some(r),
            _ => None,
        };
        let members = if let Some(r) = repeat.filter(|_| self.written.is_some()) {
            let Some(members) = self.written_repeat_members(n, r, own) else { return 0 };
            Some(members)
        } else {
            None
        };
        let clip = n.clipping_path().filter(|clip| own && holds_copying_effects(clip));
        let copies = clip.map_or(0, |clip| {
            let mut copying = false;
            let count = objects_drawn(self.d, clip, &mut copying);
            if copying { count } else { 0 }
        });
        for paint in super::drawn_paints(n, super::IN_BLEND.get(), self.written.is_none()) {
            if let Paint::Pattern { pattern, .. } = paint {
                self.pattern(pattern, own);
            }
        }
        let shows = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => self.symbol(symbol, own),
            NodeKind::PlacedDocument(p) => self.file(p),
            NodeKind::Text(t) => {
                let inline = t.runs.iter().filter_map(|r| r.inline.as_ref());
                inline.fold(0, |sum: usize, art| sum.saturating_add(self.symbol(&art.symbol, own)))
            }
            _ => 0,
        };
        let members = members.unwrap_or_else(|| super::for_members(n, || self.sum(n.children().into_iter().flatten(), own)));
        let copies = copies.saturating_add(shows).saturating_add(members).saturating_add(self.mask(n, own));
        if copies == 0 {
            return 0;
        }
        let repeated = repeat.filter(|_| self.written.is_none()).map_or(1, |r| r.instances(Some(self.d)));
        copies.saturating_mul(repeated).saturating_mul(geometry_copies(&n.appearance.effects))
    }

    /// Counts each drawn Repeat source at every placement and the clipping boundary's mask once.
    fn written_repeat_members(&mut self, n: &Node, r: &RepeatSpec, own: bool) -> Option<usize> {
        let doc = Some(self.d);
        let members = super::for_members(n, || {
            if let Some(placed) = r.selected_source_counts(doc) {
                if placed.is_empty() {
                    return None;
                }
                return Some(
                    placed.into_iter().fold(0usize, |sum, (source, count)| sum.saturating_add(self.within(source, own).saturating_mul(count))),
                );
            }
            let count = r.instances(doc);
            if count == 0 {
                return None;
            }
            Some(self.sum(r.drawn_art(doc).iter(), own).saturating_mul(count))
        })?;
        let boundary = super::clipping_boundary(r).filter(|b| !self.leaves_out(b));
        Some(members.saturating_add(boundary.map_or(0, |b| self.mask(b, own))))
    }

    fn pattern(&mut self, name: &str, own: bool) {
        let depth = self.tile_depth + 1;
        if self.written.is_some() && depth > MAX_TILE_DEPTH {
            return;
        }
        let Some((&name, _)) = self.tiles.get_key_value(name).filter(|_| self.layers.is_none_or(|l| l.tiles)) else { return };
        if self.patterns.insert((name, own)) {
            self.pending_tiles.push_back(PendingTile { name, own, layers: self.layers, depth });
        }
    }

    fn mask(&mut self, n: &Node, own: bool) -> usize {
        let masks = self.written.is_none_or(|masks| self.layers.map_or(masks, |l| l.masks));
        let Some(mask) = n.extras().mask.as_ref().filter(|m| masks && !m.disabled) else { return 0 };
        let key = (Arc::as_ptr(&mask.art), own);
        if let Some(copies) = self.reuse(self.masks.get(&key).and_then(|(_, counts)| counts.at(self.level))) {
            return copies;
        }
        let held = || (mask.art.clone(), DrawnCounts::default());
        self.masks.entry(key).or_insert_with(held).1.counting = true;
        let count = self.count(|this| this.shown(&mask.art, own));
        self.masks.entry(key).or_insert_with(held).1.keep(self.level, count);
        count.copies
    }

    fn symbol(&mut self, name: &str, own: bool) -> usize {
        let Some((&name, &art)) = self.art.get_key_value(name) else { return 0 };
        let key = (name, own);
        if let Some(copies) = self.reuse(self.symbols.get(&key).and_then(|counts| counts.at(self.level))) {
            return copies;
        }
        self.symbols.entry(key).or_default().counting = true;
        let count = self.count(|this| this.shown(art, own));
        self.symbols.entry(key).or_default().keep(self.level, count);
        count.copies
    }

    fn file(&mut self, p: &PlacedDocument) -> usize {
        // A placement with an empty frame draws nothing.
        if self.written.is_some() && self.d.mounted_placement(p).is_some_and(|read| p.art_xf(read.frame).is_none()) {
            return 0;
        }
        if let Some(copies) = self.reuse(self.files.get(&p.key).and_then(|counts| counts.at(self.level))) {
            return copies;
        }
        self.files.entry(p.key.clone()).or_default().counting = true;
        let count = self.count(|this| this.file_art(p));
        self.files.entry(p.key.clone()).or_default().keep(self.level, count);
        count.copies
    }

    fn file_art(&mut self, p: &PlacedDocument) -> usize {
        if let Some(art) = self.d.placed_file_art(&p.key) {
            return self.shown(&art, true);
        }
        let Some(read) = p.art_read(Some(self.d)).0.filter(|_| self.files_around < MAX_DEPTH) else { return 0 };
        if let Some(art) = read.replaced_art() {
            return self.shown(art, true);
        }
        // An unmounted file uses its own resources.
        let mut nested = ClipCopies::new(&read.doc, self.file_tiles, self.written, self.files_around + 1, self.level);
        nested.layers = self.layers;
        nested.tile_depth = self.tile_depth;
        let sum = nested.shown(read.shown_art(), true);
        let copies = nested.with_tiles(sum, Some(&read.doc));
        self.cut_short |= nested.cut_short;
        self.deepest = self.deepest.max(nested.deepest);
        copies
    }
}

/// Counts objects in `n`, including copies from effects on objects, fills and strokes, and from Repeats.
/// A Repeat counts itself for each instance, each source where a placement draws it, and the boundary that
/// clips it once, all again for each copy that the distortion of the boundary makes. Records whether the outline uses a copying effect.
fn objects_drawn(d: &Document, n: &Node, copying: &mut bool) -> usize {
    let copies = n.appearance.items.iter().map(|item| geometry_copies(item_effects(item)) - 1);
    let rows = copies.fold(1, usize::saturating_add);
    let own = geometry_copies(&n.appearance.effects);
    *copying |= rows > 1 || own > 1;
    if let NodeKind::Repeat(r) = &n.kind {
        return repeat_objects_drawn(d, r, rows, copying).saturating_mul(own);
    }
    let count = |sum: usize, c: &Arc<Node>| sum.saturating_add(objects_drawn(d, c, copying));
    let members = if vectorcraft_doc::live::is_live(n) {
        n.children().into_iter().flatten().fold(rows, count)
    } else {
        crate::clip_members(n).map(|(_, c)| c).fold(rows, count)
    };
    members.saturating_mul(own)
}

/// [`objects_drawn`] for Repeat `r`, which counts as `rows` objects itself, without the copies that its own
/// effects make.
fn repeat_objects_drawn(d: &Document, r: &RepeatSpec, rows: usize, copying: &mut bool) -> usize {
    let doc = Some(d);
    let instances = r.instances(doc);
    if instances == 0 {
        return 0;
    }
    let sources = if let Some(placed) = r.selected_source_counts(doc) {
        placed.into_iter().fold(0, |sum: usize, (source, count)| sum.saturating_add(objects_drawn(d, source, copying).saturating_mul(count)))
    } else {
        let art = r.drawn_art(doc);
        art.iter().fold(0, |sum: usize, source| sum.saturating_add(objects_drawn(d, source, copying))).saturating_mul(instances)
    };
    // The boundary clips as one path without its own appearance.
    let boundary = usize::from(super::clipping_boundary(r).is_some());
    let distortion = geometry_copies(boundary_distortion(r));
    *copying |= distortion > 1;
    rows.saturating_mul(instances).saturating_add(sources).saturating_add(boundary).saturating_mul(distortion)
}

/// The effects of the boundary that distort all the copies of Repeat `r` as one group.
fn boundary_distortion(r: &RepeatSpec) -> &[Effect] {
    match &r.kind {
        RepeatKind::Repeater(grid) if grid.distorted => grid.boundary_distortion.as_deref().map_or(&[], |distortion| &distortion.effects),
        _ => &[],
    }
}

/// The objects looked into so far, each by its address and whether it is part of a clipping path, with
/// what takes its place. Objects that share art, such as an opacity mask, share its replacement. The
/// objects are held so that no other takes their address.
struct Clips {
    /// Whether to look into opacity masks.
    masks: bool,
    seen: HashMap<(*const Node, bool), Settled>,
}

/// An object looked into, and what takes its place when it changes.
struct Settled {
    _held: Arc<Node>,
    by: Option<Arc<Node>>,
}

impl Clips {
    fn settle(&mut self, n: &mut Arc<Node>) {
        if let Some(settled) = self.settled(n, false) {
            *n = settled;
        }
    }

    /// `n` without the effects that make copies in its clipping paths, or in all of it when it is part of
    /// one (`clipping`). `None` when it has none.
    fn settled(&mut self, n: &Arc<Node>, clipping: bool) -> Option<Arc<Node>> {
        // Most objects hold no others and are not in a clipping path, so they are not noted.
        if !clipping && n.children().is_none_or(Vec::is_empty) && (!self.masks || n.extras().mask.is_none()) {
            return None;
        }
        let key = (Arc::as_ptr(n), clipping);
        if let Some(settled) = self.seen.get(&key) {
            return settled.by.clone();
        }
        let by = self.make(n, clipping).map(Arc::new);
        self.seen.insert(key, Settled { _held: n.clone(), by: by.clone() });
        by
    }

    fn make(&mut self, n: &Node, clipping: bool) -> Option<Node> {
        let mut out = None;
        let plain = |effects: &mut Vec<Effect>| effects.retain(|e| !geometry_makes_copies(from_ref(e)));
        // A Repeater keeps the distortion of its boundary apart from the boundary.
        if clipping
            && matches!(&n.kind, NodeKind::Repeat(r) if geometry_makes_copies(boundary_distortion(r)))
            && let NodeKind::Repeat(r) = &mut out.get_or_insert_with(|| n.clone()).kind
            && let RepeatKind::Repeater(grid) = &mut r.kind
            && let Some(distortion) = &mut grid.boundary_distortion
        {
            plain(&mut distortion.effects);
        }
        if clipping && makes_copies(n) {
            let appearance = &mut out.get_or_insert_with(|| n.clone()).appearance;
            plain(&mut appearance.effects);
            appearance.items.iter_mut().for_each(|item| plain(item.effects_mut()));
        }
        let clip = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            if let Some(c) = self.settled(c, clipping || Some(i) == clip)
                && let Some(member) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|members| members.get_mut(i))
            {
                *member = c;
            }
        }
        if self.masks
            && let Some(mask) = &n.extras().mask
            && let Some(art) = self.settled(&mask.art, false)
            && let Some(mask) = &mut out.get_or_insert_with(|| n.clone()).extras_mut().mask
        {
            mask.art = art;
        }
        out
    }
}
