//! The clipping paths of objects that baking leaves as they are because what their effects make does not
//! fit in a limit.
//!
//! A writer draws such an object without its live effects, but it evaluates those of a clipping path to
//! find the region that the path clips to. That would make the copies that did not fit, outside the
//! limit and once for each clip group. So those clipping paths clip without the effects that make copies.
//!
//! Baking leaves the art of a placed file live, and measuring a document evaluates its clipping paths before
//! any limit has counted them. For these the copies are counted without making them.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::slice::from_ref;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::pattern::MAX_TILE_DEPTH;
use vectorcraft_doc::placed_document::MAX_DEPTH;
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendSpec, Document, Effect, MAX_SYMBOL_NODES, NineSliceMap, Node, NodeKind, PlacedDocument, RepeatKind, RepeatSpec,
    SymbolBoxes,
};

use super::{ClipLimit, item_effects, makes_copies};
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
    drop_from_clips(d, true, Dropped { effects: false, repeats: true, painted: PaintedClips::Dropped });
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
    Clips::new(masks, Dropped::EFFECTS).make(n, Part::Art, false)
}

/// Clipping path `clip` without the effects that make copies, in it and in its members, and with one
/// instance of each Repeat.
pub fn clip_without_copies(clip: &Node) -> Node {
    Clips::new(false, Dropped::ALL).make(clip, Part::Clip, false).unwrap_or_else(|| clip.clone())
}

/// What measuring art whose clipping path copies do not fit takes out of its clipping paths
/// ([`measured_layers_without_clip_copies`]): the copies, as [`clip_without_copies`] does. A path that is
/// painted keeps those that its effects make, which draw, and one instance of each of its Repeats when an
/// export keeps only that.
#[derive(Clone, Copy, Debug, Default)]
pub struct MeasuredClips {
    painted: PaintedClips,
}

impl MeasuredClips {
    fn dropped(self) -> Dropped {
        Dropped { effects: true, repeats: true, painted: self.painted }
    }

    /// Clipping path `clip` to measure. `painted`: whether the group or layer that it clips, or one around
    /// that, paints its shape. `None` when it stays as it is.
    pub fn clip(self, painted: bool, clip: &Node) -> Option<Node> {
        let part = self.dropped().part(painted || clip.visible && crate::clip_paints(clip));
        (part != Part::Art).then(|| Clips::new(false, self.dropped()).make(clip, part, painted)).flatten()
    }

    /// `n` with every clipping path in it as [`Self::clip`] gives it, those in its opacity masks too.
    /// `painted`: whether a group or layer around `n` paints its shape. `None` when none changes.
    pub fn art(self, painted: bool, n: &Node) -> Option<Node> {
        Clips::new(true, self.dropped()).make(n, Part::Art, painted)
    }

    /// `d` with `layers` in place of its own and every clipping path as [`Self::clip`] gives it, those of its
    /// symbols, patterns and placed files too.
    pub fn layers(self, d: &Document, layers: &[Arc<Node>]) -> Document {
        with_clips_dropped(d, layers, self.dropped())
    }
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
    Outline::new(true).objects(clip).copies()
}

/// Clipping path `clip` as it draws when its holder is open ([`open_copied_clips`]): with its copies, and as
/// the path of its region ([`clip_region`]) when it clips by overlap or is hidden. A group in it that clips
/// by overlap becomes such a path too. `None` when nothing paints it: `painted` tells whether the holder, or
/// a group or layer around it, paints its shape, and a hidden path paints nothing itself.
pub fn drawn_clip(painted: bool, clip: &Node) -> Option<Node> {
    if !painted && !(clip.visible && crate::clip_paints(clip)) {
        return None;
    }
    Some(if clip.visible { with_overlap_regions(clip) } else { clip_region(clip) })
}

/// Clipping path `clip` with each group that clips by overlap, `clip` itself or one in its groups, as the path
/// of its region ([`clip_region`]). The members beside such a group stay as they are.
fn with_overlap_regions(clip: &Node) -> Node {
    if !clip.holds_clip_overlap() {
        return clip.clone();
    }
    if clip.clips() || crate::reshape::is_overlap_group(clip) {
        return clip_region(clip);
    }
    let mut open = clip.clone();
    for member in open.children_mut().into_iter().flatten().filter(|c| c.visible && c.holds_clip_overlap()) {
        *member = Arc::new(with_overlap_regions(member));
    }
    open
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
///
/// Below an effect that turns, scales or bends art by its box, such as a Transform effect about a center,
/// showing all the members would move the art, so there a group keeps clipping: by the region of its path
/// while `room` holds the copies, and by the path itself when that is painted. What does not show takes
/// nothing from the room. `painted`: whether a group or layer around `n` paints its shape.
/// Returns whether any clips changed.
pub fn open_copied_clips(n: &mut Arc<Node>, painted: bool, room: &ClipRoom, opened: OpenedClip) -> bool {
    open_clips_in(n, Around { painted, shown: true, ..Around::default() }, room, opened)
}

/// The objects that the regions of clipping paths can still be made of. The first region is made whatever
/// it takes, so that a path alone is measured with its copies.
pub struct ClipRoom {
    room: usize,
    /// What the regions so far leave of `room`, `None` before the first.
    left: Cell<Option<usize>>,
    /// The regions so far, by the address of their path: art measured again takes no more room. The paths are
    /// held so that no other takes their address.
    regions: RefCell<HashMap<*const Node, KeptRegion>>,
}

/// A clipping path and its region, `None` when its copies did not fit ([`ClipRoom::region`]).
type KeptRegion = (Arc<Node>, Option<Node>);

impl ClipRoom {
    /// Room for `room` objects in all.
    pub fn new(room: usize) -> Self {
        Self { room, left: Cell::new(None), regions: RefCell::default() }
    }

    /// The region of clipping path `clip` ([`clip_region`]). `None` when its copies do not fit.
    pub fn region(&self, clip: &Arc<Node>) -> Option<Node> {
        let mut regions = self.regions.borrow_mut();
        regions.entry(Arc::as_ptr(clip)).or_insert_with(|| (clip.clone(), self.new_region(clip))).1.clone()
    }

    fn new_region(&self, clip: &Node) -> Option<Node> {
        let copies = clip_copies(clip);
        let left = self.left.get().map_or(Some(self.room.saturating_sub(copies)), |left| left.checked_sub(copies))?;
        self.left.set(Some(left));
        Some(clip_region(clip))
    }
}

/// Gives the replacement of a clipping path whose holder opens ([`open_copied_clips`]).
pub type OpenedClip<'a> = &'a dyn Fn(bool, &Arc<Node>) -> Node;

/// What the groups and layers around an object do with it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Around {
    /// Whether one of them paints its shape.
    painted: bool,
    /// Whether an effect of one of them places art by its box ([`places_by_box`]).
    boxed: bool,
    /// Whether the object shows, so that measuring looks into it.
    shown: bool,
    /// Whether it is in a key of a blend, whose steps can show it when it is hidden.
    blended: bool,
    /// Whether it is the art of a symbol or placed file as a whole, which shows when it is hidden.
    root: bool,
}

