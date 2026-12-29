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
use vectorcraft_doc::{Appearance, BlendSpec, Document, Effect, Node, NodeKind, PlacedDocument, RepeatKind, RepeatSpec};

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
    drop_from_clips(d, true, Dropped { effects: false, repeats: true, painted: true });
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
/// too. One that is painted keeps its copies, which draw ([`clip_or_holder_paints`]). `None` when none
/// changes.
pub fn clips_without_copies(n: &Node) -> Option<Node> {
    Clips::new(true, Dropped::UNPAINTED).make(n, false)
}

/// Is the shape of clipping path `clip` painted, by its own fills and strokes or by those of `holder`, the
/// group or layer that it clips? A hidden path paints nothing itself.
pub fn clip_or_holder_paints(holder: &Node, clip: &Node) -> bool {
    holder.appearance.items.iter().any(crate::draws) || clip.visible && crate::clip_paints(clip)
}

/// Does clipping path `clip` make copies, by an effect or a Repeat in it?
fn clip_makes_copies(clip: &Node) -> bool {
    holds(clip, &|n| makes_copies(n) || matches!(&n.kind, NodeKind::Repeat(r) if repeats(n) || geometry_makes_copies(boundary_distortion(r))))
}

/// Does `n` clip by a path that makes copies, as [`open_copied_clips`] opens it? A Repeat with one instance
/// makes none.
pub fn clips_by_copies(n: &Node) -> bool {
    n.clipping_path().is_some_and(|clip| clip_makes_copies(clip) && clip_copies(clip) > 0)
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
pub fn clip_copies(clip: &Node) -> usize {
    let mut outline = Outline::new(true);
    let count = outline.objects(clip);
    if outline.copying { count } else { 0 }
}

/// Clipping path `clip` as it draws when its holder is open ([`open_copied_clips`]): with its copies, and as
/// the path of its region ([`clip_region`]) when it clips by overlap or is hidden. `None` when nothing
/// paints it: `painted` tells whether the holder, or a group or layer around it, paints its shape, and a
/// hidden path paints nothing itself.
pub fn drawn_clip(painted: bool, clip: &Node) -> Option<Node> {
    if !painted && !(clip.visible && crate::clip_paints(clip)) {
        return None;
    }
    Some(if clip.clips_by_overlap() || !clip.visible { clip_region(clip) } else { clip.clone() })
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
/// members. `opened` takes whether the fills or strokes of the holder, or of a group or layer around it,
/// paint the shape of its path, and the path. It returns the replacement path.
/// Returns whether any clips opened.
pub fn open_copied_clips(n: &mut Arc<Node>, opened: &dyn Fn(bool, &Node) -> Node) -> bool {
    open_clips_in(n, false, opened)
}

/// [`open_copied_clips`] in `n`, whose shape the groups and layers around it paint when `around`.
fn open_clips_in(n: &mut Arc<Node>, around: bool, opened: &dyn Fn(bool, &Node) -> Node) -> bool {
    if !holds(n, &|n| n.clipping_path().is_some_and(|clip| clip_makes_copies(clip))) {
        return false;
    }
    let n = Arc::make_mut(n);
    let painted = around || n.appearance.items.iter().any(crate::draws);
    let (clips, path) = (n.clips(), n.clipping_path_index());
    let at = path.filter(|_| clips_by_copies(n));
    if let Some(at) = at {
        if let Some(mut member) = n.clipping_path().map(|clip| opened(painted, clip))
            && let Some(clip) = n.children_mut().and_then(|children| children.get_mut(at))
        {
            member.set_clipping_path(false);
            *clip = Arc::new(member);
        }
        n.set_clips(false);
    }
    let mut any = at.is_some();
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        // Of an object that clips, the paint around the members takes the shape of the path alone.
        any |= open_clips_in(c, painted && (!clips || path == Some(i)), opened);
    }
    any
}

/// `d` with `layers` in place of its own, to measure its art in with [`open_copied_clips`] applied to the
/// layers, the symbols and the placed files. Type that shows a symbol inline keeps its layout.
pub fn layers_with_open_clips(d: &Document, layers: &[Arc<Node>], opened: &dyn Fn(bool, &Node) -> Node) -> Document {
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
    let placed = out.placed_art();
    let files: HashMap<String, Arc<Node>> = placed.iter().cloned().collect();
    let mut painted = HashSet::new();
    for n in before.layers.iter().chain(before.symbols.iter().map(|symbol| &symbol.art)) {
        note_painted_files(n, false, &files, &mut painted);
    }
    for (key, mut art) in placed {
        if open_clips_in(&mut art, painted.contains(&key), opened) {
            out.set_placed_art(&key, art);
        }
    }
    out
}

/// Adds to `painted` the keys of the placed `files` in `n` whose shapes a group or layer paints, one around
/// `n` when `around`. A group paints the shapes of a placed file in it, but not those of a symbol instance.
fn note_painted_files(n: &Node, around: bool, files: &HashMap<String, Arc<Node>>, painted: &mut HashSet<String>) {
    let paints = around || n.appearance.items.iter().any(crate::draws);
    if let NodeKind::PlacedDocument(p) = &n.kind
        && paints
        && let Some(art) = files.get(&p.key)
        && painted.insert(p.key.clone())
    {
        note_painted_files(art, true, files, painted);
    }
    let (clips, path) = (n.clips(), n.clipping_path_index());
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        note_painted_files(c, paints && (!clips || path == Some(i)), files, painted);
    }
}

