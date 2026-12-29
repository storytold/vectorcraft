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

use vectorcraft_doc::blend::blend_steps_sum;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::pattern::MAX_TILE_DEPTH;
use vectorcraft_doc::placed_document::MAX_DEPTH;
use vectorcraft_doc::{Appearance, BlendSpec, Document, Effect, Node, NodeKind, PlacedDocument};

use super::{item_effects, makes_copies};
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
/// those in opacity masks, symbols and pattern tiles. Any other bake leaves those to the one after it. The
/// Repeats in clipping paths stay: [`drop_clip_repeats`] takes their instances out when they do not fit.
pub(super) fn drop_clip_copies(d: &mut Document, places: bool) {
    drop_from_clips(d, places, Dropped::EFFECTS);
}

/// Leaves one instance of each Repeat in the clipping paths of `d`, those in its opacity masks, symbols and
/// pattern tiles too. The effects in them stay.
pub(super) fn drop_clip_repeats(d: &mut Document) {
    drop_from_clips(d, true, Dropped { effects: false, repeats: true });
}

/// Takes `dropped` out of the clipping paths in the layers of `d`, and when `resources` is on out of those in
/// its opacity masks, symbols and pattern tiles too.
fn drop_from_clips(d: &mut Document, resources: bool, dropped: Dropped) {
    let mut clips = Clips::new(resources, dropped);
    for layer in &mut d.layers {
        clips.settle(layer);
    }
    if !resources {
        return;
    }
    clips.settle_resources(d, &|_, _| true);
}

/// Removes copying effects from the clipping paths of one piece of art, and with `masks` from those in its
/// opacity masks. `None` when it has none.
pub(super) fn drop_art_clip_copies(n: &Node, masks: bool) -> Option<Node> {
    Clips::new(masks, Dropped::EFFECTS).make(n, false)
}

/// Clipping path `clip` without the effects that make copies, in it and in its members, and with one
/// instance of each Repeat.
pub fn clip_without_copies(clip: &Node) -> Node {
    Clips::new(false, Dropped::ALL).make(clip, true).unwrap_or_else(|| clip.clone())
}

/// `n` with every clipping path in it as [`clip_without_copies`] gives it, those in its opacity masks
/// too. `None` when they make no copies.
pub fn clips_without_copies(n: &Node) -> Option<Node> {
    Clips::new(true, Dropped::ALL).make(n, false)
}

/// Does clipping path `clip` make copies, by an effect or a Repeat in it?
fn clip_makes_copies(clip: &Node) -> bool {
    holds(clip, &|n| makes_copies(n) || repeats(n))
}

/// Does `n` or an object in it, shown or hidden, match `wants`?
fn holds(n: &Node, wants: &impl Fn(&Node) -> bool) -> bool {
    wants(n) || n.children().into_iter().flatten().any(|c| holds(c, wants))
}

/// Is `n` a Repeat whose instances no other limit counts? Those of a distorted Repeater take from what
/// Repeaters may generate.
fn repeats(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(r) if !r.distorted())
}

/// The objects that evaluating clipping path `clip` makes, 0 when nothing in it makes copies.
/// A count above the object limit may be partial.
pub fn clip_copies(clip: &Node) -> usize {
    let mut copying = false;
    let count = objects_drawn(clip, true, super::made::limit(), &mut copying);
    if copying { count } else { 0 }
}

/// Clipping path `clip` of `holder` as it draws when the holder is open ([`open_copied_clips`]): with its
/// copies, and as the path of its region ([`clip_region`]) when it clips by overlap. `None` when neither the
/// path nor the holder's own fills and strokes paint.
pub fn drawn_clip(holder: &Node, clip: &Node) -> Option<Node> {
    if !crate::clip_paints(clip) && !holder.appearance.items.iter().any(crate::draws) {
        return None;
    }
    Some(if clip.clips_by_overlap() { clip_region(clip) } else { clip.clone() })
}

/// The region that clipping path `clip` clips to, as a path without paint that has the id of `clip`. It is
/// empty and hidden when nothing shapes the region.
pub fn clip_region(clip: &Node) -> Node {
    let path = |path| Node::path(clip.id, path, Appearance::default());
    let Some((outline, rule)) = crate::clip_outline(clip) else {
        return Node { visible: false, ..path(craft_geom::PathData::default()) };
    };
    let mut region = path(craft_geom::PathData::from_bezpath(&outline));
    if let NodeKind::Path { rule: fill_rule, .. } = &mut region.kind {
        *fill_rule = rule;
    }
    region
}