impl Around {
    /// What `n` and the groups and layers around it do.
    fn with(self, n: &Node) -> Self {
        Self {
            painted: self.painted || n.appearance.items.iter().any(crate::draws),
            boxed: self.boxed || places_by_box(n),
            shown: self.shown && (n.visible || self.blended || self.root),
            blended: self.blended || matches!(n.kind, NodeKind::Blend { .. }),
            root: false,
        }
    }

    /// What reaches the member of `n` at `index`. Of an object that clips, the paint takes the shape of the
    /// path alone, and its box is that of the path. A Shaper group does not draw its first member.
    fn member(self, n: &Node, index: usize) -> Self {
        let shown = self.shown && (index > 0 || n.extras().shaper.is_none());
        if !n.clips() || n.clipping_path_index() == Some(index) {
            Self { shown, ..self }
        } else {
            Self { painted: false, boxed: false, shown, ..self }
        }
    }
}

/// Does an effect of `n` or of its fills and strokes move or bend art by where its box is, so that art with
/// another box draws elsewhere?
fn places_by_box(n: &Node) -> bool {
    let items = n.appearance.items.iter().filter(|item| item.visible()).flat_map(|item| item.effects());
    n.appearance.effects.iter().chain(items).filter(|e| e.visible).any(|e| {
        if e.id != "distort.transform" {
            return crate::is_three_d(&e.id) || crate::is_geometry(&e.id) && !e.id.starts_with("path.");
        }
        let params = crate::merged_params(&e.id, &e.params);
        let on = |b: Rect| crate::distort::transform_map(b, &params, 0).0.as_coeffs();
        let (one, other) = (on(Rect::new(3.0, 5.0, 14.0, 22.0)), on(Rect::new(40.0, -7.0, 41.0, 60.0)));
        crate::util::flag(&params, "random", false) || one.iter().zip(other).any(|(a, b)| (a - b).abs() > 1e-9)
    })
}

/// [`open_copied_clips`] in `n`, with what the groups and layers `around` it do.
fn open_clips_in(n: &mut Arc<Node>, around: Around, room: &ClipRoom, opened: OpenedClip) -> bool {
    if !holds(n, &|n| n.clipping_path().is_some_and(|clip| clip_makes_copies(clip))) {
        return false;
    }
    let n = Arc::make_mut(n);
    let here = around.with(n);
    let members: Vec<Around> = (0..n.children().map_or(0, Vec::len)).map(|i| here.member(n, i)).collect();
    let mut any = clips_by_copies(n) && open_clip(n, here, room, opened);
    for (c, around) in n.children_mut().into_iter().flatten().zip(members) {
        any |= open_clips_in(c, around, room, opened);
    }
    any
}

/// Opens `n`, whose clipping path makes copies, as [`open_copied_clips`] tells. Returns whether it changed.
fn open_clip(n: &mut Node, here: Around, room: &ClipRoom, opened: OpenedClip) -> bool {
    let (Some(at), Some(clip)) = (n.clipping_path_index(), n.clipping_path()) else { return false };
    if here.boxed && (here.painted || clip.visible && crate::clip_paints(clip)) {
        return false;
    }
    let region = if here.boxed && here.shown { room.region(clip) } else { None };
    let clips = region.is_some();
    let mut member = region.unwrap_or_else(|| opened(here.painted, clip));
    member.set_clipping_path(clips && clip.is_clipping_path());
    if let Some(clip) = n.children_mut().and_then(|children| children.get_mut(at)) {
        *clip = Arc::new(member);
    }
    n.set_clips(clips);
    true
}

/// `d` with `layers` in place of its own, to measure its art in with [`open_copied_clips`] applied to the
/// layers, the symbols and the placed files. Type that shows a symbol inline keeps its layout.
pub fn layers_with_open_clips(d: &Document, layers: &[Arc<Node>], room: &ClipRoom, opened: OpenedClip) -> Document {
    let mut out = d.clone();
    out.layers = layers.to_vec();
    let mut out = out.with_placed_art().into_owned();
    let around = ArtAround::of(&out);
    for layer in &mut out.layers {
        let around = Around { shown: !layer.is_template(), ..Around::default() };
        open_clips_in(layer, around, room, opened);
    }
    let before = out.clone();
    let mut symbols = false;
    for symbol in &mut out.symbols {
        let around = around.symbols.get(&symbol.name).copied().unwrap_or_default();
        symbols |= open_clips_in(&mut symbol.art, around, room, opened);
    }
    if symbols {
        out.keep_inline_sizes_of(&before);
    }
    for (key, mut art) in out.placed_art() {
        if open_clips_in(&mut art, around.files.get(&key).copied().unwrap_or_default(), room, opened) {
            out.set_placed_art(&key, art);
        }
    }
    out
}

/// What the groups and layers around the symbols and placed files of a document do with their art, joined
/// for all the places that show it.
#[derive(Default)]
struct ArtAround {
    symbols: HashMap<String, Around>,
    files: HashMap<String, Around>,
}

/// The art of the symbols and placed files of a document, by name and key.
struct SharedArt<'a> {
    symbols: HashMap<&'a str, &'a Arc<Node>>,
    files: HashMap<String, Arc<Node>>,
}

impl ArtAround {
    fn of(d: &Document) -> Self {
        let symbols = d.symbols.iter().rev().map(|s| (s.name.as_str(), &s.art)).collect();
        let art = SharedArt { symbols, files: d.placed_art().into_iter().collect() };
        let mut found = Self::default();
        let layers = d.layers.iter().map(|layer| (&**layer, Around { shown: !layer.is_template(), ..Around::default() }));
        let shared = d.symbols.iter().map(|symbol| &symbol.art).chain(art.files.values());
        // Symbols can show one another in a chain of any length, so what they show waits here.
        let mut left: Vec<(&Node, Around)> = shared.map(|n| (&**n, Around::default())).chain(layers).collect();
        while let Some((n, around)) = left.pop() {
            found.note(&art, n, around, &mut left);
        }
        found
    }