/// `d` to measure its objects in, with every clipping path as [`clip_without_copies`] gives it: those of
/// its symbols, patterns and placed files too. `None` when all the copies that the clipping paths make fit
/// in the limit on generated objects, those of a symbol or file counted wherever `d` shows it. Measuring
/// each object of `d` would make them again for each clip group.
pub fn measured_without_clip_copies(d: &Document) -> Option<Document> {
    clip_copies_pass_limit(d, &d.layers).then(|| with_clips_dropped(d, &d.layers, Dropped::ALL))
}

/// The hidden objects whose clipping path copies count when a document is measured. Those that a blend can
/// show always count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HiddenClips {
    /// All of them.
    Counted,
    /// Hidden layers, but no other hidden objects.
    InLayers,
    /// None.
    LeftOut,
}

/// [`layers_without_clip_copies`] of `d` when the copies that its clipping paths make with `layers` do not
/// fit in the limit on generated objects. `None` when they fit. `hidden` tells which hidden objects count.
/// Top-level template layers do not count.
pub fn measured_layers_without_clip_copies(d: &Document, layers: &[Arc<Node>], hidden: HiddenClips) -> Option<Document> {
    let counted: Vec<Arc<Node>> = layers.iter().filter(|layer| !layer.is_template()).cloned().collect();
    let past = ClipCopies::measured(d, &counted, hidden, false) > super::made::limit();
    past.then(|| layers_without_clip_copies(d, layers))
}

/// Checks whether the clipping path copies in `d` with `layers` exceed the generated object limit.
pub fn clip_copies_pass_limit(d: &Document, layers: &[Arc<Node>]) -> bool {
    ClipCopies::measured(d, layers, HiddenClips::Counted, false) > super::made::limit()
}

/// [`clip_copies_pass_limit`] of what measuring the size of a file of `layers` looks into: no hidden objects,
/// except where a blend can show them, no top-level template layers and no pattern tiles.
pub fn sized_clip_copies_pass_limit(d: &Document, layers: &[Arc<Node>]) -> bool {
    ClipCopies::measured(d, layers, HiddenClips::LeftOut, true) > super::made::limit()
}

/// `d` with `layers` in place of its own and every clipping path as [`clips_without_copies`] gives it, those
/// of its symbols, patterns and placed files too.
pub fn layers_without_clip_copies(d: &Document, layers: &[Arc<Node>]) -> Document {
    with_clips_dropped(d, layers, Dropped::UNPAINTED)
}