/// Opens the groups and layers in `n` whose clipping paths make copies, so that they show all their
/// members. `opened` takes the holder and its path and returns the replacement path.
/// Returns whether any clips opened.
pub fn open_copied_clips(n: &mut Arc<Node>, opened: &dyn Fn(&Node, &Node) -> Node) -> bool {
    if !holds(n, &|n| n.clipping_path().is_some_and(|clip| clip_makes_copies(clip))) {
        return false;
    }
    let n = Arc::make_mut(n);
    // A Repeat with one instance makes no copies.
    let copied = n.clipping_path().is_some_and(|clip| clip_copies(clip) > 0);
    let at = n.clipping_path_index().filter(|_| copied);
    if let Some(at) = at {
        if let Some(mut member) = n.clipping_path().map(|clip| opened(n, clip))
            && let Some(clip) = n.children_mut().and_then(|children| children.get_mut(at))
        {
            member.set_clipping_path(false);
            *clip = Arc::new(member);
        }
        n.set_clips(false);
    }
    let mut any = at.is_some();
    for c in n.children_mut().into_iter().flatten() {
        any |= open_copied_clips(c, opened);
    }
    any
}

/// `d` with `layers` in place of its own, to measure its art in with [`open_copied_clips`] applied to the
/// layers, the symbols and the placed files. Type that shows a symbol inline keeps its layout.
pub fn layers_with_open_clips(d: &Document, layers: &[Arc<Node>], opened: &dyn Fn(&Node, &Node) -> Node) -> Document {
    let mut out = d.clone();
    out.layers = layers.to_vec();
    let mut out = out.with_placed_art().into_owned();
    for layer in &mut out.layers {
        open_copied_clips(layer, opened);
    }
    let before = out.clone();
    let mut symbols = false;
    for symbol in &mut out.symbols {
        symbols |= open_copied_clips(&mut symbol.art, opened);
    }
    if symbols {
        out.keep_inline_sizes_of(&before);
    }
    for (key, mut art) in out.placed_art() {
        if open_copied_clips(&mut art, opened) {
            out.set_placed_art(&key, art);
        }
    }
    out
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
    ClipCopies::measured(d, layers, false) > super::made::limit()
}

/// [`clip_copies_pass_limit`] of what measuring the size of a file of `layers` looks into: no hidden objects,
/// except where a blend can show them, no top-level template layers and no pattern tiles.
pub fn sized_clip_copies_pass_limit(d: &Document, layers: &[Arc<Node>]) -> bool {
    ClipCopies::measured(d, layers, true) > super::made::limit()
}

/// `d` with `layers` in place of its own and every clipping path as [`clip_without_copies`] gives it, those
/// of its symbols, patterns and placed files too.
pub fn layers_without_clip_copies(d: &Document, layers: &[Arc<Node>]) -> Document {
    let mut out = d.clone();
    out.layers = layers.to_vec();
    let mut out = out.with_placed_art().into_owned();
    drop_from_clips(&mut out, true, Dropped::ALL);
    Clips::new(true, Dropped::ALL).settle_files(&mut out);
    out
}

/// The resources that placed files use if their clipping paths exceed the copy limit.
/// `masks`: whether an export that places no symbols writes opacity masks.
/// `enter_layer` is called for each top-level layer before it is looked into.
pub(super) fn file_clips_over_limit(d: &Document, masks: bool, enter_layer: &dyn Fn(&Node)) -> Option<FileClipResources> {
    let mut tiles = FileTiles::default();
    let mut copies = ClipCopies::new(d, &mut tiles, Some(masks), 0, 0);
    copies.counted = Counted::Files;
    (copies.written(enter_layer) > super::made::limit()).then(|| FileClipResources {
        symbols: copies.file_symbols.into_iter().map(str::to_owned).collect(),
        patterns: copies.patterns.into_iter().filter(|(_, own)| *own).map(|(name, _)| name.to_owned()).collect(),
    })
}

/// Whether the Repeats in the clipping paths of document `d`, without those in its placed files, make more
/// instances than the limit on generated objects, those of a symbol counted wherever the export draws it. A
/// writer makes them again for each clip group. `masks` and `enter_layer` are as in [`file_clips_over_limit`].
pub(super) fn repeats_pass_limit(d: &Document, masks: bool, enter_layer: &dyn Fn(&Node)) -> bool {
    // Counting lays out the Repeats around the clip groups, which most documents can do without.
    if !d.any_node(|n| n.clipping_path().is_some_and(|clip| holds(clip, &repeats))) {
        return false;
    }
    let mut tiles = FileTiles::default();
    let mut copies = ClipCopies::new(d, &mut tiles, Some(masks), 0, 0);
    copies.counted = Counted::Repeats;
    copies.written(enter_layer) > super::made::limit()
}