    /// Notes the shared `art` that `n` shows, and adds it to what is `left` to note when that changes what is
    /// around it. A group paints the shapes of a placed file in it, but not those of a symbol instance.
    fn note<'a>(&mut self, art: &'a SharedArt<'_>, n: &Node, around: Around, left: &mut Vec<(&'a Node, Around)>) {
        let here = around.with(n);
        let in_file = Around { blended: false, ..here };
        let in_symbol = Around { painted: false, ..in_file };
        match &n.kind {
            NodeKind::PlacedDocument(p) => {
                if let Some(joined) = join(&mut self.files, &p.key, in_file)
                    && let Some(file) = art.files.get(&p.key)
                {
                    left.push((&**file, joined));
                }
            }
            NodeKind::SymbolInstance { symbol, .. } => self.note_symbol(art, symbol, in_symbol, left),
            NodeKind::Text(t) => {
                t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|inline| self.note_symbol(art, &inline.symbol, in_symbol, left));
            }
            _ => {}
        }
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            self.note(art, c, here.member(n, i), left);
        }
    }

    /// [`Self::note`] for the symbol `name`.
    fn note_symbol<'a>(&mut self, art: &'a SharedArt<'_>, name: &str, around: Around, left: &mut Vec<(&'a Node, Around)>) {
        if let Some(joined) = join(&mut self.symbols, name, around)
            && let Some(symbol) = art.symbols.get(name)
        {
            left.push((&***symbol, joined));
        }
    }
}