/// `d` with `layers` in place of its own and without `dropped` in every clipping path, those of its symbols,
/// patterns and placed files too.
fn with_clips_dropped(d: &Document, layers: &[Arc<Node>], dropped: Dropped) -> Document {
    let mut out = d.clone();
    out.layers = layers.to_vec();
    let mut out = out.with_placed_art().into_owned();
    drop_from_clips(&mut out, true, dropped);
    Clips::new(true, dropped).settle_files(&mut out);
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
        patterns: copies.patterns.into_iter().filter(|(_, own, _)| *own).map(|(name, ..)| name.to_owned()).collect(),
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
    /// The patterns found so far, each with what the export writes where it is used, and the tiles still to
    /// count.
    patterns: HashSet<(&'a str, bool, Option<super::WrittenLayers>)>,
    pending_tiles: VecDeque<PendingTile<'a>>,
    /// How many tiles surround the art being counted.
    tile_depth: u32,
    /// Whether an export writes opacity masks, when only what it writes counts ([`super::written_layers`]).
    written: Option<bool>,
    /// Whether only what the size of a file is measured by counts ([`sized_clip_copies_pass_limit`]).
    sized: bool,
    /// The hidden objects that count in a measure.
    hidden: HiddenClips,
    layers: Option<super::WrittenLayers>,
    /// How many files `d` is placed in.
    files_around: usize,
    /// How deep the art looked into draws, the art around `d` included.
    level: usize,
    /// The deepest level that the art being counted draws at, and whether the depth limit left some of it out.
    deepest: usize,
    cut_short: bool,
    /// In a blend, the copies in each object counted so far, by its address, and how many of them its own
    /// opacity mask holds. The keys outlive the count, so none of their objects shares its address.
    in_keys: Option<HashMap<*const Node, (usize, usize)>>,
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
            hidden: HiddenClips::Counted,
            layers: None,
            files_around,
            level,
            deepest: level,
            cut_short: false,
            in_keys: None,
        }
    }

    /// The copies in `d` with `layers` as its layers, without its pattern tiles and the top-level template
    /// layers when `sized`.
    fn measured(d: &'a Document, layers: &[Arc<Node>], hidden: HiddenClips, sized: bool) -> usize {
        let mut tiles = FileTiles::default();
        let mut copies = ClipCopies::new(d, &mut tiles, None, 0, 0);
        (copies.sized, copies.hidden) = (sized, hidden);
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
            if self.is_past(sum) {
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

    /// Adds each used tile once, including tiles used by other tiles. A tile used in layers of which the
    /// export writes different art counts as where the most of it is written.
    /// Visits tiles in order of nesting depth, so the first visit is the shallowest.
    /// An unmounted file's tiles count separately from the art each placement draws.
    fn with_tiles(&mut self, sum: usize, file: Option<&Arc<Document>>) -> usize {
        let mut counted: HashMap<(&str, bool), usize> = HashMap::new();
        while let Some(PendingTile { name, own, layers, depth }) = self.pending_tiles.pop_front() {
            if self.is_past(sum) {
                break;
            }
            self.set_layers(layers);
            self.tile_depth = depth;
            let tile = self.tiles[name];
            let copies = super::with_blend(false, || self.sum(tile, own));
            if let Some(file) = file {
                self.file_tiles.count(file, name, copies);
            } else {
                let most = counted.entry((name, own)).or_default();
                *most = (*most).max(copies);
            }
        }
        counted.into_values().fold(sum, usize::saturating_add)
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
        let mut sum = 0_usize;
        for n in art {
            sum = sum.saturating_add(self.within(n, own));
            if self.is_past(sum) {
                break;
            }
        }
        sum
    }

    /// Whether `sum` is past the limit, so that nothing more has to be counted. The count for placed files
    /// goes on: it also finds the resources that they use.
    fn is_past(&self, sum: usize) -> bool {
        self.counted != Counted::Files && sum > super::made::limit()
    }

    /// Whether the export, or the measure of its size, draws nothing of `n`.
    fn leaves_out(&self, n: &Node) -> bool {
        if self.written.is_none() {
            let counted = match self.hidden {
                HiddenClips::Counted => true,
                HiddenClips::InLayers => n.is_layer(),
                HiddenClips::LeftOut => false,
            };
            return !counted && !n.visible && !super::IN_BLEND.get();
        }
        // The steps of a blend can show its hidden members.
        let in_blend = super::IN_BLEND.get();
        let left_out = self.layers.map_or(!n.visible, |layers| layers.leave_out(n)) && (n.is_layer() || !in_blend);
        left_out || n.opacity <= 0.0 && !in_blend || n.is_template()
    }

    /// The copies in `n`, made again for each copy that the effects of `n` make of it.
    fn within(&mut self, n: &Node, own: bool) -> usize {
        if self.leaves_out(n) { self.noted(n, (0, 0)) } else { self.shown(n, own) }
    }

    /// Notes the copies `counted` in `n` and in its own mask while a blend is counted ([`Self::in_keys`]).
    /// Returns those in `n`.
    fn noted(&mut self, n: &Node, counted: (usize, usize)) -> usize {
        if let Some(in_keys) = &mut self.in_keys {
            in_keys.insert(std::ptr::from_ref(n), counted);
        }
        counted.0
    }

    /// [`Self::within`] for `n` that shows also when it is hidden, as the root of symbol art does. Nothing
    /// draws past [`MAX_DRAWN_DEPTH`].
    fn shown(&mut self, n: &Node, own: bool) -> usize {
        if self.level >= MAX_DRAWN_DEPTH {
            self.cut_short = true;
            return self.noted(n, (0, 0));
        }
        self.level += 1;
        self.deepest = self.deepest.max(self.level);
        let counted = self.shown_here(n, own);
        self.level -= 1;
        self.noted(n, counted)
    }

    /// The copies that the clipping path of `n` makes where it draws once.
    fn clip_copies(&self, n: &Node, own: bool) -> usize {
        let Some(clip) = n.clipping_path().filter(|clip| own && self.counts(clip)) else { return 0 };
        if self.counted == Counted::Repeats {
            return Outline::new(false).repeated(clip);
        }
        clip_copies(clip)
    }

    /// The copies in `n` for [`Self::shown`], and how many of them its own opacity mask holds.
    fn shown_here(&mut self, n: &Node, own: bool) -> (usize, usize) {
        let repeat = match &n.kind {
            NodeKind::Repeat(r) => Some(r),
            _ => None,
        };
        let members = if let Some(r) = repeat.filter(|_| self.written.is_some()) {
            let Some(members) = self.written_repeat_members(n, r, own) else { return (0, 0) };
            Some(members)
        } else {
            None
        };
        let copies = self.clip_copies(n, own);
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
                NodeKind::Blend { children, spec } => self.blend_members(children, spec, own),
                _ => self.sum(n.children().into_iter().flatten(), own),
            })
        });
        let mask = self.mask(n, own);
        let copies = copies.saturating_add(shows).saturating_add(members).saturating_add(mask);
        if copies == 0 {
            return (0, 0);
        }
        // A Repeat that places no instances counts its source once, as a crop of an object in it does.
        let repeated = repeat.filter(|_| self.written.is_none()).map_or(1, |r| r.instances(Some(self.d)).max(1));
        let times = repeated.saturating_mul(geometry_copies(&n.appearance.effects));
        (copies.saturating_mul(times), mask.saturating_mul(times))
    }

    /// The copies in the `keys` of a blend and in its steps.
    fn blend_members(&mut self, keys: &[Arc<Node>], spec: &BlendSpec, own: bool) -> usize {
        let outermost = self.in_keys.is_none();
        self.in_keys.get_or_insert_default();
        let sum = self.sum(keys, own);
        // No step has the opacity mask of a key, or of the members that it makes anew.
        let unmasked = |n: &Node| {
            let counted = self.in_keys.as_ref().and_then(|keys| keys.get(&std::ptr::from_ref(n)));
            counted.map_or(0, |(copies, mask)| copies.saturating_sub(*mask))
        };
        let group = |n: &Node| (self.clip_copies(n, own), geometry_copies(&n.appearance.effects));
        let copies = with_blend_steps(sum, keys, spec, &KeyCounts { counted: &unmasked, group: &group });
        if outermost {
            self.in_keys = None;
        }
        copies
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
        if self.sized || self.written.is_some() && depth > MAX_TILE_DEPTH {
            return;
        }
        let Some((&name, _)) = self.tiles.get_key_value(name).filter(|_| self.layers.is_none_or(|l| l.tiles)) else { return };
        // The tile would draw one level below the object that it paints.
        if self.level >= MAX_DRAWN_DEPTH {
            self.cut_short = true;
            return;
        }
        if self.patterns.insert((name, own, self.layers)) {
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
        if own && self.counted == Counted::Files && self.level < MAX_DRAWN_DEPTH {
            self.file_symbols.insert(name);
        }
        let key = (name, own);
        if let Some(copies) = self.reuse(self.symbols.get(&key).and_then(|counts| counts.at(self.level))) {
            return copies;
        }
        self.symbols.entry(key).or_default().counting = true;
        let count = self.count(|this| this.shown(art, own));
        self.symbols.entry(key).or_default().keep(self.level, count);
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
        (nested.sized, nested.hidden) = (self.sized, self.hidden);
        nested.layers = self.layers;
        nested.tile_depth = self.tile_depth;
        let sum = nested.shown(read.shown_art(), true);
        let copies = nested.with_tiles(sum, Some(&read.doc));
        self.cut_short |= nested.cut_short;
        self.deepest = self.deepest.max(nested.deepest);
        copies
    }
}