/// The names of the symbols and patterns that the art of placed files draws. The document can have others.
pub(super) struct FileClipResources {
    symbols: HashSet<String>,
    patterns: HashSet<String>,
}

/// Takes the effects that make copies, and the instances of Repeats after the first, out of the clipping
/// paths in the placed files of prepared document `d`, for whatever draws or measures the files in `d`.
pub(super) fn drop_file_clip_copies(d: &mut Document, resources: &FileClipResources) {
    let mut clips = Clips::new(true, Dropped::ALL);
    clips.settle_resources(d, &|pattern, name| if pattern { resources.patterns.contains(name) } else { resources.symbols.contains(name) });
    clips.settle_files(d);
}

/// The copies in a piece of art drawn from `level`, and the deepest level that it reaches, which is past
/// [`MAX_DRAWN_DEPTH`] when that limit leaves some of it out.
#[derive(Clone, Copy, Default)]
struct DrawnCount {
    copies: usize,
    level: usize,
    deepest: usize,
}

impl DrawnCount {
    /// This count for the same art drawn from `level`, `None` when the depth limit leaves out more or less
    /// of it there.
    fn at(self, level: usize) -> Option<Self> {
        let deepest = level + self.deepest.saturating_sub(self.level);
        let same = level == self.level || self.deepest <= MAX_DRAWN_DEPTH && deepest <= MAX_DRAWN_DEPTH;
        same.then_some(Self { level, deepest, ..self })
    }
}

/// The counts of one piece of art from the levels it was looked into at.
#[derive(Default)]
struct DrawnCounts(Vec<DrawnCount>);

impl DrawnCounts {
    /// The newest count that holds from `level`.
    fn at(&self, level: usize) -> Option<DrawnCount> {
        self.0.iter().rev().find_map(|count| count.at(level))
    }

    /// Until [`Self::finish`], the art counts as nothing from any level: art that shows itself draws
    /// nothing there.
    fn start(&mut self) {
        self.0.push(DrawnCount::default());
    }

    fn finish(&mut self, count: DrawnCount) {
        self.0.pop();
        self.0.push(count);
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

/// The clipping paths whose copies [`ClipCopies`] counts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Counted {
    /// Those of the document and of its placed files.
    All,
    /// Those in the placed files.
    Files,
    /// Those of the document that hold a Repeat.
    Repeats,
}

/// Counts the copies that the clipping paths of a document make each time all of it is drawn.
struct ClipCopies<'a, 'tiles> {
    d: &'a Document,
    counted: Counted,
    file_tiles: &'tiles mut FileTiles,
    /// The art of each symbol, by name: that of the first symbol of the name.
    art: HashMap<&'a str, &'a Arc<Node>>,
    /// The tile art of each pattern, by name: that of the first pattern of the name.
    tiles: HashMap<&'a str, &'a [Arc<Node>]>,
    /// The copies in the art of each symbol, opacity mask and placed file looked into, by its name, address
    /// or key and whether clipping paths outside placed files count there. The masks are held so that no
    /// other takes their address.
    symbols: HashMap<(&'a str, bool), DrawnCounts>,
    file_symbols: HashSet<&'a str>,
    masks: HashMap<(*const Node, bool), (Arc<Node>, DrawnCounts)>,
    files: HashMap<String, DrawnCounts>,
    /// The patterns found so far and the tiles still to count.
    patterns: HashSet<(&'a str, bool)>,
    pending_tiles: VecDeque<PendingTile<'a>>,
    /// How many tiles surround the art being counted.
    tile_depth: u32,
    /// Whether an export writes opacity masks, when only what it writes counts ([`super::written_layers`]).
    written: Option<bool>,
    /// Whether only what the size of a file is measured by counts ([`sized_clip_copies_pass_limit`]).
    sized: bool,
    layers: Option<super::WrittenLayers>,
    /// How many files `d` is placed in.
    files_around: usize,
    /// How deep the art looked into draws, the art around `d` included.
    level: usize,
    /// The deepest level that the walk reached, or one past [`MAX_DRAWN_DEPTH`] when it left out deeper art.
    deepest: usize,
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
            counted: Counted::All,
            file_tiles,
            art: d.symbols.iter().rev().map(|s| (s.name.as_str(), &s.art)).collect(),
            tiles: d.patterns.iter().rev().map(|p| (p.name.as_str(), &p.art[..])).collect(),
            symbols: HashMap::new(),
            file_symbols: HashSet::new(),
            masks: HashMap::new(),
            files: HashMap::new(),
            patterns: HashSet::new(),
            pending_tiles: VecDeque::new(),
            tile_depth: 0,
            written,
            sized: false,
            layers: None,
            files_around,
            level,
            deepest: level,
        }
    }