/// Joins `around` to what is known of the art `name`. `None` when that adds nothing.
fn join(known: &mut HashMap<String, Around>, name: &str, around: Around) -> Option<Around> {
    let before = known.get(name).copied().unwrap_or_default();
    let joined = Around {
        painted: before.painted || around.painted,
        boxed: before.boxed || around.boxed,
        shown: before.shown || around.shown,
        blended: false,
        root: true,
    };
    (joined != before).then(|| {
        known.insert(name.to_owned(), joined);
        joined
    })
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

/// `d` with `layers` in place of its own as [`MeasuredClips::layers`] gives it, and those clips, when the
/// copies that its clipping paths make with `layers` do not fit in the limit on generated objects. `None`
/// when they fit. `hidden` tells which hidden objects count. Top-level template layers do not count.
pub fn measured_layers_without_clip_copies(d: &Document, layers: &[Arc<Node>], hidden: HiddenClips) -> Option<(Document, MeasuredClips)> {
    let counted: Vec<Arc<Node>> = layers.iter().filter(|layer| !layer.is_template()).cloned().collect();
    let past = |of| ClipCopies::measured(d, &counted, of, hidden, false) > super::made::limit();
    past(Counted::All).then(|| {
        // The Repeats have a limit of their own, past which an export keeps one instance of each.
        let painted = if past(Counted::Repeats) { PaintedClips::OneInstance } else { PaintedClips::Kept };
        let clips = MeasuredClips { painted };
        (clips.layers(d, layers), clips)
    })
}

/// Checks whether the clipping path copies in `d` with `layers` exceed the generated object limit.
pub fn clip_copies_pass_limit(d: &Document, layers: &[Arc<Node>]) -> bool {
    ClipCopies::measured(d, layers, Counted::All, HiddenClips::Counted, false) > super::made::limit()
}

/// [`clip_copies_pass_limit`] of what measuring the size of a file of `layers` looks into: no hidden objects,
/// except where a blend can show them, no top-level template layers and no pattern tiles.
pub fn sized_clip_copies_pass_limit(d: &Document, layers: &[Arc<Node>]) -> bool {
    ClipCopies::measured(d, layers, Counted::All, HiddenClips::LeftOut, true) > super::made::limit()
}

/// `d` with `layers` in place of its own and without `dropped` in every clipping path, those of its symbols,
/// patterns and placed files too.
fn with_clips_dropped(d: &Document, layers: &[Arc<Node>], dropped: Dropped) -> Document {
    let mut out = d.clone();
    out.layers = layers.to_vec();
    let mut out = out.with_placed_art().into_owned();
    let painted: HashSet<String> = if dropped.painted == PaintedClips::Dropped {
        HashSet::new()
    } else {
        ArtAround::of(&out).files.into_iter().filter(|(_, around)| around.painted).map(|(key, _)| key).collect()
    };
    drop_from_clips(&mut out, true, dropped);
    Clips::new(true, dropped).settle_files(&mut out, &painted);
    out
}

/// Counts copies in placed files' clipping paths and returns their resources if they exceed the limit.
/// `masks`: whether an export that places no symbols writes opacity masks.
/// `enter_layer` is called for each top-level layer before it is looked into.
pub(super) fn file_clip_limit(d: &Document, masks: bool, enter_layer: &dyn Fn(&Node)) -> (ClipLimit, Option<FileClipResources>) {
    let mut tiles = FileTiles::default();
    let mut copies = ClipCopies::new(d, &mut tiles, Some(masks), 0, 0);
    copies.counted = Counted::Files;
    let limit = ClipLimit::from_count(copies.written(enter_layer));
    let resources = limit.passed.then(|| FileClipResources {
        symbols: copies.file_symbols.into_iter().map(str::to_owned).collect(),
        patterns: copies.patterns.into_iter().filter(|(_, own, _)| *own).map(|(name, ..)| name.to_owned()).collect(),
    });
    (limit, resources)
}

/// Counts Repeat instances in local clipping paths each time the export draws them.
/// `masks` and `enter_layer` are as in [`file_clip_limit`].
pub(super) fn repeat_clip_limit(d: &Document, masks: bool, enter_layer: &dyn Fn(&Node)) -> ClipLimit {
    // Counting lays out the Repeats around the clip groups, which most documents can do without.
    if !d.any_node(|n| n.clipping_path().is_some_and(|clip| holds(clip, &repeats))) {
        return ClipLimit::default();
    }
    let mut tiles = FileTiles::default();
    let mut copies = ClipCopies::new(d, &mut tiles, Some(masks), 0, 0);
    copies.counted = Counted::Repeats;
    ClipLimit::from_count(copies.written(enter_layer))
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
    clips.settle_files(d, &HashSet::new());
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

/// The art of a symbol as an instance draws it, as far as that changes how many copies it holds.
#[derive(PartialEq, Eq, Hash)]
struct ShownArt<'a> {
    name: &'a str,
    /// Whether clipping paths outside placed files count in it.
    own: bool,
    /// The objects that the overrides of the instance show or hide
    /// ([`vectorcraft_doc::symbol_overrides::opacity_switches`]).
    switched: Vec<(Vec<u32>, bool)>,
    /// How 9-slice guides place it.
    sliced: Option<Sliced>,
}

/// What decides how often 9-slice guides draw the objects of a symbol's art, besides the guides.
#[derive(PartialEq, Eq, Hash)]
struct Sliced {
    /// The bits of the scale and turn of the instance, which shrink cells to nothing, those of a symbol in the
    /// art too.
    turned: [u64; 4],
    /// The overrides of the instance and the color that a Repeater gives it: an object with a gradient or
    /// pattern is drawn once in each cell.
    looks: String,
}

/// Counts the copies that the clipping paths of a document make each time all of it is drawn.
struct ClipCopies<'a, 'tiles> {
    d: &'a Document,
    /// The boxes of the symbols of `d`, once an instance that 9-slice guides can place is counted.
    boxes: Option<Rc<SymbolBoxes<'a>>>,
    counted: Counted,
    file_tiles: &'tiles mut FileTiles,
    /// The art of each symbol, by name: that of the first symbol of the name.
    art: HashMap<&'a str, &'a Arc<Node>>,
    /// The tile art of each pattern, by name: that of the first pattern of the name.
    tiles: HashMap<&'a str, &'a [Arc<Node>]>,
    /// The copies in the art of each symbol, opacity mask and placed file looked into, by how it is shown, its
    /// address or key and whether clipping paths outside placed files count there. The masks are held so that
    /// no other takes their address.
    symbols: HashMap<ShownArt<'a>, DrawnCounts>,
    /// The symbols being counted. One that shows itself counts as nothing there.
    counting: HashSet<(&'a str, bool)>,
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
    /// The hidden objects that count where [`Self::layers`] does not tell.
    hidden: HiddenClips,
    layers: Option<super::WrittenLayers>,
    /// How many files `d` is placed in.
    files_around: usize,
    /// How deep the art looked into draws, the art around `d` included.
    level: usize,
    /// The deepest level that the art being counted draws at, and whether the depth limit left some of it out.
    deepest: usize,
    cut_short: bool,
    /// In a blend, what each object counted so far draws, by its address, its level and whether its hidden
    /// members count ([`super::IN_BLEND`]). The keys outlive the count, so none of their objects shares its
    /// address.
    in_keys: Option<HashMap<(*const Node, usize, bool), Drawn>>,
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
            boxes: None,
            counted: Counted::All,
            file_tiles,
            art: d.symbols.iter().rev().map(|s| (s.name.as_str(), &s.art)).collect(),
            tiles: d.patterns.iter().rev().map(|p| (p.name.as_str(), &p.art[..])).collect(),
            symbols: HashMap::new(),
            counting: HashSet::new(),
            file_symbols: HashSet::new(),
            masks: HashMap::new(),
            files: HashMap::new(),
            patterns: HashSet::new(),
            pending_tiles: VecDeque::new(),
            tile_depth: 0,
            written,
            sized: false,
            hidden: if written.is_some() { HiddenClips::LeftOut } else { HiddenClips::Counted },
            layers: None,
            files_around,
            level,
            deepest: level,
            cut_short: false,
            in_keys: None,
        }
    }

    /// The copies `counted` in `d` with `layers` as its layers, without its pattern tiles and the top-level
    /// template layers when `sized`. The Repeats count as an export writes them, which keeps their instances or
    /// not by that count.
    fn measured(d: &'a Document, layers: &[Arc<Node>], counted: Counted, hidden: HiddenClips, sized: bool) -> usize {
        let mut tiles = FileTiles::default();
        let written = (counted == Counted::Repeats).then_some(true);
        let mut copies = ClipCopies::new(d, &mut tiles, written, 0, 0);
        (copies.counted, copies.sized, copies.hidden) = (counted, sized, hidden);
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

    /// Counts what `draw` draws at this level, with how deep it draws, through cached art too. That art is
    /// no part of the keys of a blend around it.
    fn count(&mut self, draw: impl FnOnce(&mut Self) -> usize) -> DrawnCount {
        let deepest = std::mem::replace(&mut self.deepest, self.level);
        let cut_short = std::mem::take(&mut self.cut_short);
        let in_keys = self.in_keys.take();
        let copies = super::with_blend(false, || draw(self));
        self.in_keys = in_keys;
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
        let counted = match self.hidden {
            HiddenClips::Counted => true,
            HiddenClips::InLayers => n.is_layer(),
            HiddenClips::LeftOut => false,
        };
        // The steps of a blend can show its hidden members.
        let in_blend = super::IN_BLEND.get();
        if self.written.is_none() {
            return !counted && !n.visible && !in_blend;
        }
        let left_out = self.layers.map_or(!n.visible && !counted, |layers| layers.leave_out(n)) && (n.is_layer() || !in_blend);
        left_out || n.opacity <= 0.0 && !in_blend || n.is_template()
    }

    /// The copies in `n`, made again for each copy that the effects of `n` make of it.
    fn within(&mut self, n: &Node, own: bool) -> usize {
        // A blend in the key of another is counted again for the steps that copy it.
        if let Some(drawn) = self.known(n, 0, super::IN_BLEND.get()) {
            return drawn.total().count;
        }
        if self.leaves_out(n) { self.noted(n, Drawn::NONE) } else { self.shown(n, own) }
    }

    /// Notes what `n` draws while a blend is counted ([`Self::in_keys`]). Returns the copies in it.
    fn noted(&mut self, n: &Node, drawn: Drawn) -> usize {
        if let Some(in_keys) = &mut self.in_keys {
            in_keys.insert((std::ptr::from_ref(n), self.level, super::IN_BLEND.get()), drawn);
        }
        drawn.total().count
    }

    /// What is noted of `n`, an object in a key `depth` levels below this one.
    fn known(&self, n: &Node, depth: usize, in_blend: bool) -> Option<Drawn> {
        self.in_keys.as_ref()?.get(&(std::ptr::from_ref(n), self.level + depth, in_blend)).copied()
    }

    /// [`Self::within`] for `n` that shows also when it is hidden, as the root of symbol art does. Nothing
    /// draws past [`MAX_DRAWN_DEPTH`].
    fn shown(&mut self, n: &Node, own: bool) -> usize {
        if self.level >= MAX_DRAWN_DEPTH {
            self.cut_short = true;
            return self.noted(n, Drawn::NONE);
        }
        self.level += 1;
        self.deepest = self.deepest.max(self.level);
        let drawn = self.shown_here(n, own);
        self.level -= 1;
        self.noted(n, drawn)
    }

    /// The copies that the clipping path of `n` makes where it draws once.
    fn clip_copies(&self, n: &Node, own: bool) -> usize {
        let Some(clip) = n.clipping_path().filter(|clip| own && self.counts(clip)) else { return 0 };
        if self.counted == Counted::Repeats {
            return Outline::new(false).repeated(clip).count;
        }
        clip_copies(clip)
    }

    /// What `n` draws for [`Self::shown`].
    fn shown_here(&mut self, n: &Node, own: bool) -> Drawn {
        let repeat = match &n.kind {
            NodeKind::Repeat(r) => Some(r),
            _ => None,
        };
        let members = if let Some(r) = repeat.filter(|_| self.written.is_some()) {
            let Some(members) = self.written_repeat_members(n, r, own) else { return Drawn::NONE };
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
            NodeKind::SymbolInstance { symbol, .. } => self.symbol(symbol, Some(n), own),
            NodeKind::PlacedDocument(p) => self.file(p),
            NodeKind::Text(t) => {
                let inline = t.runs.iter().filter_map(|r| r.inline.as_ref());
                inline.fold(0, |sum: usize, art| sum.saturating_add(self.symbol(&art.symbol, None, own)))
            }
            _ => 0,
        };
        let members = members.unwrap_or_else(|| {
            super::for_members(n, || match &n.kind {
                NodeKind::Blend { children, spec } => self.blend_members(children, spec, own),
                // The original shapes that a Shaper group keeps in its first member are not drawn.
                _ => self.sum(n.children().into_iter().flatten().skip(usize::from(n.extras().shaper.is_some())), own),
            })
        });
        let mask = self.mask(n, own);
        let members = shows.saturating_add(members);
        if (copies, members, mask) == (0, 0, 0) {
            return Drawn::NONE;
        }
        // A Repeat that places no instances counts its source once, as a crop of an object in it does.
        let each = repeat.filter(|_| self.written.is_none()).map_or(1, |r| r.instances(Some(self.d)).max(1));
        let members = Objects { count: members.saturating_mul(each), copying: false };
        Drawn { own: copies, each, members, mask: mask.saturating_mul(each), times: geometry_copies(&n.appearance.effects) }
    }

    /// The copies in the `keys` of a blend and in its steps.
    fn blend_members(&mut self, keys: &[Arc<Node>], spec: &BlendSpec, own: bool) -> usize {
        let outermost = self.in_keys.is_none();
        self.in_keys.get_or_insert_default();
        let sum = Objects { count: self.sum(keys, own), copying: false };
        let copies = with_blend_steps(sum, keys, spec, &mut KeyCopies { copies: self, own });
        if outermost {
            self.in_keys = None;
        }
        copies.count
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

    /// The copies in the art of symbol `name` as `instance` shows it, or as type shows it inline. Symbols in one
    /// another have a frame of this function each, so the functions that it calls hold the objects.
    fn symbol(&mut self, name: &str, instance: Option<&Node>, own: bool) -> usize {
        let Some((&name, &art)) = self.art.get_key_value(name) else { return 0 };
        if own && self.counted == Counted::Files && self.level < MAX_DRAWN_DEPTH {
            self.file_symbols.insert(name);
        }
        if self.counting.contains(&(name, own)) {
            return 0;
        }
        // Only an export leaves out what is at 0% opacity.
        let (art, switched) = switched_art(art, instance.filter(|_| self.written.is_some()));
        let copies = self.symbol_art(ShownArt { name, own, switched: switched.clone(), sliced: None }, &|| Some(art.clone()));
        let Some(n) = instance.filter(|_| copies > 0) else { return copies };
        // The guides draw some objects once in each cell that they reach.
        let Some((map, boxes, sliced)) = self.slices(name, n) else { return copies };
        self.symbol_art(ShownArt { name, own, switched, sliced: Some(sliced) }, &|| sliced_art(&art, n, &map, &boxes))
    }

    /// How the 9-slice guides of symbol `name` place its art for instance `n`, with what tells this from another
    /// instance. `None` without guides that place it.
    #[inline(never)]
    fn slices(&mut self, name: &str, n: &Node) -> Option<(Box<NineSliceMap>, Rc<SymbolBoxes<'a>>, Sliced)> {
        let NodeKind::SymbolInstance { xf, .. } = &n.kind else { return None };
        let boxes = self.boxes.get_or_insert_with(|| Rc::new(self.d.symbol_boxes().quick())).clone();
        let map = boxes.slice_map(name, *xf)?;
        let [a, b, c, d, ..] = xf.as_coeffs();
        let looks = format!("{:?} {:?}", n.extras().symbol_overrides, n.extras().repeater_color);
        Some((Box::new(map), boxes, Sliced { turned: [a, b, c, d].map(f64::to_bits), looks }))
    }

    /// The copies in the art `shown` of a symbol, which `make` gives when it is not counted yet. Art that
    /// has too many objects to be placed counts as nothing.
    #[inline(never)]
    fn symbol_art(&mut self, shown: ShownArt<'a>, make: &dyn Fn() -> Option<Arc<Node>>) -> usize {
        if let Some(copies) = self.reuse(self.symbols.get(&shown).and_then(|counts| counts.at(self.level))) {
            return copies;
        }
        let Some(art) = make() else { return 0 };
        let own = shown.own;
        self.counting.insert((shown.name, own));
        let count = self.count(|this| this.shown(&art, own));
        self.counting.remove(&(shown.name, own));
        self.symbols.entry(shown).or_default().keep(self.level, count);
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

/// The art of a symbol with the objects that the overrides of `instance` show or hide, and which they are
/// ([`ShownArt::switched`]).
#[inline(never)]
fn switched_art(art: &Arc<Node>, instance: Option<&Node>) -> (Arc<Node>, Vec<(Vec<u32>, bool)>) {
    use vectorcraft_doc::symbol_overrides::{SymbolOverride, apply, opacity_switches};

    let switched = instance.map(|n| opacity_switches(art, &n.extras().symbol_overrides)).unwrap_or_default();
    let mut art = Arc::clone(art);
    if !switched.is_empty() {
        let set = |(path, shown): &(Vec<u32>, bool)| SymbolOverride {
            path: path.clone(),
            opacity: Some(if *shown { 1.0 } else { 0.0 }),
            ..SymbolOverride::default()
        };
        apply(Arc::make_mut(&mut art), &switched.iter().map(set).collect::<Vec<_>>());
    }
    (art, switched)
}

/// The art of a symbol as the 9-slice guides in `map` place it for instance `n`. `None` when that is too many
/// objects.
#[inline(never)]
fn sliced_art(art: &Node, n: &Node, map: &NineSliceMap, boxes: &SymbolBoxes) -> Option<Arc<Node>> {
    let art = vectorcraft_doc::symbol_overrides::instance_art(art, n);
    (map.most_placed_with(&art, boxes) <= MAX_SYMBOL_NODES).then(|| Arc::new(map.place_with(&art, boxes)))
}

/// Counted objects, and whether any of them is a copy.
#[derive(Clone, Copy, Default)]
struct Objects {
    count: usize,
    copying: bool,
}

impl Objects {
    const NONE: Self = Self { count: 0, copying: false };

    fn plus(self, other: Self) -> Self {
        Self { count: self.count.saturating_add(other.count), copying: self.copying || other.copying }
    }

    fn times(self, times: usize) -> Self {
        Self { count: self.count.saturating_mul(times), ..self }
    }

    /// The count when copies are made at all.
    fn copies(self) -> usize {
        if self.copying { self.count } else { 0 }
    }
}

/// What an object draws, in the parts that a step of a blend can take from different keys.
#[derive(Clone, Copy)]
struct Drawn {
    /// What the object itself counts: the copies of its clipping path, or itself with those of its fills and
    /// strokes.
    own: usize,
    /// How often that is drawn: once in each instance of a Repeat.
    each: usize,
    /// What it holds or shows counts, in all the instances of a Repeat.
    members: Objects,
    /// What its own opacity mask counts, in the same way.
    mask: usize,
    /// How often its effects draw it all.
    times: usize,
}

impl Drawn {
    const NONE: Self = Self { own: 0, each: 1, members: Objects::NONE, mask: 0, times: 1 };

    fn total(self) -> Objects {
        let own = Objects { count: self.own.saturating_mul(self.each).saturating_add(self.mask), copying: self.own > 1 || self.times > 1 };
        own.plus(self.members).times(self.times)
    }
}

/// Counts what the objects of blend keys draw ([`with_blend_steps`]).
trait StepCounts {
    /// What `n`, an object `depth` levels into a key, counts in the key, its own mask aside and its hidden
    /// members included.
    fn in_key(&self, n: &Node, depth: usize) -> usize;

    /// What a copy of `n` draws.
    fn copied(&mut self, n: &Node, depth: usize) -> Drawn;

    /// What an object with appearance `look` counts besides its members, and how often its effects draw it.
    fn look(&self, look: &Appearance) -> (usize, usize);

    /// The copies that the clipping path of a step makes, the step between the clipping paths of `pair` from
    /// `sides`. `None` when that path is all that counts of a clip group.
    fn clip(&mut self, pair: [&Node; 2], sides: [usize; 2]) -> Option<usize>;
}

/// What a step between `keys` draws, two keys or two members of them that pair, `depth` levels into the keys.
/// `sides` tells which key is nearer in shape and which in color. A step is made anew from its pairs of
/// members, of which several can share a member, or copies the key nearer in shape, whose hidden members stay
/// hidden. Its effects are those of the key nearer in color ([`step_look`]), or of a copied key: where these
/// are two keys, it counts as with the effects that make more. No step has the opacity mask of a key, or of the
/// members that it makes anew.
fn in_step(counts: &mut dyn StepCounts, keys: [&Node; 2], sides: [usize; 2], depth: usize) -> Objects {
    if keys.iter().all(|n| counts.in_key(n, depth) == 0) {
        return Objects::NONE;
    }
    let Some(pairs) = vectorcraft_doc::blend::member_pairs_of(keys[0], keys[1]) else {
        let near = counts.copied(keys[sides[0]], depth);
        let look = counts.look(&step_look(keys.map(|n| &*n.appearance), sides[1]));
        return Drawn { own: near.own.max(look.0), times: near.times.max(look.1), mask: 0, ..near }.total();
    };
    // A member without a partner grows out of a point, as a copy of itself.
    let mut pairs: Vec<[&Node; 2]> = pairs.into_iter().filter_map(|(x, y)| Some([x.or(y)?, y.or(x)?])).collect();
    // Clip groups pair their clipping paths first.
    let clip = pairs.first().filter(|_| keys.iter().all(|n| n.clips())).map(|clip| counts.clip(*clip, sides));
    if clip == Some(None) {
        pairs.truncate(1);
    }
    let members = pairs.into_iter().fold(Objects::NONE, |sum, pair| sum.plus(in_step(counts, pair, sides, depth + 1)));
    // A path can stand in for a group of one, and is that member then.
    let bare = Appearance::default();
    let looks = keys.map(|n| if matches!(n.kind, NodeKind::Group { .. }) { &*n.appearance } else { &bare });
    let looks = [counts.look(looks[sides[0]]), counts.look(&step_look(looks, sides[1]))];
    let own = looks[0].0.max(looks[1].0).saturating_add(clip.flatten().unwrap_or(0));
    Drawn { own, members, times: looks[0].1.max(looks[1].1), ..Drawn::NONE }.total()
}

/// The appearance of the key nearer in color, `looks[near]`, with the fills and strokes that a step takes from
/// the other key whole, their effects included: those that paint where the nearer key has none. The strokes of
/// the first key do not grow into the steps. Rows pair in stacks alike, and only the top ones in others.
fn step_look(looks: [&Appearance; 2], near: usize) -> Cow<'_, Appearance> {
    let (here, other) = (looks[near], looks[1 - near]);
    let taken = |y: &AppearanceItem| matches!(y.paint(), Paint::Solid { .. } | Paint::Gradient(_)) && (y.is_fill() || near == 0);
    let mut out = Cow::Borrowed(here);
    let alike = here.items.len() == other.items.len() && here.items.iter().zip(&other.items).all(|(x, y)| x.is_fill() == y.is_fill());
    if alike {
        for (i, (x, y)) in here.items.iter().zip(&other.items).enumerate() {
            if x.paint().is_none() && taken(y) {
                out.to_mut().items[i] = y.clone();
            }
        }
        return out;
    }
    for fill in [true, false] {
        let top = |look: &Appearance| look.items.iter().rposition(|item| item.is_fill() == fill);
        let Some(y) = top(other).map(|i| &other.items[i]).filter(|y| taken(y)) else { continue };
        match top(here) {
            Some(i) if here.items[i].paint().is_none() => out.to_mut().items[i] = y.clone(),
            Some(_) => {}
            None => out.to_mut().items.push(y.clone()),
        }
    }
    out
}

/// `sum`, what the `keys` of a blend count together, with what its steps draw.
fn with_blend_steps(sum: Objects, keys: &[Arc<Node>], spec: &BlendSpec, counts: &mut dyn StepCounts) -> Objects {
    // Counting the steps measures the keys.
    if sum.count == 0 {
        return Objects::NONE;
    }
    let mut all = sum;
    for (beside, steps) in keys.windows(2).zip(vectorcraft_doc::blend::blend_steps_by_side(keys, spec)) {
        for sides in [[0, 0], [0, 1], [1, 0], [1, 1]] {
            let steps = steps[sides[0]][sides[1]];
            if steps > 0 {
                all = all.plus(in_step(counts, [&beside[0], &beside[1]], sides, 0).times(steps));
            }
        }
    }
    all
}

/// Counts the clipping path copies in the keys of a blend, `own` as in [`ShownArt::own`].
struct KeyCopies<'c, 'a, 'tiles> {
    copies: &'c mut ClipCopies<'a, 'tiles>,
    own: bool,
}

impl StepCounts for KeyCopies<'_, '_, '_> {
    fn in_key(&self, n: &Node, depth: usize) -> usize {
        self.copies.known(n, depth, true).map_or(0, |drawn| Drawn { mask: 0, ..drawn }.total().count)
    }

    fn copied(&mut self, n: &Node, depth: usize) -> Drawn {
        let Self { copies, own } = self;
        if let Some(drawn) = copies.known(n, depth, false) {
            return drawn;
        }
        copies.level += depth;
        super::with_blend(false, || copies.shown(n, *own));
        let drawn = copies.known(n, 0, false);
        copies.level -= depth;
        drawn.unwrap_or(Drawn::NONE)
    }

    fn look(&self, look: &Appearance) -> (usize, usize) {
        (0, geometry_copies(&look.effects))
    }

    fn clip(&mut self, pair: [&Node; 2], sides: [usize; 2]) -> Option<usize> {
        if !self.own || !pair.iter().any(|clip| self.copies.counts(clip)) {
            return Some(0);
        }
        let repeated = self.copies.counted == Counted::Repeats;
        let step = Outline::new(!repeated).step(pair, sides, repeated);
        Some(if repeated { step.count } else { step.copies() })
    }
}

/// Counts the objects that the outline of a clipping path is made of. The Repeats in it are laid out without
/// a document, as [`crate::clip_outline`] lays them out.
struct Outline {
    /// Whether the copies that effects make count.
    effects: bool,
    /// Whether the objects being counted are in the keys of a blend, whose steps can show the hidden ones.
    in_blend: bool,
    /// What the objects in the keys of a blend draw, as in [`ClipCopies::in_keys`], by their address,
    /// [`Self::in_blend`] and whether only the instances of Repeats count.
    in_keys: Option<HashMap<(*const Node, bool, bool), Drawn>>,
}

/// The objects in the keys of a blend, or only the instances of Repeats among them when `repeated`.
struct KeyObjects<'c> {
    outline: &'c mut Outline,
    repeated: bool,
}