/// How the steps between two keys of a blend count ([`with_blend_steps`]).
struct KeyCounts<'a> {
    /// What a step that copies an object of a key draws of it.
    counted: &'a dyn Fn(&Node) -> usize,
    /// What a group counts besides its members, and how often its effects draw it all.
    group: &'a dyn Fn(&Node) -> (usize, usize),
}

impl KeyCounts<'_> {
    /// The most that a step between `a` and `b` draws, two keys or two members of them that pair. A step is
    /// made anew from its pairs of members, of which several can share a member, or copies the nearer key.
    fn in_step(&self, a: &Node, b: &Node) -> usize {
        let most = (self.counted)(a).max((self.counted)(b));
        if most == 0 {
            return 0;
        }
        let Some(pairs) = vectorcraft_doc::blend::member_pairs_of(a, b) else { return most };
        // A member without a partner grows out of a point, as a copy of itself.
        let pairs = pairs.into_iter().filter_map(|(x, y)| x.or(y).zip(y.or(x)));
        let members = pairs.fold(0, |sum: usize, (x, y)| sum.saturating_add(self.in_step(x, y)));
        // A path can stand in for a group of one, and is that member then.
        let groups = [a, b].into_iter().filter(|n| matches!(n.kind, NodeKind::Group { .. })).map(|n| (self.group)(n));
        let (own, times) = groups.fold((0, 1), |most, group| (most.0.max(group.0), most.1.max(group.1)));
        own.saturating_add(members).saturating_mul(times)
    }
}