    /// The copies in `d` with `layers` as its layers, those in hidden objects too unless `sized`.
    fn measured(d: &'a Document, layers: &[Arc<Node>], sized: bool) -> usize {
        let mut tiles = FileTiles::default();
        let mut copies = ClipCopies::new(d, &mut tiles, None, 0, 0);
        copies.sized = sized;
        let sum = copies.sum(layers.iter().filter(|layer| !sized || !layer.is_template()), true);
        copies.with_tiles(sum, None).saturating_add(tiles.total())
    }

    /// The copies that an export writes.
    fn written(&mut self, enter_layer: &dyn Fn(&Node)) -> usize {
        let mut sum = 0_usize;
        for layer in &self.d.layers {
            enter_layer(layer);
            self.set_layers(super::written_layers());
            sum = sum.saturating_add(self.within(layer, self.counted != Counted::Files));
            if self.counted != Counted::Files && sum > super::made::limit() {
                return sum;
            }
        }
        self.with_tiles(sum, None).saturating_add(self.file_tiles.total())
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
            if self.counted != Counted::Files && sum > super::made::limit() {
                break;
            }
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

    /// The copies of a `count` made before from this level, or from one where the depth limit leaves out
    /// as much.
    fn reuse(&mut self, count: Option<DrawnCount>) -> Option<usize> {
        let count = count?;
        self.deepest = self.deepest.max(count.deepest);
        Some(count.copies)
    }

    /// Counts the copies that `draw` finds, with the deepest level it reaches, through reused counts too.
    fn count(&mut self, draw: impl FnOnce(&mut Self) -> usize) -> DrawnCount {
        let before = std::mem::replace(&mut self.deepest, self.level);
        let copies = super::with_blend(false, || draw(self));
        let count = DrawnCount { copies, level: self.level, deepest: self.deepest };
        self.deepest = self.deepest.max(before);
        count
    }

    fn sum<'n>(&mut self, art: impl IntoIterator<Item = &'n Arc<Node>>, own: bool) -> usize {
        let mut sum = 0usize;
        for n in art {
            sum = sum.saturating_add(self.within(n, own));
            if self.counted != Counted::Files && sum > super::made::limit() {
                break;
            }
        }
        sum
    }