impl StepCounts for KeyObjects<'_> {
    fn in_key(&self, n: &Node, _: usize) -> usize {
        self.outline.known(n, true, self.repeated).map_or(0, |drawn| drawn.total().count)
    }

    fn copied(&mut self, n: &Node, _: usize) -> Drawn {
        let in_blend = std::mem::replace(&mut self.outline.in_blend, false);
        self.outline.counted(n, self.repeated);
        let drawn = self.outline.known(n, false, self.repeated);
        self.outline.in_blend = in_blend;
        drawn.unwrap_or(Drawn::NONE)
    }

    fn look(&self, look: &Appearance) -> (usize, usize) {
        if self.repeated { (0, 1) } else { (self.outline.rows(look), self.outline.made(&look.effects)) }
    }

    fn clip(&mut self, _: [&Node; 2], _: [usize; 2]) -> Option<usize> {
        None
    }
}

impl Outline {
    fn new(effects: bool) -> Self {
        Self { effects, in_blend: false, in_keys: None }
    }

    /// How often `effects` draw an object, when they count.
    fn made(&self, effects: &[Effect]) -> usize {
        if self.effects { geometry_copies(effects) } else { 1 }
    }

    /// How many objects one with appearance `look` is itself, with the copies that its fills and strokes make.
    fn rows(&self, look: &Appearance) -> usize {
        look.items.iter().map(|item| self.made(item_effects(item)) - 1).fold(1, usize::saturating_add)
    }