/// `sum`, what the `keys` of a blend count together, with what its steps draw.
fn with_blend_steps(sum: usize, keys: &[Arc<Node>], spec: &BlendSpec, counts: &KeyCounts) -> usize {
    // Counting the steps measures the keys.
    if sum == 0 {
        return 0;
    }
    let steps = vectorcraft_doc::blend::blend_steps(keys, spec);
    let between = keys.windows(2).zip(steps).filter(|(_, steps)| *steps > 0);
    between.fold(sum, |sum, (beside, steps)| sum.saturating_add(steps.saturating_mul(counts.in_step(&beside[0], &beside[1]))))
}

/// Counts the objects that the outline of a clipping path is made of. The Repeats in it are laid out without
/// a document, as [`crate::clip_outline`] lays them out.
struct Outline {
    /// Whether the copies that effects make count.
    effects: bool,
    /// Whether the outline uses a counted effect that copies or a Repeat with more than one instance.
    copying: bool,
    /// The counts of the objects in the keys of a blend, as in [`ClipCopies::in_keys`].
    in_keys: Option<HashMap<*const Node, usize>>,
}

impl Outline {
    fn new(effects: bool) -> Self {
        Self { effects, copying: false, in_keys: None }
    }

    /// How often `effects` draw an object, when they count.
    fn made(&self, effects: &[Effect]) -> usize {
        if self.effects { geometry_copies(effects) } else { 1 }
    }