    /// Whether the export, or the measure of its size, draws nothing of `n`.
    fn leaves_out(&self, n: &Node) -> bool {
        if self.written.is_none() {
            return self.sized && !n.visible && !super::IN_BLEND.get();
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
            self.deepest = MAX_DRAWN_DEPTH + 1;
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
        let clip = n.clipping_path().filter(|clip| own && self.counts(clip));
        let copies = clip.map_or(0, |clip| {
            if self.counted == Counted::Repeats {
                return repeated_objects(clip);
            }
            clip_copies(clip)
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
        let members = members.unwrap_or_else(|| {
            super::for_members(n, || match &n.kind {
                // Nothing in a blend at the depth limit draws, nor do its steps.
                NodeKind::Blend { children, spec } if self.level < MAX_DRAWN_DEPTH => {
                    with_steps(children, spec, self.counted == Counted::Files, |c| self.within(c, own))
                }
                _ => self.sum(n.children().into_iter().flatten(), own),
            })
        });
        let copies = copies.saturating_add(shows).saturating_add(members).saturating_add(self.mask(n, own));
        if copies == 0 {
            return 0;
        }
        // A Repeat that places no instances counts its source once, as a crop of an object in it does.
        let repeated = repeat.filter(|_| self.written.is_none()).map_or(1, |r| r.instances(Some(self.d)).max(1));
        copies.saturating_mul(repeated).saturating_mul(geometry_copies(&n.appearance.effects))
    }

    /// Counts each drawn Repeat source at every placement and the clipping boundary's mask once.
    fn written_repeat_members(&mut self, n: &Node, r: &vectorcraft_doc::RepeatSpec, own: bool) -> Option<usize> {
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
        if self.sized || self.written.is_some() && depth > MAX_TILE_DEPTH {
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
        self.masks.entry(key).or_insert_with(|| (mask.art.clone(), DrawnCounts::default())).1.start();
        let count = self.count(|this| this.shown(&mask.art, own));
        if let Some((_, counts)) = self.masks.get_mut(&key) {
            counts.finish(count);
        }
        count.copies
    }

    fn symbol(&mut self, name: &str, own: bool) -> usize {
        let Some((&name, &art)) = self.art.get_key_value(name) else { return 0 };
        if own && self.counted == Counted::Files && self.level < MAX_DRAWN_DEPTH {
            self.file_symbols.insert(name);
        }
        let key = (name, own);
        if let Some(copies) = self.reuse(self.symbols.get(&key).and_then(|counts| counts.at(self.level))) {
            return copies;
        }
        self.symbols.entry(key).or_default().start();
        let count = self.count(|this| this.shown(art, own));
        if let Some(counts) = self.symbols.get_mut(&key) {
            counts.finish(count);
        }
        count.copies
    }

    /// Can clipping path `clip` make copies that count?
    fn counts(&self, clip: &Node) -> bool {
        if self.counted == Counted::Repeats { holds(clip, &repeats) } else { clip_makes_copies(clip) }
    }

    fn file(&mut self, p: &PlacedDocument) -> usize {
        if self.counted == Counted::Repeats {
            return 0;
        }
        // A placement with an empty frame draws nothing.
        if self.written.is_some() && self.d.mounted_placement(p).is_some_and(|read| p.art_xf(read.frame).is_none()) {
            return 0;
        }
        if let Some(copies) = self.reuse(self.files.get(&p.key).and_then(|counts| counts.at(self.level))) {
            return copies;
        }
        self.files.entry(p.key.clone()).or_default().start();
        let count = self.count(|this| this.file_art(p));
        if let Some(counts) = self.files.get_mut(&p.key) {
            counts.finish(count);
        }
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
        nested.sized = self.sized;
        nested.layers = self.layers;
        nested.tile_depth = self.tile_depth;
        let sum = nested.shown(read.shown_art(), true);
        let copies = nested.with_tiles(sum, Some(&read.doc));
        self.deepest = self.deepest.max(nested.deepest);
        copies
    }
}

/// Sums `count` over the keys and over the steps of pairs where a key counts or holds a hidden object.
/// Each step uses its own visibility. After the sum exceeds the limit, `all_keys` keeps visiting keys
/// to record their resources.
fn with_steps(keys: &[Arc<Node>], spec: &BlendSpec, all_keys: bool, mut count: impl FnMut(&Node) -> usize) -> usize {
    let limit = super::made::limit();
    let mut sum = 0usize;
    let mut stepped = Vec::with_capacity(keys.len());
    for key in keys {
        let copies = count(key);
        sum = sum.saturating_add(copies);
        if sum > limit && !all_keys {
            return sum;
        }
        stepped.push(copies > 0 || holds(key, &|n| !n.visible));
    }
    if sum > limit {
        return sum;
    }
    let steps = super::with_blend(false, || blend_steps_sum(keys, spec, |i| stepped[i] || stepped[i + 1], limit.saturating_sub(sum), count));
    sum.saturating_add(steps)
}

/// Counts objects in `n`, including all blend steps, Repeat instances, and, with `effects`, copies from
/// effects on objects, fills and strokes. Records whether the outline uses a counted effect that copies
/// or a Repeat with more than one instance. The count can stop above the object limit. Repeats are laid
/// out without a document, as in [`crate::clip_outline`].
fn objects_drawn(n: &Node, effects: bool, most: usize, copying: &mut bool) -> usize {
    let made = |list: &[Effect]| if effects { geometry_copies(list) } else { 1 };
    let copies = n.appearance.items.iter().map(|item| made(item_effects(item)) - 1);
    let rows = copies.fold(1, usize::saturating_add);
    let own = made(&n.appearance.effects);
    let repeated = if let NodeKind::Repeat(r) = &n.kind { r.instances(None) } else { 1 };
    *copying |= rows > 1 || own > 1 || repeated > 1 && repeats(n);
    let mut members = rows;
    for child in outline_members(n) {
        if members > most && (!effects || *copying) {
            break;
        }
        members = members.saturating_add(objects_drawn(child, effects, most.saturating_sub(members), copying));
    }
    let steps = match &n.kind {
        // The steps show the hidden members of keys that blend member by member.
        NodeKind::Blend { children, spec } => {
            let room = most.saturating_sub(members);
            let steps =
                if members > most { 0 } else { blend_steps_sum(children, spec, |_| true, room, |step| objects_drawn(step, effects, room, copying)) };
            // Steps can reveal copying that was hidden in the keys.
            if effects && !*copying && (members > most || steps > room) && clip_makes_copies(n) {
                blend_steps_sum(
                    children,
                    spec,
                    |_| true,
                    0,
                    |step| {
                        objects_drawn(step, effects, 0, copying);
                        usize::from(*copying)
                    },
                );
            }
            steps
        }
        _ => 0,
    };
    let members = members.saturating_add(steps);
    members.saturating_mul(repeated).saturating_mul(own)
}

/// Counts the objects in the instances of the Repeats in clipping path `n` that have more than one, without
/// the copies that effects make: baking counts those.
fn repeated_objects(n: &Node) -> usize {
    if let NodeKind::Repeat(r) = &n.kind
        && repeats(n)
    {
        match r.instances(None) {
            0 => return 0,
            1 => {}
            _ => return objects_drawn(n, false, super::made::limit(), &mut false),
        }
    }
    if let NodeKind::Blend { children, spec } = &n.kind {
        return with_steps(children, spec, false, repeated_objects);
    }
    let mut sum = 0usize;
    for child in outline_members(n) {
        sum = sum.saturating_add(repeated_objects(child));
        if sum > super::made::limit() {
            break;
        }
    }
    sum
}

/// The members of clipping path `n` that shape its outline.
fn outline_members(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    let live = vectorcraft_doc::live::is_live(n);
    let sources = n.children().filter(|_| live).into_iter().flatten();
    sources.chain(crate::clip_members(n).filter(move |_| !live).map(|(_, c)| c))
}

/// The objects looked into so far, each by its address and whether it is part of a clipping path, with
/// what takes its place. Objects that share art, such as an opacity mask, share its replacement. The
/// objects are held so that no other takes their address.
struct Clips {
    /// Whether to look into opacity masks.
    masks: bool,
    dropped: Dropped,
    seen: HashMap<(*const Node, bool), Settled>,
}

/// What [`Clips`] takes out of clipping paths.
#[derive(Clone, Copy)]
struct Dropped {
    /// The effects that make copies.
    effects: bool,
    /// The instances of each Repeat after the first.
    repeats: bool,
}

impl Dropped {
    const EFFECTS: Self = Self { effects: true, repeats: false };
    const ALL: Self = Self { effects: true, repeats: true };
}

/// An object looked into, and what takes its place when it changes.
struct Settled {
    _held: Arc<Node>,
    by: Option<Arc<Node>>,
}

impl Clips {
    fn new(masks: bool, dropped: Dropped) -> Self {
        Self { masks, dropped, seen: HashMap::new() }
    }

    fn settle(&mut self, n: &mut Arc<Node>) {
        if let Some(settled) = self.settled(n, false) {
            *n = settled;
        }
    }

    fn settle_files(&mut self, d: &mut Document) {
        for (key, art) in d.placed_art() {
            if let Some(art) = self.settled(&art, false) {
                d.set_placed_art(&key, art);
            }
        }
    }

    fn settle_resources(&mut self, d: &mut Document, includes: &dyn Fn(bool, &str) -> bool) {
        let before = d.symbols.iter().any(|s| includes(false, &s.name) && self.settled(&s.art, false).is_some()).then(|| d.clone());
        for symbol in d.symbols.iter_mut().filter(|s| includes(false, &s.name)) {
            self.settle(&mut symbol.art);
        }
        if let Some(before) = before {
            d.keep_inline_sizes_of(&before);
        }
        for tile in d.patterns.iter_mut().filter(|p| includes(true, &p.name)).flat_map(|p| &mut p.art) {
            self.settle(tile);
        }
    }

    /// `n` without what [`Self::dropped`] takes out of its clipping paths, or of all of it when it is part of
    /// one (`clipping`). `None` when it stays as it is.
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
        if clipping
            && self.dropped.repeats
            && repeats(n)
            && let NodeKind::Repeat(r) = &n.kind
        {
            let mut one = n.clone();
            one.kind = r.first_instance();
            return Some(self.make(&one, true).unwrap_or(one));
        }
        let mut out = None;
        if clipping && self.dropped.effects && makes_copies(n) {
            let plain = |effects: &mut Vec<Effect>| effects.retain(|e| !geometry_makes_copies(from_ref(e)));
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