    /// What is noted of `n`, an object in a key.
    fn known(&self, n: &Node, in_blend: bool, repeated: bool) -> Option<Drawn> {
        self.in_keys.as_ref()?.get(&(std::ptr::from_ref(n), in_blend, repeated)).copied()
    }

    /// [`Self::repeated`] of `n` when `repeated`, otherwise [`Self::objects`].
    fn counted(&mut self, n: &Node, repeated: bool) -> Objects {
        // A blend in the key of another is counted again for the steps that copy it.
        let drawn = self.known(n, self.in_blend, repeated).unwrap_or_else(|| {
            let drawn = if repeated { self.repeated_here(n) } else { self.objects_here(n) };
            if let Some(in_keys) = &mut self.in_keys {
                in_keys.insert((std::ptr::from_ref(n), self.in_blend, repeated), drawn);
            }
            drawn
        });
        drawn.total()
    }

    /// What a step between two clipping paths draws ([`in_step`]).
    fn step(&mut self, pair: [&Node; 2], sides: [usize; 2], repeated: bool) -> Objects {
        self.in_keys = Some(HashMap::new());
        self.in_blend = true;
        for n in pair {
            self.counted(n, repeated);
        }
        in_step(&mut KeyObjects { outline: self, repeated }, pair, sides, 0)
    }