    /// How many objects `n` itself is, with the copies that its fills and strokes make.
    fn rows(&self, n: &Node) -> usize {
        n.appearance.items.iter().map(|item| self.made(item_effects(item)) - 1).fold(1, usize::saturating_add)
    }

    /// Notes `count` for `n` while a blend is counted, and returns it.
    fn noted(&mut self, n: &Node, count: usize) -> usize {
        if let Some(in_keys) = &mut self.in_keys {
            in_keys.insert(std::ptr::from_ref(n), count);
        }
        count
    }

    /// Counts objects in `n`, including copies from Repeats, the steps of blends and copies from effects on
    /// objects, fills and strokes. A Repeat counts itself for each instance, each source where a placement
    /// draws it, and the boundary that clips it once, all again for each copy that the distortion of the
    /// boundary makes.
    fn objects(&mut self, n: &Node) -> usize {
        let (rows, own) = (self.rows(n), self.made(&n.appearance.effects));
        self.copying |= rows > 1 || own > 1;
        let drawn = match &n.kind {
            NodeKind::Repeat(r) => {
                self.copying |= repeats(n) && r.instances(None) > 1;
                self.repeat_objects(r, rows)
            }
            NodeKind::Blend { children, spec } => self.blend(children, spec, false).saturating_add(rows),
            _ => outline_members(n, self.in_keys.is_some()).fold(rows, |sum, c| sum.saturating_add(self.objects(c))),
        };
        self.noted(n, drawn.saturating_mul(own))
    }

    /// [`Self::objects`] for Repeat `r`, which counts as `rows` objects itself, without the copies that its own
    /// effects make.
    fn repeat_objects(&mut self, r: &RepeatSpec, rows: usize) -> usize {
        let instances = r.instances(None);
        if instances == 0 {
            return 0;
        }
        let sources = if let Some(placed) = r.selected_source_counts(None) {
            placed.into_iter().fold(0, |sum: usize, (source, count)| sum.saturating_add(self.objects(source).saturating_mul(count)))
        } else {
            let art = r.drawn_art(None);
            art.iter().fold(0, |sum: usize, source| sum.saturating_add(self.objects(source))).saturating_mul(instances)
        };
        // The boundary clips as one path without its own appearance.
        let boundary = usize::from(super::clipping_boundary(r).is_some());
        let distortion = self.made(boundary_distortion(r));
        self.copying |= distortion > 1;
        rows.saturating_mul(instances).saturating_add(sources).saturating_add(boundary).saturating_mul(distortion)
    }

    /// Counts the objects in the instances of the Repeats in `n` that have more than one. Those that effects
    /// make are left out: baking counts them.
    fn repeated(&mut self, n: &Node) -> usize {
        let instances = if let NodeKind::Repeat(r) = &n.kind
            && repeats(n)
        {
            r.instances(None)
        } else {
            1
        };
        let count = match (instances, &n.kind) {
            (0, _) => 0,
            (1, NodeKind::Blend { children, spec }) => self.blend(children, spec, true),
            (1, _) => outline_members(n, self.in_keys.is_some()).fold(0, |sum, c| sum.saturating_add(self.repeated(c))),
            _ => self.objects(n),
        };
        self.noted(n, count)
    }

    /// What the `keys` of a blend and its steps count, only the instances of Repeats when `repeated`.
    fn blend(&mut self, keys: &[Arc<Node>], spec: &BlendSpec, repeated: bool) -> usize {
        let outermost = self.in_keys.is_none();
        self.in_keys.get_or_insert_default();
        let sum = keys.iter().fold(0, |sum: usize, key| sum.saturating_add(if repeated { self.repeated(key) } else { self.objects(key) }));
        let counted = |n: &Node| self.in_keys.as_ref().and_then(|keys| keys.get(&std::ptr::from_ref(n))).copied().unwrap_or(0);
        let group = |n: &Node| if repeated { (0, 1) } else { (self.rows(n), self.made(&n.appearance.effects)) };
        let count = with_blend_steps(sum, keys, spec, &KeyCounts { counted: &counted, group: &group });
        if outermost {
            self.in_keys = None;
        }
        count
    }
}

/// The effects of the boundary that distort all the copies of Repeat `r` as one group.
fn boundary_distortion(r: &RepeatSpec) -> &[Effect] {
    match &r.kind {
        RepeatKind::Repeater(grid) if grid.distorted => grid.boundary_distortion.as_deref().map_or(&[], |distortion| &distortion.effects),
        _ => &[],
    }
}

/// Takes the effects that make copies out of `out`, or of a copy of `n` when it has some and `out` is `None`.
/// The members of `n` keep theirs.
fn drop_copying_effects(n: &Node, out: &mut Option<Node>) {
    let plain = |effects: &mut Vec<Effect>| effects.retain(|e| !geometry_makes_copies(from_ref(e)));
    // A Repeater keeps the distortion of its boundary apart from the boundary.
    if matches!(&n.kind, NodeKind::Repeat(r) if geometry_makes_copies(boundary_distortion(r)))
        && let NodeKind::Repeat(r) = &mut out.get_or_insert_with(|| n.clone()).kind
        && let RepeatKind::Repeater(grid) = &mut r.kind
        && let Some(distortion) = &mut grid.boundary_distortion
    {
        plain(&mut distortion.effects);
    }
    if makes_copies(n) {
        let appearance = &mut out.get_or_insert_with(|| n.clone()).appearance;
        plain(&mut appearance.effects);
        appearance.items.iter_mut().for_each(|item| plain(item.effects_mut()));
    }
}

/// The members of clipping path `n` that shape its outline. In a blend, whose steps can show them, the hidden
/// members of a group are among them.
fn outline_members(n: &Node, in_blend: bool) -> impl Iterator<Item = &Arc<Node>> {
    let all = vectorcraft_doc::live::is_live(n) || in_blend && matches!(n.kind, NodeKind::Group { clip: false, .. });
    let sources = n.children().filter(|_| all).into_iter().flatten();
    sources.chain(crate::clip_members(n).filter(move |_| !all).map(|(_, c)| c))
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
    /// Whether a clipping path loses them too when it paints or its holder paints its shape
    /// ([`clip_or_holder_paints`]).
    painted: bool,
}

impl Dropped {
    const EFFECTS: Self = Self { effects: true, repeats: false, painted: true };
    const ALL: Self = Self { effects: true, repeats: true, painted: true };
    const UNPAINTED: Self = Self { effects: true, repeats: true, painted: false };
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
        if clipping && self.dropped.effects {
            drop_copying_effects(n, &mut out);
        }
        let clip = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            let clips = Some(i) == clip && (self.dropped.painted || !clip_or_holder_paints(n, c));
            if let Some(c) = self.settled(c, clipping || clips)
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