    /// Counts objects in `n`, including copies from Repeats, the steps of blends and copies from effects on
    /// objects, fills and strokes. A Repeat counts itself for each instance, each source where a placement
    /// draws it, and the boundary that clips it once, all again for each copy that the distortion of the
    /// boundary makes.
    fn objects(&mut self, n: &Node) -> Objects {
        self.counted(n, false)
    }

    /// [`Self::objects`] of `n`, in parts.
    fn objects_here(&mut self, n: &Node) -> Drawn {
        let (own, times) = (self.rows(&n.appearance), self.made(&n.appearance.effects));
        let (each, members) = match &n.kind {
            NodeKind::Repeat(r) => self.repeat_objects(r),
            NodeKind::Blend { children, spec } => (1, self.blend(children, spec, false)),
            _ => (1, outline_members(n, self.in_blend).fold(Objects::NONE, |sum, c| sum.plus(self.objects(c)))),
        };
        Drawn { own, each, members, mask: 0, times }
    }

    /// How often Repeat `r` counts itself, and what its sources and its boundary count, without the copies
    /// that its own effects make.
    fn repeat_objects(&mut self, r: &RepeatSpec) -> (usize, Objects) {
        let instances = r.instances(None);
        if instances == 0 {
            return (0, Objects::NONE);
        }
        let sources = if let Some(placed) = r.selected_source_counts(None) {
            placed.into_iter().fold(Objects::NONE, |sum, (source, count)| sum.plus(self.objects(source).times(count)))
        } else {
            let art = r.drawn_art(None);
            art.iter().fold(Objects::NONE, |sum, source| sum.plus(self.objects(source))).times(instances)
        };
        let distortion = self.made(boundary_distortion(r));
        // The boundary clips as one path without its own appearance.
        let count = usize::from(super::clipping_boundary(r).is_some());
        let boundary = Objects { count, copying: distortion > 1 || instances > 1 && !r.distorted() };
        (instances.saturating_mul(distortion), sources.plus(boundary).times(distortion))
    }

    /// Counts the objects in the instances of the Repeats in `n` that have more than one. Those that effects
    /// make are left out: baking counts them. A Repeat with one instance counts what that instance draws.
    fn repeated(&mut self, n: &Node) -> Objects {
        self.counted(n, true)
    }

    /// [`Self::repeated`] of `n`, in parts.
    fn repeated_here(&mut self, n: &Node) -> Drawn {
        let instances = if let NodeKind::Repeat(r) = &n.kind
            && repeats(n)
        {
            r.instances(None)
        } else {
            1
        };
        let drawn = match &n.kind {
            NodeKind::Repeat(r) if instances == 1 => r.selected_source_counts(None),
            _ => None,
        };
        if let Some(drawn) = drawn {
            let members = drawn.into_iter().fold(Objects::NONE, |sum, (source, _)| sum.plus(self.repeated(source)));
            return Drawn { members, ..Drawn::NONE };
        }
        let members = match (instances, &n.kind) {
            (0, _) => Objects::NONE,
            (1, NodeKind::Blend { children, spec }) => self.blend(children, spec, true),
            (1, _) => outline_members(n, self.in_blend).fold(Objects::NONE, |sum, c| sum.plus(self.repeated(c))),
            _ => self.objects(n),
        };
        Drawn { members, ..Drawn::NONE }
    }

    /// What the `keys` of a blend and its steps count, only the instances of Repeats when `repeated`.
    fn blend(&mut self, keys: &[Arc<Node>], spec: &BlendSpec, repeated: bool) -> Objects {
        let outermost = self.in_keys.is_none();
        self.in_keys.get_or_insert_default();
        let in_blend = std::mem::replace(&mut self.in_blend, true);
        let sum = keys.iter().fold(Objects::NONE, |sum, key| sum.plus(self.counted(key, repeated)));
        let count = with_blend_steps(sum, keys, spec, &mut KeyObjects { outline: self, repeated });
        self.in_blend = in_blend;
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
    let sources = n.children().filter(|_| all).into_iter().flatten().skip(usize::from(n.extras().shaper.is_some()));
    sources.chain(crate::clip_members(n).filter(move |_| !all).map(|(_, c)| c))
}

/// The objects looked into so far, each by its address, what it is part of and whether a group or layer around
/// it paints its shape, with what takes its place. Objects that share art, such as an opacity mask, share its
/// replacement. The objects are held so that no other takes their address.
struct Clips {
    /// Whether to look into opacity masks.
    masks: bool,
    dropped: Dropped,
    seen: HashMap<(*const Node, Part, bool), Settled>,
}

/// What an object is part of ([`Clips`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    /// Art that is in no clipping path, or in a painted one that stays as it is.
    Art,
    /// A clipping path.
    Clip,
    /// A painted clipping path that keeps what its effects make, and one instance of each Repeat.
    PaintedClip,
}

/// What a painted clipping path loses, or one whose shape a group or layer that holds it paints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PaintedClips {
    /// Nothing.
    #[default]
    Kept,
    /// The instances of each Repeat after the first.
    OneInstance,
    /// What the other clipping paths lose.
    Dropped,
}

/// What [`Clips`] takes out of clipping paths.
#[derive(Clone, Copy)]
struct Dropped {
    /// The effects that make copies.
    effects: bool,
    /// The instances of each Repeat after the first.
    repeats: bool,
    /// What the painted ones lose.
    painted: PaintedClips,
}

impl Dropped {
    const EFFECTS: Self = Self { effects: true, repeats: false, painted: PaintedClips::Dropped };
    const ALL: Self = Self { effects: true, repeats: true, painted: PaintedClips::Dropped };

    /// What a clipping path is, `painted` or not.
    fn part(self, painted: bool) -> Part {
        match self.painted {
            PaintedClips::Kept if painted => Part::Art,
            PaintedClips::OneInstance if painted => Part::PaintedClip,
            _ => Part::Clip,
        }
    }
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
        if let Some(settled) = self.settled(n, Part::Art, false) {
            *n = settled;
        }
    }

    /// Settles the placed files of `d`. A group or layer paints the shapes of those in `painted`.
    fn settle_files(&mut self, d: &mut Document, painted: &HashSet<String>) {
        for (key, art) in d.placed_art() {
            if let Some(art) = self.settled(&art, Part::Art, painted.contains(&key)) {
                d.set_placed_art(&key, art);
            }
        }
    }

    fn settle_resources(&mut self, d: &mut Document, includes: &dyn Fn(bool, &str) -> bool) {
        let before = d.symbols.iter().any(|s| includes(false, &s.name) && self.settled(&s.art, Part::Art, false).is_some()).then(|| d.clone());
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

    /// `n` without what [`Self::dropped`] takes out of its clipping paths, or of all of it when `part` says
    /// that it is in one. `painted`: whether a group or layer around it paints its shape. `None` when it stays
    /// as it is.
    fn settled(&mut self, n: &Arc<Node>, part: Part, painted: bool) -> Option<Arc<Node>> {
        // Most objects hold no others and are not in a clipping path, so they are not noted.
        if part == Part::Art && n.children().is_none_or(Vec::is_empty) && (!self.masks || n.extras().mask.is_none()) {
            return None;
        }
        let key = (Arc::as_ptr(n), part, painted);
        if let Some(settled) = self.seen.get(&key) {
            return settled.by.clone();
        }
        let by = self.make(n, part, painted).map(Arc::new);
        self.seen.insert(key, Settled { _held: n.clone(), by: by.clone() });
        by
    }

    fn make(&mut self, n: &Node, part: Part, painted: bool) -> Option<Node> {
        if part != Part::Art
            && self.dropped.repeats
            && repeats(n)
            && let NodeKind::Repeat(r) = &n.kind
        {
            let mut one = n.clone();
            one.kind = r.first_instance();
            return Some(self.make(&one, part, painted).unwrap_or(one));
        }
        let mut out = None;
        if part == Part::Clip && self.dropped.effects {
            drop_copying_effects(n, &mut out);
        }
        let here = Around { painted, ..Around::default() }.with(n);
        let clip = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            let painted = here.member(n, i).painted;
            // A clipping path in a clipping path loses no less than the one around it.
            let clips = part == Part::Art && Some(i) == clip;
            let part = if clips { self.dropped.part(painted || c.visible && crate::clip_paints(c)) } else { part };
            if let Some(c) = self.settled(c, part, painted)
                && let Some(member) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|members| members.get_mut(i))
            {
                *member = c;
            }
        }
        if self.masks
            && let Some(mask) = &n.extras().mask
            && let Some(art) = self.settled(&mask.art, Part::Art, false)
            && let Some(mask) = &mut out.get_or_insert_with(|| n.clone()).extras_mut().mask
        {
            mask.art = art;
        }
        out
    }
}
